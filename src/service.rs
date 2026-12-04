use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use crate::blocker;
use crate::server;
use crate::state::AppState;
use crate::tls;

pub const SERVICE_NAME: &str = "MonolithGuard";
const ROLLING_IP_TTL: Duration = Duration::from_secs(45 * 60);
const LOCK_RETRY_ERROR_BACKOFF: Duration = Duration::from_secs(30);
const MIN_UPGRADE_BINARY_BYTES: u64 = 256 * 1024;

#[cfg(windows)]
fn installed_binary_path() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Monolith\monolith.exe")
}

#[cfg(not(windows))]
fn installed_binary_path() -> PathBuf {
    PathBuf::from("/usr/local/bin/monolith")
}

fn binary_fingerprint(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    let len = meta.len();
    if len < MIN_UPGRADE_BINARY_BYTES {
        return None;
    }
    let modified = meta.modified().ok()?;
    Some((len, modified))
}

fn cleanup_stale_old_binaries() {
    #[cfg(windows)]
    {
        if let Ok(entries) = std::fs::read_dir(r"C:\Program Files\Monolith") {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if name.starts_with("monolith.exe.old") {
                        let _ = std::fs::remove_file(entry.path());
                    }
                }
            }
        }
    }
}

fn merge_rolling_ips(
    cache: &mut HashMap<IpAddr, Instant>,
    v4_ips: Vec<Ipv4Addr>,
    v6_ips: Vec<Ipv6Addr>,
) {
    let now = Instant::now();
    for ip in v4_ips {
        cache.insert(IpAddr::V4(ip), now);
    }
    for ip in v6_ips {
        cache.insert(IpAddr::V6(ip), now);
    }
    cache.retain(|_, ts| ts.elapsed() < ROLLING_IP_TTL);
}

fn snapshot_rolling_ips(cache: &mut HashMap<IpAddr, Instant>) -> (Vec<Ipv4Addr>, Vec<Ipv6Addr>) {
    cache.retain(|_, ts| ts.elapsed() < ROLLING_IP_TTL);
    let mut v4 = Vec::new();
    let mut v6 = Vec::new();
    for &ip in cache.keys() {
        match ip {
            IpAddr::V4(addr) => v4.push(addr),
            IpAddr::V6(addr) => v6.push(addr),
        }
    }
    (v4, v6)
}

