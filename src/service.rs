use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW;
use windows::Win32::Security::{DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, CloseServiceHandle, CreateServiceW, DeleteService, OpenSCManagerW,
    OpenServiceW, SetServiceObjectSecurity, StartServiceW, SC_ACTION, SC_ACTION_RESTART,
    SC_HANDLE, SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_AUTO_START,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_DESCRIPTIONW,
    SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONSW, SERVICE_WIN32_OWN_PROCESS,
};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus,
    ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

use crate::blocker;
use crate::server;
use crate::state::AppState;
use crate::tls;

pub const SERVICE_NAME: &str = "MonolithGuard";
pub const SERVICE_DISPLAY: &str = "Monolith Ring-0 Focus Guard";
pub const SERVICE_DESC: &str =
    "Enforces Ring-0 WFP & hosts blocking for Instagram and X until a Diabolical Sudoku is solved.";
pub const INSTALL_DIR: &str = r"C:\Program Files\Monolith";
pub const INSTALL_EXE: &str = r"C:\Program Files\Monolith\monolith.exe";

// SDDL: SYSTEM gets Full Control (GA); Built-in Admins & Interactive Users get Query/Read ONLY (CCLCSWRPWPDTLOCRRC -> actually just CCLCSWLOCRRC = read/query/enumerate, NO STOP/WP, NO DELETE/SD, NO WRITE_DAC/WD)
// Specifically:
//   SY = LocalSystem -> GA (Generic All)
//   BA = Built-in Administrators -> CCLCSWLOCRRC (QueryConfig, QueryStatus, EnumDependents, Interrogate, ReadControl — NO Stop, NO Pause, NO ChangeConfig, NO Delete, NO WriteDac)
//   AU = Authenticated Users -> CCLCSWLOCRRC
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
        1, // SDDL_REVISION_1
        &mut sd,
        None,
    )
    .map_err(|e| format!("ConvertStringSecurityDescriptor failed: {}", e))?;

    let res = SetServiceObjectSecurity(svc, DACL_SECURITY_INFORMATION, sd);
    let _ = LocalFree(HLOCAL(sd.0));
    res.map_err(|e| format!("SetServiceObjectSecurity failed: {}", e))
}

/// Install monolith.exe to C:\Program Files\Monolith, register LocalSystem service,
/// configure auto-restart on crash, harden DACL, install Start Menu shortcut, and start it.
pub fn install_service() -> Result<(), String> {
    let current_exe = std::env::current_exe().map_err(|e| format!("current_exe: {}", e))?;
    fs::create_dir_all(INSTALL_DIR).map_err(|e| format!("create_dir_all {}: {}", INSTALL_DIR, e))?;

    // Copy executable if not already running from INSTALL_EXE
    let target_exe = PathBuf::from(INSTALL_EXE);
    if current_exe.to_string_lossy().to_lowercase() != target_exe.to_string_lossy().to_lowercase() {
        fs::copy(&current_exe, &target_exe)
            .map_err(|e| format!("Failed to copy binary to {}: {}", INSTALL_EXE, e))?;
    }

    unsafe {
        let scm = OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS)
            .map_err(|e| format!("OpenSCManagerW failed (run as Administrator): {}", e))?;

        let svc_name = to_wide(SERVICE_NAME);
        let svc_display = to_wide(SERVICE_DISPLAY);
        let bin_path = to_wide(&format!("\"{}\" service", INSTALL_EXE));

        let svc = match OpenServiceW(scm, PCWSTR(svc_name.as_ptr()), SERVICE_ALL_ACCESS) {
            Ok(existing) => existing,
            Err(_) => CreateServiceW(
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
                PCWSTR::null(), // LocalSystem (NT AUTHORITY\SYSTEM)
                PCWSTR::null(),
            )
            .map_err(|e| {
                let _ = CloseServiceHandle(scm);
                format!("CreateServiceW failed: {}", e)
            })?,
        };

        // Set description
        let mut desc_w = to_wide(SERVICE_DESC);
        let desc = SERVICE_DESCRIPTIONW {
            lpDescription: PWSTR(desc_w.as_mut_ptr()),
        };
        let _ = ChangeServiceConfig2W(
            svc,
            SERVICE_CONFIG_DESCRIPTION,
            Some(&desc as *const _ as *const _),
        );

        // Configure immediate auto-restart on failure (0ms delay, 3 attempts, reset after 1 day)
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

        // Start service BEFORE hardening DACL (or StartServiceW works because we already hold SERVICE_ALL_ACCESS handle!)
        let _ = StartServiceW(svc, None);

        // Harden DACL so sc stop / services.msc / Admins cannot stop or delete it without solving the Disable Sudoku!
        if let Err(e) = apply_service_sddl(svc, HARDENED_SERVICE_SDDL) {
            eprintln!("Warning: could not harden service DACL: {}", e);
        }

        let _ = CloseServiceHandle(svc);
        let _ = CloseServiceHandle(scm);
    }

    // Install local Root CA & TLS certificates for seamless HTTPS browser takeover
    let default_sites = vec!["instagram.com".to_string(), "x.com".to_string()];
    let _ = tls::ensure_and_sign_leaf(true, &default_sites);

    // Install Start Menu shortcut
    let _ = install_start_menu_shortcut();
    Ok(())
}