/// Shared daemon runner used across Windows Service, macOS LaunchDaemon, Linux systemd, and dev mode
pub fn run_daemon_loop(is_service: bool, stop_flag: Arc<AtomicBool>) {
    let state = Arc::new(Mutex::new(AppState::load_or_init(is_service)));
    let disable_triggered = Arc::new(AtomicBool::new(false));

    let _tls_slot = server::start_all_servers(
        is_service,
        Arc::clone(&state),
        Arc::clone(&disable_triggered),
        Arc::clone(&stop_flag),
    );

    let no_ca = tls::is_no_ca_mode(is_service);
    let initial_sites = {
        let st = state.lock().unwrap();
        st.data.blocked_sites.clone()
    };
    let mut rolling_ips: HashMap<IpAddr, Instant> = HashMap::new();
    let (init_v4, init_v6) = blocker::resolve_blocked_ips(&initial_sites);
    merge_rolling_ips(&mut rolling_ips, init_v4, init_v6);
    let mut last_dns_refresh = Instant::now();
    let mut was_locked: Option<bool> = None;
    let mut last_sites_version: u64 = 0;
    let mut last_lock_retry: Option<Instant> = None;
    let bin_path = installed_binary_path();
    let initial_bin_fp = if is_service {
        cleanup_stale_old_binaries();
        binary_fingerprint(&bin_path)
    } else {
        None
    };
    let mut pending_upgrade_fp: Option<(u64, SystemTime)> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        if disable_triggered.load(Ordering::Relaxed) {
            if is_service {
                uninstall_from_within_service();
            } else {
                let report = blocker::cleanup_all_enforcement();
                if let Some(ref err) = report.last_error {
                    eprintln!("cleanup_all_enforcement error: {}", err);
                }
                let mut st = state.lock().unwrap();
                st.update_enforcement(report);
            }
            thread::sleep(Duration::from_millis(600));
            stop_flag.store(true, Ordering::Relaxed);
            break;
        }

        // Safe zero-reboot self-restart when an Admin/root installer replaces the installed binary.
        // Requires the new binary to be stable across 2 consecutive ticks, preserves banked time,
        // keeps OS firewall + hosts locks intact, and exits with code 42 so SCM/launchd/systemd
        // respawns the new binary in ~500ms.
        if is_service {
            if let Some(cur_fp) = binary_fingerprint(&bin_path) {
                if initial_bin_fp.is_some() && Some(cur_fp) != initial_bin_fp {
                    if pending_upgrade_fp == Some(cur_fp) {
                        if let Ok(mut st) = state.lock() {
                            st.pause_and_bank();
                        }
                        std::process::exit(42);
                    } else {
                        pending_upgrade_fp = Some(cur_fp);
                    }
                } else {
                    pending_upgrade_fp = None;
                }
            } else {
                pending_upgrade_fp = None;
            }
        }

        let (
            mut is_locked,
            mut sites,
            sites_version,
            mut unlock_needs_retry,
            mut wfp_active,
            mut has_last_error,
        ) = {
            let mut st = state.lock().unwrap();
            let locked = st.tick_session().is_locked();
            let retry = st.enforcement.last_error.is_some()
                || st.enforcement.wfp_active
                || (no_ca && st.enforcement.hosts_active);
            (
                locked,
                st.data.blocked_sites.clone(),
                st.sites_version,
                retry,
                st.enforcement.wfp_active,
                st.enforcement.last_error.is_some(),
            )
        };

        let sites_changed = sites_version != last_sites_version;
        let transitioning_to_lock = is_locked && was_locked == Some(false);
        let mut dns_refreshed = false;

        if transitioning_to_lock {
            // Immediately sever all active passthrough sockets at t=0ms so browsers evict
            // stale HTTP/2 connections before the user's very first refresh.
            server::shutdown_all_passthrough_tunnels();
        }

        if sites_changed {
            // Clear rolling cache on site list edits so removed sites are immediately unblocked.
            rolling_ips.clear();
        }

        if is_locked
            && (sites_changed
                || transitioning_to_lock
                || last_dns_refresh.elapsed() >= Duration::from_secs(60))
        {
            // When transitioning from unlocked -> locked in --no-ca mode, hosts is clear so system DNS
            // captures the browser's exact ISP/GeoDNS CDN edge IPs right before re-locking.
            let include_system_dns = transitioning_to_lock && no_ca;
            let (fresh_v4, fresh_v6) =
                blocker::resolve_blocked_ips_with_system(&sites, include_system_dns);
            merge_rolling_ips(&mut rolling_ips, fresh_v4, fresh_v6);
            last_dns_refresh = Instant::now();
            last_sites_version = sites_version;
            dns_refreshed = true;

            // Re-check lock state AFTER slow DNS resolution so an unlock via /api/solve or /api/use-bank
            // during DNS refresh is never overwritten by a stale re-lock.
            let mut st = state.lock().unwrap();
            is_locked = st.tick_session().is_locked();
            sites = st.data.blocked_sites.clone();
            unlock_needs_retry = st.enforcement.last_error.is_some()
                || st.enforcement.wfp_active
                || (no_ca && st.enforcement.hosts_active);
            wfp_active = st.enforcement.wfp_active;
            has_last_error = st.enforcement.last_error.is_some();
        }

        if is_locked {
            // Merge any IPs resolved by unlocked passthrough so every IP touched during unlock
            // is guaranteed to be blocked on re-lock.
            let (pt_v4, pt_v6) =
                blocker::recent_passthrough_ips_for_sites(&sites, ROLLING_IP_TTL);
            let had_new_pt = pt_v4
                .iter()
                .any(|ip| !rolling_ips.contains_key(&IpAddr::V4(*ip)))
                || pt_v6
                    .iter()
                    .any(|ip| !rolling_ips.contains_key(&IpAddr::V6(*ip)));
            merge_rolling_ips(&mut rolling_ips, pt_v4, pt_v6);

            let lock_needs_retry = !wfp_active
                && (!has_last_error
                    || last_lock_retry
                        .map(|t| t.elapsed() >= LOCK_RETRY_ERROR_BACKOFF)
                        .unwrap_or(true));

            if was_locked != Some(true)
                || sites_changed
                || dns_refreshed
                || had_new_pt
                || lock_needs_retry
            {
                let (v4_list, v6_list) = snapshot_rolling_ips(&mut rolling_ips);
                let report = blocker::apply_lock(&sites, &v4_list, &v6_list);
                if report.wfp_active {
                    last_lock_retry = None;
                } else {
                    last_lock_retry = Some(Instant::now());
                }
                let unlocked_mid_lock = {
                    let mut st = state.lock().unwrap();
                    if !st.tick_session().is_locked() {
                        true
                    } else {
                        st.update_enforcement(report);
                        false
                    }
                };
                if unlocked_mid_lock {
                    let unlock_report = blocker::apply_unlock_for_mode(!no_ca);
                    let mut st = state.lock().unwrap();
                    st.update_enforcement(unlock_report);
                    is_locked = false;
                }
            } else {
                let _ = blocker::enforce_hosts(true, &sites);
                let unlocked_mid_hosts = {
                    let mut st = state.lock().unwrap();
                    !st.tick_session().is_locked()
                };
                if unlocked_mid_hosts {
                    let unlock_report = blocker::apply_unlock_for_mode(!no_ca);
                    let mut st = state.lock().unwrap();
                    st.update_enforcement(unlock_report);
                    is_locked = false;
                }
            }
        } else {
            last_lock_retry = None;
            if was_locked != Some(false) || unlock_needs_retry {
                let report = blocker::apply_unlock_for_mode(!no_ca);
                let mut st = state.lock().unwrap();
                st.update_enforcement(report);
            }
        }

        was_locked = Some(is_locked);
        let sleep_secs = if is_locked { 2 } else { 1 };
        thread::sleep(Duration::from_secs(sleep_secs));
    }

    if !disable_triggered.load(Ordering::Relaxed) {
        if let Ok(mut st) = state.lock() {
            st.pause_and_bank();
        }
    }
}

// ============================================================================
// WINDOWS: Hardened NT AUTHORITY\SYSTEM Windows Service
// ============================================================================
#[cfg(windows)]
mod platform {
    use super::*;
    use std::ffi::OsString;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
    use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
    use windows::Win32::System::Services::{
        ChangeServiceConfig2W, CloseServiceHandle, CreateServiceW, DeleteService, OpenSCManagerW,
        OpenServiceW, SetServiceObjectSecurity, StartServiceW, SC_ACTION, SC_ACTION_RESTART,
        SC_HANDLE, SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
        SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_DESCRIPTIONW,
        SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS,
        SERVICE_WIN32_OWN_PROCESS,
    };
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
        ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::{define_windows_service, service_dispatcher};

    const SERVICE_DISPLAY: &str = "Monolith Focus Guard";
    const SERVICE_DESC: &str =
        "Enforces system-wide OS firewall & HTTPS takeover for distracting sites until a Sudoku is solved.";
    const INSTALL_DIR: &str = r"C:\Program Files\Monolith";
    const INSTALL_EXE: &str = r"C:\Program Files\Monolith\monolith.exe";
    const INSTALL_ICO: &str = r"C:\Program Files\Monolith\monolith.ico";
    const ICON_BYTES: &[u8] = include_bytes!("../assets/monolith.ico");