/// Install a Windows Start Menu shortcut so `Monolith` is launchable via Start / PowerToys Run (Alt+Space)
pub fn install_start_menu_shortcut() -> Result<(), String> {
    let exe = if PathBuf::from(INSTALL_EXE).exists() {
        INSTALL_EXE.to_string()
    } else {
        std::env::current_exe()
            .map_err(|e| e.to_string())?
            .to_string_lossy()
            .to_string()
    };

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
        $s.Description = 'Monolith — Ring-0 Sudoku Focus Gate';
        $s.WindowStyle = 7;
        $s.Save();
    }} catch {{}}
}}"#,
        exe.replace('\'', "''"),
        PathBuf::from(&exe)
            .parent()
            .unwrap_or_else(|| std::path::Path::new("C:\\"))
            .to_string_lossy()
            .replace('\'', "''")
    );

    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &ps])
        .status()
        .map_err(|e| format!("Failed to create Start Menu shortcut: {}", e))?;

    if status.success() {
        Ok(())
    } else {
        Err("PowerShell shortcut creation returned non-zero".to_string())
    }
}

/// Called ONLY from inside the SYSTEM service after the Disable Utility Diabolical Sudoku is solved!
pub fn uninstall_from_within_service() {
    // 1. Remove all Ring-0 WFP filters, provider, sublayer, hosts entries, and local CA
    blocker::cleanup_all_enforcement();
    tls::remove_local_ca();

    // 2. Restore normal DACL and mark service for deletion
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

/// Shared daemon runner used by both Windows Service mode (`monolith service`) and foreground dev mode (`monolith dev`)
pub fn run_daemon_loop(is_service: bool, stop_flag: Arc<AtomicBool>) {
    let state = Arc::new(Mutex::new(AppState::load_or_init(is_service)));
    let disable_triggered = Arc::new(AtomicBool::new(false));

    // Start HTTP (47391, 80) + hot-reloadable HTTPS/TLS (443) browser-takeover servers
    let _tls_slot = server::start_all_servers(
        is_service,
        Arc::clone(&state),
        Arc::clone(&disable_triggered),
        Arc::clone(&stop_flag),
    );

    // Initial DNS resolution + enforcement
    let initial_sites = {
        let st = state.lock().unwrap();
        st.data.blocked_sites.clone()
    };
    let mut cached_ips = blocker::resolve_blocked_ips(&initial_sites);
    let mut last_dns_refresh = Instant::now();
    let mut was_locked: Option<bool> = None;
    let mut last_sites_version: u64 = 0;

    while !stop_flag.load(Ordering::Relaxed) {
        if disable_triggered.load(Ordering::Relaxed) {
            if is_service {
                uninstall_from_within_service();
            } else {
                blocker::cleanup_all_enforcement();
            }
            thread::sleep(Duration::from_millis(600));
            stop_flag.store(true, Ordering::Relaxed);
            break;
        }

        let (is_locked, sites, sites_version) = {
            let mut st = state.lock().unwrap();
            let locked = st.check_timer_and_lock_state();
            (locked, st.data.blocked_sites.clone(), st.sites_version)
        };

        let sites_changed = sites_version != last_sites_version;
        if sites_changed || last_dns_refresh.elapsed() >= Duration::from_secs(60) {
            let fresh = blocker::resolve_blocked_ips(&sites);
            if !fresh.0.is_empty() || !fresh.1.is_empty() || sites.is_empty() {
                cached_ips = fresh;
            }
            last_dns_refresh = Instant::now();
            last_sites_version = sites_version;
        }

        if is_locked {
            if was_locked != Some(true)
                || sites_changed
                || last_dns_refresh.elapsed() < Duration::from_secs(4)
            {
                let report = blocker::apply_lock(&sites, &cached_ips.0, &cached_ips.1);
                let mut st = state.lock().unwrap();
                st.update_enforcement(report);
            } else {
                let _ = blocker::enforce_hosts(true, &sites);
            }
        } else if was_locked != Some(false) {
            let report = blocker::apply_unlock();
            let mut st = state.lock().unwrap();
            st.update_enforcement(report);
        }

        was_locked = Some(is_locked);
        thread::sleep(Duration::from_secs(2));
    }
}

define_windows_service!(ffi_service_main, monolith_service_main);

pub fn run_windows_service() -> Result<(), String> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
        .map_err(|e| format!("service_dispatcher::start failed: {}", e))
}

fn monolith_service_main(_arguments: Vec<OsString>) {
    let stop_flag = Arc::new(AtomicBool::new(false));
    let _handler_stop = Arc::clone(&stop_flag);

    // Notice we intentionally DO NOT advertise SERVICE_ACCEPT_STOP!
    // Even if someone somehow calls ControlService(STOP), the service refuses to stop
    // unless the Disable Utility Sudoku has been solved! (Only OS shutdown is honored.)
    let event_handler = move |control_event| -> ServiceControlHandlerResult {
        match control_event {
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            ServiceControl::Shutdown => {
                // On Windows shutdown, let OS shut down cleanly (persistent WFP filters remain active across boot!)
                _handler_stop.store(true, Ordering::Relaxed);
                ServiceControlHandlerResult::NoError
            }
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };

    let Ok(status_handle) = service_control_handler::register(SERVICE_NAME, event_handler) else {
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