    const HARDENED_SERVICE_SDDL: &str = "D:(A;;GA;;;SY)(A;;CCLCSWLOCRRC;;;BA)(A;;CCLCSWLOCRRC;;;AU)";
    const NORMAL_SERVICE_SDDL: &str = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;CCLCSWLOCRRC;;;AU)";

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe fn apply_service_sddl(svc: SC_HANDLE, sddl: &str) -> Result<(), String> {
        let wide = to_wide(sddl);
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide.as_ptr()),
            1,
            &mut sd,
            None,
        )
        .map_err(|e| format!("ConvertStringSecurityDescriptor failed: {}", e))?;

        let res = SetServiceObjectSecurity(svc, DACL_SECURITY_INFORMATION, sd);
        let _ = LocalFree(HLOCAL(sd.0));
        res.map_err(|e| format!("SetServiceObjectSecurity failed: {}", e))
    }

    pub fn install_service(no_ca: bool) -> Result<(), String> {
        tls::set_no_ca_mode(true, no_ca);
        let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {}", e))?;
        fs::create_dir_all(INSTALL_DIR)
            .map_err(|e| format!("create_dir_all {}: {}", INSTALL_DIR, e))?;

        let target_exe = PathBuf::from(INSTALL_EXE);
        if current_exe.to_string_lossy().to_lowercase()
            != target_exe.to_string_lossy().to_lowercase()
        {
            if let Err(first_err) = fs::copy(&current_exe, &target_exe) {
                // Running service holds monolith.exe open on Windows; rename aside and copy cleanly.
                let ts = SystemTime::now()
                    .duration_since(SystemTime::UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                let backup = PathBuf::from(format!("{}.old.{}", INSTALL_EXE, ts));
                if target_exe.exists() {
                    fs::rename(&target_exe, &backup).map_err(|rename_err| {
                        format!(
                            "Failed to copy binary to {}: {} (rename aside failed: {})",
                            INSTALL_EXE, first_err, rename_err
                        )
                    })?;
                }
                fs::copy(&current_exe, &target_exe)
                    .map_err(|e| format!("Failed to copy binary to {}: {}", INSTALL_EXE, e))?;
            }
        }

        let mut in_place_upgrade = false;
        unsafe {
            let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
                .map_err(|e| format!("OpenSCManagerW failed (run as Administrator): {}", e))?;

            let svc_name = to_wide(SERVICE_NAME);
            let svc_display = to_wide(SERVICE_DISPLAY);
            let bin_path = to_wide(&format!("\"{}\" service", INSTALL_EXE));

            let svc_opt = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
                Ok(existing) => Some(existing),
                Err(_) => {
                    // If the service already exists with a hardened SYSTEM DACL, treat this as a
                    // live in-place upgrade: the running daemon watches INSTALL_EXE and self-restarts
                    // via SCM recovery actions within ~2 seconds while keeping the lock intact.
                    if let Ok(query_handle) =
                        OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_QUERY_STATUS)
                    {
                        let _ = CloseServiceHandle(query_handle);
                        in_place_upgrade = true;
                        None
                    } else {
                        let created = CreateServiceW(
                            scm,
                            PCWSTR(svc_name.as_ptr()),
                            PCWSTR(svc_display.as_ptr()),
                            SERVICE_ALL_ACCESS,
                            SERVICE_WIN32_OWN_PROCESS,
                            SERVICE_AUTO_START,
                            SERVICE_ERROR_NORMAL,
                            PCWSTR(bin_path.as_ptr()),
                            PCWSTR::null(),
                            None,
                            PCWSTR::null(),
                            PCWSTR::null(),
                            PCWSTR::null(),
                        )
                        .map_err(|e| {
                            let _ = CloseServiceHandle(scm);
                            format!("CreateServiceW failed: {}", e)
                        })?;
                        Some(created)
                    }
                }
            };

            if let Some(svc) = svc_opt {
                let mut desc_w = to_wide(SERVICE_DESC);
                let desc = SERVICE_DESCRIPTIONW {
                    lpDescription: PWSTR(desc_w.as_mut_ptr()),
                };
                let _ = ChangeServiceConfig2W(
                    svc,
                    SERVICE_CONFIG_DESCRIPTION,
                    Some(&desc as *const _ as *const _),
                );

                let mut actions = [
                    SC_ACTION {
                        Type: SC_ACTION_RESTART,
                        Delay: 500,
                    },
                    SC_ACTION {
                        Type: SC_ACTION_RESTART,
                        Delay: 1000,
                    },
                    SC_ACTION {
                        Type: SC_ACTION_RESTART,
                        Delay: 2000,
                    },
                ];
                let failure_actions = SERVICE_FAILURE_ACTIONSW {
                    dwResetPeriod: 86400,
                    lpRebootMsg: PWSTR::null(),
                    lpCommand: PWSTR::null(),
                    cActions: actions.len() as u32,
                    lpsaActions: actions.as_mut_ptr(),
                };
                let _ = ChangeServiceConfig2W(
                    svc,
                    SERVICE_CONFIG_FAILURE_ACTIONS,
                    Some(&failure_actions as *const _ as *const _),
                );

                let _ = StartServiceW(svc, None);
                if let Err(e) = apply_service_sddl(svc, HARDENED_SERVICE_SDDL) {
                    eprintln!("Warning: could not harden service DACL: {}", e);
                }

                let _ = CloseServiceHandle(svc);
            }
            let _ = CloseServiceHandle(scm);
        }

        if !in_place_upgrade && !no_ca {
            let default_sites = vec!["instagram.com".to_string(), "x.com".to_string()];
            let _ = tls::ensure_and_sign_leaf(true, &default_sites);
        }
        let _ = fs::write(INSTALL_ICO, ICON_BYTES);
        let _ = install_start_menu_shortcut();
        Ok(())
    }

    pub fn install_start_menu_shortcut() -> Result<(), String> {
        let exe = if PathBuf::from(INSTALL_EXE).exists() {
            INSTALL_EXE.to_string()
        } else {
            std::env::current_exe()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .to_string()
        };

        let _ = fs::write(INSTALL_ICO, ICON_BYTES);
        let ps = format!(
            r#"$ws = New-Object -ComObject WScript.Shell;
$paths = @(
    [System.IO.Path]::Combine($env:ProgramData, 'Microsoft\Windows\Start Menu\Programs\Monolith.lnk'),
    [System.IO.Path]::Combine($env:APPDATA, 'Microsoft\Windows\Start Menu\Programs\Monolith.lnk')
);
foreach ($p in $paths) {{
    try {{
        $s = $ws.CreateShortcut($p);
        $s.TargetPath = '{}';
        $s.Arguments = 'ui';
        $s.WorkingDirectory = '{}';
        $s.IconLocation = '{},0';
        $s.Description = 'Monolith — Sudoku Focus Gate';
        $s.WindowStyle = 7;
        $s.Save();
    }} catch {{}}
}}"#,
            exe.replace('\'', "''"),
            PathBuf::from(&exe)
                .parent()
                .unwrap_or_else(|| std::path::Path::new("C:\\"))
                .to_string_lossy()
                .replace('\'', "''"),
            INSTALL_ICO.replace('\'', "''")
        );

        let status = Command::new("powershell")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps,
            ])
            .status()
            .map_err(|e| format!("Failed to create Start Menu shortcut: {}", e))?;

        if status.success() {
            Ok(())
        } else {
            Err("PowerShell shortcut creation returned non-zero".to_string())
        }
    }

    pub fn uninstall_from_within_service() {
        let report = blocker::cleanup_all_enforcement();
        if let Some(ref err) = report.last_error {
            eprintln!("uninstall cleanup error: {}", err);
        }
        tls::remove_local_ca();

        unsafe {
            if let Ok(scm) = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) {
                let svc_name = to_wide(SERVICE_NAME);
                if let Ok(svc) = OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
                    let _ = apply_service_sddl(svc, NORMAL_SERVICE_SDDL);
                    let _ = DeleteService(svc);
                    let _ = CloseServiceHandle(svc);
                }
                let _ = CloseServiceHandle(scm);
            }
        }
    }

    define_windows_service!(ffi_service_main, monolith_service_main);

    pub fn run_service_entry() -> Result<(), String> {
        service_dispatcher::start(SERVICE_NAME, ffi_service_main)
            .map_err(|e| format!("service_dispatcher::start failed: {}", e))
    }

    fn monolith_service_main(_arguments: Vec<OsString>) {
        let stop_flag = Arc::new(AtomicBool::new(false));
        let handler_stop = Arc::clone(&stop_flag);

        let event_handler = move |control_event| -> ServiceControlHandlerResult {
            match control_event {
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                ServiceControl::Shutdown => {
                    handler_stop.store(true, Ordering::Relaxed);
                    ServiceControlHandlerResult::NoError
                }
                _ => ServiceControlHandlerResult::NotImplemented,
            }
        };

        let Ok(status_handle) = service_control_handler::register(SERVICE_NAME, event_handler)
        else {
            return;
        };

        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Running,
            controls_accepted: ServiceControlAccept::SHUTDOWN,
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });

        run_daemon_loop(true, Arc::clone(&stop_flag));

        let _ = status_handle.set_service_status(ServiceStatus {
            service_type: ServiceType::OWN_PROCESS,
            current_state: ServiceState::Stopped,
            controls_accepted: ServiceControlAccept::empty(),
            exit_code: ServiceExitCode::Win32(0),
            checkpoint: 0,
            wait_hint: Duration::default(),
            process_id: None,
        });
    }
}

// ============================================================================
// MACOS: launchd Root LaunchDaemon (/Library/LaunchDaemons/com.monolith.guard.plist)
// ============================================================================
#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    const INSTALL_BIN: &str = "/usr/local/bin/monolith";
    const PLIST_PATH: &str = "/Library/LaunchDaemons/com.monolith.guard.plist";

    pub fn install_service(no_ca: bool) -> Result<(), String> {
        tls::set_no_ca_mode(true, no_ca);
        let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {}", e))?;
        let _ = fs::create_dir_all("/usr/local/bin");
        let _ = fs::create_dir_all("/var/lib/monolith");

        let target = PathBuf::from(INSTALL_BIN);
        if current_exe != target {
            let _ = Command::new("chflags").args(["nouchg", INSTALL_BIN]).output();
            fs::copy(&current_exe, &target)
                .map_err(|e| format!("Failed to copy to {} (run with sudo): {}", INSTALL_BIN, e))?;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
        }

        let plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>com.monolith.guard</string>
    <key>ProgramArguments</key>
    <array>
        <string>/usr/local/bin/monolith</string>
        <string>service</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
"#;
        let _ = Command::new("chflags").args(["nouchg", PLIST_PATH]).output();
        fs::write(PLIST_PATH, plist)
            .map_err(|e| format!("Failed to write {} (run with sudo): {}", PLIST_PATH, e))?;
        let _ = fs::set_permissions(PLIST_PATH, fs::Permissions::from_mode(0o644));

        if !no_ca {
            let default_sites = vec!["instagram.com".to_string(), "x.com".to_string()];
            let _ = tls::ensure_and_sign_leaf(true, &default_sites);
        }

        let _ = Command::new("launchctl")
            .args(["bootout", "system", PLIST_PATH])
            .output();
        let status = Command::new("launchctl")
            .args(["bootstrap", "system", PLIST_PATH])
            .status()
            .map_err(|e| format!("launchctl bootstrap failed: {}", e))?;
        if !status.success() {
            let _ = Command::new("launchctl")
                .args(["load", "-w", PLIST_PATH])
                .output();
        }

        // Harden plist against casual deletion
        let _ = Command::new("chflags").args(["uchg", PLIST_PATH]).output();
        Ok(())
    }

    pub fn install_start_menu_shortcut() -> Result<(), String> {
        Ok(())
    }

    pub fn uninstall_from_within_service() {
        let report = blocker::cleanup_all_enforcement();
        if let Some(ref err) = report.last_error {
            eprintln!("uninstall cleanup error: {}", err);
        }
        tls::remove_local_ca();
        let _ = Command::new("chflags").args(["nouchg", PLIST_PATH]).output();
        let _ = fs::remove_file(PLIST_PATH);
        let _ = fs::remove_file("/var/lib/monolith/state.json");
        let _ = Command::new("launchctl")
            .args(["bootout", "system/com.monolith.guard"])
            .spawn();
    }

    pub fn run_service_entry() -> Result<(), String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        run_daemon_loop(true, stop_flag);
        Ok(())
    }
}

// ============================================================================
// LINUX: systemd Root Service (/etc/systemd/system/monolith.service)
// ============================================================================
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::process::Command;

    const INSTALL_BIN: &str = "/usr/local/bin/monolith";
    const UNIT_PATH: &str = "/etc/systemd/system/monolith.service";

    pub fn install_service(no_ca: bool) -> Result<(), String> {
        tls::set_no_ca_mode(true, no_ca);
        let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {}", e))?;
        let _ = fs::create_dir_all("/usr/local/bin");
        let _ = fs::create_dir_all("/var/lib/monolith");

        let target = PathBuf::from(INSTALL_BIN);
        if current_exe != target {
            let _ = Command::new("chattr").args(["-i", INSTALL_BIN]).output();
            fs::copy(&current_exe, &target)
                .map_err(|e| format!("Failed to copy to {} (run with sudo): {}", INSTALL_BIN, e))?;
            let _ = fs::set_permissions(&target, fs::Permissions::from_mode(0o755));
        }

        let unit = "[Unit]\n\
Description=Monolith Focus Guard\n\
After=network.target\n\
\n\
[Service]\n\
Type=simple\n\
ExecStart=/usr/local/bin/monolith service\n\
Restart=always\n\
RestartSec=1\n\
\n\
[Install]\n\
WantedBy=multi-user.target\n";

        let _ = Command::new("chattr").args(["-i", UNIT_PATH]).output();
        fs::write(UNIT_PATH, unit)
            .map_err(|e| format!("Failed to write {} (run with sudo): {}", UNIT_PATH, e))?;

        if !no_ca {
            let default_sites = vec!["instagram.com".to_string(), "x.com".to_string()];
            let _ = tls::ensure_and_sign_leaf(true, &default_sites);
        }

        let _ = Command::new("systemctl").args(["daemon-reload"]).output();
        let _ = Command::new("systemctl")
            .args(["enable", "--now", "monolith.service"])
            .status();

        // Mark unit immutable to raise friction against casual edits
        let _ = Command::new("chattr").args(["+i", UNIT_PATH]).output();
        Ok(())
    }

    pub fn install_start_menu_shortcut() -> Result<(), String> {
        Ok(())
    }

    pub fn uninstall_from_within_service() {
        let report = blocker::cleanup_all_enforcement();
        if let Some(ref err) = report.last_error {
            eprintln!("uninstall cleanup error: {}", err);
        }
        tls::remove_local_ca();
        let _ = Command::new("chattr").args(["-i", UNIT_PATH]).output();
        let _ = Command::new("systemctl")
            .args(["disable", "monolith.service"])
            .output();
        let _ = fs::remove_file(UNIT_PATH);
        let _ = fs::remove_file("/var/lib/monolith/state.json");
        let _ = Command::new("systemctl").args(["daemon-reload"]).output();
        let _ = Command::new("systemctl")
            .args(["stop", "monolith.service"])
            .spawn();
    }

    pub fn run_service_entry() -> Result<(), String> {
        let stop_flag = Arc::new(AtomicBool::new(false));
        run_daemon_loop(true, stop_flag);
        Ok(())
    }
}

pub fn install_service(no_ca: bool) -> Result<(), String> {
    platform::install_service(no_ca)
}

pub fn install_start_menu_shortcut() -> Result<(), String> {
    platform::install_start_menu_shortcut()
}

pub fn uninstall_from_within_service() {
    platform::uninstall_from_within_service()
}

pub fn run_windows_service() -> Result<(), String> {
    platform::run_service_entry()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binary_fingerprint_ignores_small_partial_files_and_detects_replacement() {
        let dir = std::env::temp_dir().join(format!(
            "monolith_fp_test_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("monolith.exe");

        // Partial / too-small file must return None so mid-copy never triggers restart.
        std::fs::write(&file, vec![0u8; 1024]).unwrap();
        assert!(binary_fingerprint(&file).is_none());

        // Valid-sized binary returns Some((len, mtime)).
        let size_a = (MIN_UPGRADE_BINARY_BYTES as usize) + 16;
        std::fs::write(&file, vec![1u8; size_a]).unwrap();
        let fp_a = binary_fingerprint(&file).expect("valid binary should have fingerprint");
        assert_eq!(fp_a.0, size_a as u64);

        // Replacement with different size produces a different fingerprint.
        let size_b = size_a + 1024;
        std::fs::write(&file, vec![2u8; size_b]).unwrap();
        let fp_b = binary_fingerprint(&file).expect("replaced binary should have fingerprint");
        assert_ne!(fp_a, fp_b);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
