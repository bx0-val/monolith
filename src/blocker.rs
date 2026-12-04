use std::collections::{HashMap, HashSet};
use std::fs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs, UdpSocket};
use std::path::Path;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

const DNS_CACHE_TTL: Duration = Duration::from_secs(60);
const PASSTHROUGH_HISTORY_TTL: Duration = Duration::from_secs(45 * 60);
const MAX_RESOLVED_DOMAINS: usize = 128;

fn enforcement_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn is_valid_upstream_ip(ip: IpAddr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified()
}

fn append_error(slot: &mut Option<String>, msg: String) {
    match slot {
        Some(existing) => {
            existing.push_str("; ");
            existing.push_str(&msg);
        }
        None => *slot = Some(msg),
    }
}

#[cfg(windows)]
const HOSTS_PATH: &str = r"C:\Windows\System32\drivers\etc\hosts";
#[cfg(not(windows))]
const HOSTS_PATH: &str = "/etc/hosts";

const HOSTS_BEGIN: &str = "# === BEGIN MONOLITH GUARD (DO NOT EDIT) ===";
const HOSTS_END: &str = "# === END MONOLITH GUARD ===";

// Dedicated X / Twitter IPv4 CIDR blocks (exclusively owned by X Corp, zero collateral)
const X_IPV4_CIDRS: &[([u8; 4], [u8; 4], u8)] = &[
    ([104, 244, 42, 0], [255, 255, 255, 0], 24),
    ([104, 244, 43, 0], [255, 255, 255, 0], 24),
    ([199, 16, 156, 0], [255, 255, 252, 0], 22),
    ([199, 59, 148, 0], [255, 255, 252, 0], 22),
    ([192, 133, 77, 0], [255, 255, 255, 0], 24),
];

#[derive(Debug, Clone, Default)]
pub struct EnforcementReport {
    pub wfp_active: bool,
    pub wfp_filter_count: usize,
    pub hosts_active: bool,
    pub killed_connections: usize,
    pub last_error: Option<String>,
}

/// Expand user's blocked root domains into full hostnames for hosts & DNS resolution
pub fn expand_domains_for_sites(sites: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in sites {
        let s = raw.trim().to_lowercase();
        if s.is_empty() {
            continue;
        }
        out.push(s.clone());
        out.push(format!("www.{}", s));
        out.push(format!("m.{}", s));
        out.push(format!("mobile.{}", s));

        match s.as_str() {
            "instagram.com" => {
                for sub in [
                    "i.instagram.com",
                    "graph.instagram.com",
                    "api.instagram.com",
                    "gateway.instagram.com",
                    "l.instagram.com",
                    "edge-chat.instagram.com",
                ] {
                    out.push(sub.to_string());
                }
            }
            "x.com" => {
                for sub in [
                    "api.x.com",
                    "abs.x.com",
                    "pbs.x.com",
                    "twitter.com",
                    "www.twitter.com",
                    "api.twitter.com",
                    "mobile.twitter.com",
                    "m.twitter.com",
                    "abs.twimg.com",
                    "pbs.twimg.com",
                    "video.twimg.com",
                    "t.co",
                ] {
                    out.push(sub.to_string());
                }
            }
            "reddit.com" => {
                for sub in [
                    "old.reddit.com",
                    "new.reddit.com",
                    "sh.reddit.com",
                    "gql.reddit.com",
                    "redd.it",
                ] {
                    out.push(sub.to_string());
                }
            }
            "youtube.com" => {
                for sub in ["youtu.be", "music.youtube.com", "youtubei.googleapis.com"] {
                    out.push(sub.to_string());
                }
            }
            _ => {}
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Minimal raw DNS over UDP query to BOTH 1.1.1.1 and 8.8.8.8 (returning their union)
/// so we capture GeoDNS/anycast edge IPs even while the hosts file redirects to loopback.
fn resolve_domain_raw_dns(domain: &str, qtype: u16) -> Vec<IpAddr> {
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut packet = Vec::with_capacity(64);
    packet.extend_from_slice(&[0x4d, 0x4f]);
    packet.extend_from_slice(&[0x01, 0x00]);
    packet.extend_from_slice(&[0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);

    for label in domain.split('.') {
        if label.is_empty() || label.len() > 63 {
            return results;
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&qtype.to_be_bytes());
    packet.extend_from_slice(&[0x00, 0x01]);

    for server in ["1.1.1.1:53", "8.8.8.8:53"] {
        let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
            continue;
        };
        let _ = sock.set_read_timeout(Some(Duration::from_millis(600)));
        let _ = sock.set_write_timeout(Some(Duration::from_millis(600)));
        if sock.send_to(&packet, server).is_err() {
            continue;
        }
        let mut buf = [0u8; 1024];
        let Ok((len, _)) = sock.recv_from(&mut buf) else {
            continue;
        };
        if len < 12 {
            continue;
        }
        let ancount = u16::from_be_bytes([buf[6], buf[7]]) as usize;
        let mut pos = 12;
        let mut q_jumped = false;
        while pos < len && buf[pos] != 0 {
            if buf[pos] & 0xC0 == 0xC0 {
                pos += 2;
                q_jumped = true;
                break;
            }
            pos += (buf[pos] as usize) + 1;
        }
        if !q_jumped && pos < len && buf[pos] == 0 {
            pos += 1;
        }
        pos += 4;

        for _ in 0..ancount {
            if pos >= len {
                break;
            }
            let mut a_jumped = false;
            while pos < len && buf[pos] != 0 {
                if buf[pos] & 0xC0 == 0xC0 {
                    pos += 2;
                    a_jumped = true;
                    break;
                }
                pos += (buf[pos] as usize) + 1;
            }
            if !a_jumped && pos < len && buf[pos] == 0 {
                pos += 1;
            }
            if pos + 10 > len {
                break;
            }
            let rtype = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
            let rdlength = u16::from_be_bytes([buf[pos + 8], buf[pos + 9]]) as usize;
            pos += 10;
            if pos + rdlength > len {
                break;
            }
            if rtype == 1 && rdlength == 4 {
                let ip = IpAddr::V4(Ipv4Addr::new(
                    buf[pos],
                    buf[pos + 1],
                    buf[pos + 2],
                    buf[pos + 3],
                ));
                if seen.insert(ip) {
                    results.push(ip);
                }
            } else if rtype == 28 && rdlength == 16 {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(&buf[pos..pos + 16]);
                let ip = IpAddr::V6(Ipv6Addr::from(octets));
                if seen.insert(ip) {
                    results.push(ip);
                }
            }
            pos += rdlength;
        }
    }
    results
}

fn resolve_domain_system_dns(domain: &str) -> Vec<IpAddr> {
    let mut out = Vec::new();
    if let Ok(addrs) = (domain, 443u16).to_socket_addrs() {
        for sa in addrs {
            let ip = sa.ip();
            if is_valid_upstream_ip(ip) && !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    out
}

fn passthrough_history() -> &'static Mutex<HashMap<String, HashMap<IpAddr, Instant>>> {
    static HISTORY: OnceLock<Mutex<HashMap<String, HashMap<IpAddr, Instant>>>> = OnceLock::new();
    HISTORY.get_or_init(|| Mutex::new(HashMap::new()))
}

fn record_passthrough_ips(host: &str, ips: &[IpAddr]) {
    if ips.is_empty() {
        return;
    }
    let now = Instant::now();
    let mut guard = passthrough_history().lock().unwrap_or_else(|e| e.into_inner());
    let entry = guard.entry(host.to_string()).or_default();
    for &ip in ips {
        if is_valid_upstream_ip(ip) {
            entry.insert(ip, now);
        }
    }
    if guard.len() > 256 {
        guard.retain(|_, ip_map| {
            ip_map.retain(|_, ts| ts.elapsed() < PASSTHROUGH_HISTORY_TTL);
            !ip_map.is_empty()
        });
    }
}

/// Return all non-expired IPs recently resolved via `resolve_host_ips()` for hostnames
/// matching `sites` (exact match, subdomain, or expanded related domain).
pub fn recent_passthrough_ips_for_sites(
    sites: &[String],
    ttl: Duration,
) -> (Vec<Ipv4Addr>, Vec<Ipv6Addr>) {
    let expanded: HashSet<String> = expand_domains_for_sites(sites).into_iter().collect();
    let normalized_sites: Vec<String> = sites
        .iter()
        .map(|s| s.trim().trim_end_matches('.').to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();

    let mut v4_set = HashSet::new();
    let mut v6_set = HashSet::new();

    let mut guard = passthrough_history().lock().unwrap_or_else(|e| e.into_inner());
    guard.retain(|_, ip_map| {
        ip_map.retain(|_, ts| ts.elapsed() < PASSTHROUGH_HISTORY_TTL);
        !ip_map.is_empty()
    });

    for (host, ip_map) in guard.iter() {
        let matches = expanded.contains(host)
            || normalized_sites
                .iter()
                .any(|site| host == site || host.ends_with(&format!(".{}", site)));
        if !matches {
            continue;
        }
        for (&ip, ts) in ip_map {
            if ts.elapsed() < ttl && is_valid_upstream_ip(ip) {
                match ip {
                    IpAddr::V4(v4) => {
                        v4_set.insert(v4);
                    }
                    IpAddr::V6(v6) => {
                        v6_set.insert(v6);
                    }
                }
            }
        }
    }

    (v4_set.into_iter().collect(), v6_set.into_iter().collect())
}

/// Resolve real upstream A and AAAA IPs for a hostname via raw UDP DNS (bypassing hosts),
/// filtering out loopback/unspecified addresses and caching results for 60s.
pub fn resolve_host_ips(host: &str) -> Vec<IpAddr> {
    let normalized = host.trim().trim_end_matches('.').to_lowercase();
    if normalized.is_empty()
        || normalized == "localhost"
        || normalized.parse::<IpAddr>().is_ok()
    {
        return Vec::new();
    }

    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));

    {
        let guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((ts, ips)) = guard.get(&normalized) {
            if ts.elapsed() < DNS_CACHE_TTL {
                let cached = ips.clone();
                drop(guard);
                record_passthrough_ips(&normalized, &cached);
                return cached;
            }
        }
    }

    let mut ips = Vec::new();
    let mut seen = HashSet::new();

    for ip in resolve_domain_raw_dns(&normalized, 1)
        .into_iter()
        .chain(resolve_domain_raw_dns(&normalized, 28))
    {
        if is_valid_upstream_ip(ip) && seen.insert(ip) {
            ips.push(ip);
        }
    }

    if !ips.is_empty() {
        record_passthrough_ips(&normalized, &ips);
        let mut guard = cache.lock().unwrap_or_else(|e| e.into_inner());
        if guard.len() >= 512 {
            guard.retain(|_, (ts, _)| ts.elapsed() < DNS_CACHE_TTL);
        }
        guard.insert(normalized, (Instant::now(), ips.clone()));
    }

    ips
}

pub fn resolve_blocked_ips(sites: &[String]) -> (Vec<Ipv4Addr>, Vec<Ipv6Addr>) {
    resolve_blocked_ips_with_system(sites, false)
}

/// Resolve all expanded domains for `sites` across 1.1.1.1 + 8.8.8.8 (and optionally system DNS
/// when `hosts` is not active) using bounded parallel worker threads.
pub fn resolve_blocked_ips_with_system(
    sites: &[String],
    include_system_dns: bool,
) -> (Vec<Ipv4Addr>, Vec<Ipv6Addr>) {
    let mut domains = expand_domains_for_sites(sites);
    domains.truncate(MAX_RESOLVED_DOMAINS);
    if domains.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let worker_count = domains.len().min(8);
    let chunk_size = (domains.len() + worker_count - 1) / worker_count;

    let mut v4_set = HashSet::new();
    let mut v6_set = HashSet::new();

    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(worker_count);
        for chunk in domains.chunks(chunk_size) {
            handles.push(scope.spawn(move || {
                let mut local_v4 = Vec::new();
                let mut local_v6 = Vec::new();
                for domain in chunk {
                    for ip in resolve_domain_raw_dns(domain, 1)
                        .into_iter()
                        .chain(resolve_domain_raw_dns(domain, 28))
                    {
                        if is_valid_upstream_ip(ip) {
                            match ip {
                                IpAddr::V4(v4) => local_v4.push(v4),
                                IpAddr::V6(v6) => local_v6.push(v6),
                            }
                        }
                    }
                    if include_system_dns {
                        for ip in resolve_domain_system_dns(domain) {
                            match ip {
                                IpAddr::V4(v4) => local_v4.push(v4),
                                IpAddr::V6(v6) => local_v6.push(v6),
                            }
                        }
                    }
                }
                (local_v4, local_v6)
            }));
        }

        for h in handles {
            if let Ok((lv4, lv6)) = h.join() {
                v4_set.extend(lv4);
                v6_set.extend(lv6);
            }
        }
    });

    (v4_set.into_iter().collect(), v6_set.into_iter().collect())
}

/// Apply or verify the OS hosts file block (serialized via global enforcement mutex)
pub fn enforce_hosts(block: bool, sites: &[String]) -> Result<bool, String> {
    let _guard = enforcement_lock();
    enforce_hosts_inner(block, sites)
}

fn enforce_hosts_inner(block: bool, sites: &[String]) -> Result<bool, String> {
    let path = Path::new(HOSTS_PATH);
    let existing = fs::read_to_string(path).unwrap_or_default();

    let mut cleaned_lines: Vec<&str> = Vec::new();
    let mut inside = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed == HOSTS_BEGIN {
            inside = true;
            continue;
        }
        if trimmed == HOSTS_END {
            inside = false;
            continue;
        }
        if !inside {
            cleaned_lines.push(line);
        }
    }

    while cleaned_lines.last().is_some_and(|l| l.trim().is_empty()) {
        cleaned_lines.pop();
    }

    #[cfg(windows)]
    let nl = "\r\n";
    #[cfg(not(windows))]
    let nl = "\n";

    let mut output = cleaned_lines.join(nl);
    if !output.is_empty() {
        output.push_str(nl);
    }

    if block && !sites.is_empty() {
        let domains = expand_domains_for_sites(sites);
        let no_ca = crate::tls::is_no_ca_mode(true);
        let (v4_target, v6_target) = if no_ca {
            ("0.0.0.0", "::")
        } else {
            ("127.0.0.1", "::1")
        };
        output.push_str(nl);
        output.push_str(HOSTS_BEGIN);
        output.push_str(nl);
        for domain in domains {
            output.push_str(&format!("{} {}{}", v4_target, domain, nl));
            output.push_str(&format!("{} {}{}", v6_target, domain, nl));
        }
        output.push_str(HOSTS_END);
        output.push_str(nl);
    }

    if existing != output {
        fs::write(path, output).map_err(|e| format!("hosts write failed: {}", e))?;
        flush_dns_cache();
    }
    Ok(block && !sites.is_empty())
}

// ============================================================================
// WINDOWS: Ring-0 WFP (tcpip.sys / BFE) + SetTcpEntry + DnsFlushResolverCache
// ============================================================================
#[cfg(windows)]
mod platform {
    use super::*;
    use std::ptr;
    use windows::core::{GUID, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_SUCCESS, HANDLE, NO_ERROR};
    use windows::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, SetTcpEntry, MIB_TCPROW_LH, MIB_TCPROW_OWNER_PID,
        MIB_TCPTABLE_OWNER_PID, MIB_TCP_STATE_DELETE_TCB, TCP_TABLE_OWNER_PID_CONNECTIONS,
    };
    use windows::Win32::NetworkManagement::WindowsFilteringPlatform::{
        FwpmEngineClose0, FwpmEngineOpen0, FwpmFilterAdd0, FwpmFilterCreateEnumHandle0,
        FwpmFilterDeleteById0, FwpmFilterDestroyEnumHandle0, FwpmFilterEnum0, FwpmFreeMemory0,
        FwpmProviderAdd0, FwpmProviderDeleteByKey0, FwpmProviderGetByKey0, FwpmSubLayerAdd0,
        FwpmSubLayerDeleteByKey0, FwpmSubLayerGetByKey0, FwpmTransactionAbort0,
        FwpmTransactionBegin0, FwpmTransactionCommit0, FWPM_CONDITION_IP_REMOTE_ADDRESS,
        FWPM_DISPLAY_DATA0, FWPM_FILTER0, FWPM_FILTER_CONDITION0,
        FWPM_FILTER_FLAG_PERSISTENT, FWPM_LAYER_ALE_AUTH_CONNECT_V4,
        FWPM_LAYER_ALE_AUTH_CONNECT_V6, FWPM_LAYER_OUTBOUND_TRANSPORT_V4,
        FWPM_LAYER_OUTBOUND_TRANSPORT_V6, FWPM_PROVIDER0, FWPM_PROVIDER_FLAG_PERSISTENT,
        FWPM_SUBLAYER0, FWPM_SUBLAYER_FLAG_PERSISTENT, FWP_ACTION_BLOCK, FWP_CONDITION_VALUE0,
        FWP_CONDITION_VALUE0_0, FWP_MATCH_EQUAL, FWP_UINT8, FWP_V4_ADDR_AND_MASK,
        FWP_V4_ADDR_MASK, FWP_V6_ADDR_AND_MASK, FWP_V6_ADDR_MASK, FWP_VALUE0, FWP_VALUE0_0,
    };
    use windows::Win32::Networking::WinSock::AF_INET;
    use windows::Win32::System::Rpc::RPC_C_AUTHN_DEFAULT;

    const FWP_E_ALREADY_EXISTS_CODE: u32 = 0x8032_0009;
    const FWP_E_PROVIDER_NOT_FOUND_CODE: u32 = 0x8032_0005;
    const FWP_E_SUBLAYER_NOT_FOUND_CODE: u32 = 0x8032_0007;
    const MONOLITH_PROVIDER_GUID: GUID = GUID::from_u128(0x9a4f1b2c_7d3e_4f5a_8b6c_1d2e3f4a5b6c);
    const MONOLITH_SUBLAYER_GUID: GUID = GUID::from_u128(0x3c5d7e9f_1a2b_4c6d_9e8f_0a1b2c3d4e5f);

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn flush_dns_cache() {
        #[link(name = "dnsapi")]
        extern "system" {
            fn DnsFlushResolverCache() -> i32;
        }
        unsafe {
            let _ = DnsFlushResolverCache();
        }
    }

    fn sever_active_connections(blocked_v4: &[Ipv4Addr], block_x_cidrs: bool) -> usize {
        let mut killed = 0usize;
        unsafe {
            let mut size: u32 = 0;
            let _ = GetExtendedTcpTable(
                None,
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            );
            if size == 0 {
                return 0;
            }
            let mut buffer = vec![0u8; size as usize];
            let status = GetExtendedTcpTable(
                Some(buffer.as_mut_ptr() as *mut _),
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_CONNECTIONS,
                0,
            );
            if status != NO_ERROR.0 {
                return 0;
            }

            let table = &*(buffer.as_ptr() as *const MIB_TCPTABLE_OWNER_PID);
            let count = table.dwNumEntries as usize;
            let rows_ptr = table.table.as_ptr();

            for i in 0..count {
                let row: &MIB_TCPROW_OWNER_PID = &*rows_ptr.add(i);
                let remote_bytes = row.dwRemoteAddr.to_ne_bytes();
                let remote_ip = Ipv4Addr::from(remote_bytes);

                let is_blocked = blocked_v4.contains(&remote_ip)
                    || (block_x_cidrs
                        && X_IPV4_CIDRS.iter().any(|(net, mask, _)| {
                            (0..4).all(|k| (remote_bytes[k] & mask[k]) == (net[k] & mask[k]))
                        }));

                if is_blocked {
                    let mut del_row = MIB_TCPROW_LH::default();
                    del_row.Anonymous.dwState = MIB_TCP_STATE_DELETE_TCB.0 as u32;
                    del_row.dwLocalAddr = row.dwLocalAddr;
                    del_row.dwLocalPort = row.dwLocalPort;
                    del_row.dwRemoteAddr = row.dwRemoteAddr;
                    del_row.dwRemotePort = row.dwRemotePort;
                    if SetTcpEntry(&del_row) == NO_ERROR.0 {
                        killed += 1;
                    }
                }
            }
        }
        killed
    }

    unsafe fn ensure_wfp_provider_and_sublayer(engine: HANDLE) -> Result<(), String> {
        let mut provider_ptr: *mut FWPM_PROVIDER0 = ptr::null_mut();
        let res = FwpmProviderGetByKey0(engine, &MONOLITH_PROVIDER_GUID, &mut provider_ptr);
        if res == ERROR_SUCCESS.0 && !provider_ptr.is_null() {
            FwpmFreeMemory0(&mut (provider_ptr as *mut _));
        } else {
            let mut name = to_wide("Monolith Kernel Guard");
            let mut desc = to_wide("Ring-0 WFP enforcement provider for Monolith");
            let provider = FWPM_PROVIDER0 {
                providerKey: MONOLITH_PROVIDER_GUID,
                displayData: FWPM_DISPLAY_DATA0 {
                    name: PWSTR(name.as_mut_ptr()),
                    description: PWSTR(desc.as_mut_ptr()),
                },
                flags: FWPM_PROVIDER_FLAG_PERSISTENT,
                ..Default::default()
            };
            let add_res = FwpmProviderAdd0(engine, &provider, None);
            if add_res != ERROR_SUCCESS.0 && add_res != FWP_E_ALREADY_EXISTS_CODE {
                return Err(format!("FwpmProviderAdd0 failed: 0x{:08X}", add_res));
            }
        }

        let mut sublayer_ptr: *mut FWPM_SUBLAYER0 = ptr::null_mut();
        let res = FwpmSubLayerGetByKey0(engine, &MONOLITH_SUBLAYER_GUID, &mut sublayer_ptr);
        if res == ERROR_SUCCESS.0 && !sublayer_ptr.is_null() {
            FwpmFreeMemory0(&mut (sublayer_ptr as *mut _));
        } else {
            let mut name = to_wide("Monolith Block Sublayer");
            let mut desc = to_wide("Highest-priority Ring-0 block sublayer");
            let mut provider_key = MONOLITH_PROVIDER_GUID;
            let sublayer = FWPM_SUBLAYER0 {
                subLayerKey: MONOLITH_SUBLAYER_GUID,
                displayData: FWPM_DISPLAY_DATA0 {
                    name: PWSTR(name.as_mut_ptr()),
                    description: PWSTR(desc.as_mut_ptr()),
                },
                flags: FWPM_SUBLAYER_FLAG_PERSISTENT,
                providerKey: &mut provider_key,
                weight: 0xFFFF,
                ..Default::default()
            };
            let add_res = FwpmSubLayerAdd0(engine, &sublayer, None);
            if add_res != ERROR_SUCCESS.0 && add_res != FWP_E_ALREADY_EXISTS_CODE {
                return Err(format!("FwpmSubLayerAdd0 failed: 0x{:08X}", add_res));
            }
        }
        Ok(())
    }

    unsafe fn clear_wfp_filters(engine: HANDLE) -> Result<usize, String> {
        let mut enum_handle = HANDLE::default();
        // Passing `None` as the enum template enumerates all filters without
        // triggering FWP_E_INVALID_FLAGS (0x80320004) on actionMask/flags;
        // we match strictly on Monolith's providerKey / subLayerKey below.
        let res = FwpmFilterCreateEnumHandle0(engine, None, &mut enum_handle);
        if res != ERROR_SUCCESS.0 {
            return Err(format!("FwpmFilterCreateEnumHandle0 failed: 0x{:08X}", res));
        }

        let mut deleted = 0usize;
        let mut enum_err: Option<String> = None;
        let mut first_delete_err: Option<u32> = None;
        loop {
            let mut entries: *mut *mut FWPM_FILTER0 = ptr::null_mut();
            let mut returned: u32 = 0;
            let enum_res = FwpmFilterEnum0(engine, enum_handle, 256, &mut entries, &mut returned);
            if enum_res != ERROR_SUCCESS.0 {
                enum_err = Some(format!("FwpmFilterEnum0 failed: 0x{:08X}", enum_res));
                break;
            }
            if returned == 0 || entries.is_null() {
                break;
            }
            for i in 0..returned as usize {
                let filter = *entries.add(i);
                if !filter.is_null() {
                    let matches_provider = !(*filter).providerKey.is_null()
                        && *(*filter).providerKey == MONOLITH_PROVIDER_GUID;
                    let matches_sublayer = (*filter).subLayerKey == MONOLITH_SUBLAYER_GUID;
                    if matches_provider || matches_sublayer {
                        let fid = (*filter).filterId;
                        let del_res = FwpmFilterDeleteById0(engine, fid);
                        if del_res == ERROR_SUCCESS.0 {
                            deleted += 1;
                        } else if first_delete_err.is_none() {
                            first_delete_err = Some(del_res);
                        }
                    }
                }
            }
            FwpmFreeMemory0(&mut (entries as *mut _));
            if returned < 256 {
                break;
            }
        }
        let _ = FwpmFilterDestroyEnumHandle0(engine, enum_handle);
        if let Some(err) = enum_err {
            return Err(err);
        }
        if let Some(code) = first_delete_err {
            return Err(format!("FwpmFilterDeleteById0 failed: 0x{:08X}", code));
        }
        Ok(deleted)
    }

    unsafe fn add_v4_block_filter_on_layer(
        engine: HANDLE,
        layer_key: GUID,
        addr: u32,
        mask: u32,
        label: &str,
    ) -> Result<(), String> {
        let mut name = to_wide(label);
        let mut desc = to_wide("Monolith WFP IPv4 block");
        let mut provider_key = MONOLITH_PROVIDER_GUID;

        let mut addr_mask = FWP_V4_ADDR_AND_MASK { addr, mask };
        let mut cond = FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_V4_ADDR_MASK,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    v4AddrMask: &mut addr_mask,
                },
            },
        };

        let mut filter = FWPM_FILTER0 {
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(name.as_mut_ptr()),
                description: PWSTR(desc.as_mut_ptr()),
            },
            flags: FWPM_FILTER_FLAG_PERSISTENT,
            providerKey: &mut provider_key,
            layerKey: layer_key,
            subLayerKey: MONOLITH_SUBLAYER_GUID,
            weight: FWP_VALUE0 {
                r#type: FWP_UINT8,
                Anonymous: FWP_VALUE0_0 { uint8: 15 },
            },
            numFilterConditions: 1,
            filterCondition: &mut cond,
            ..Default::default()
        };
        filter.action.r#type = FWP_ACTION_BLOCK;

        let mut filter_id: u64 = 0;
        let res = FwpmFilterAdd0(engine, &filter, None, Some(&mut filter_id));
        if res != ERROR_SUCCESS.0 {
            return Err(format!("FwpmFilterAdd0 v4 failed: 0x{:08X}", res));
        }
        Ok(())
    }

    /// Install matching IPv4 block filters on BOTH ALE_AUTH_CONNECT_V4 (new flows) and
    /// OUTBOUND_TRANSPORT_V4 (immediately drops subsequent packets of already-open TCP & UDP/QUIC flows).
    unsafe fn add_v4_block_filter(
        engine: HANDLE,
        addr: u32,
        mask: u32,
        label: &str,
    ) -> Result<usize, String> {
        let mut added = 0usize;
        add_v4_block_filter_on_layer(engine, FWPM_LAYER_ALE_AUTH_CONNECT_V4, addr, mask, label)?;
        added += 1;
        add_v4_block_filter_on_layer(engine, FWPM_LAYER_OUTBOUND_TRANSPORT_V4, addr, mask, label)?;
        added += 1;
        Ok(added)
    }

    unsafe fn add_v6_block_filter_on_layer(
        engine: HANDLE,
        layer_key: GUID,
        addr: Ipv6Addr,
        label: &str,
    ) -> Result<(), String> {
        let mut name = to_wide(label);
        let mut desc = to_wide("Monolith WFP IPv6 block");
        let mut provider_key = MONOLITH_PROVIDER_GUID;

        let mut addr_mask = FWP_V6_ADDR_AND_MASK {
            addr: addr.octets(),
            prefixLength: 128,
        };
        let mut cond = FWPM_FILTER_CONDITION0 {
            fieldKey: FWPM_CONDITION_IP_REMOTE_ADDRESS,
            matchType: FWP_MATCH_EQUAL,
            conditionValue: FWP_CONDITION_VALUE0 {
                r#type: FWP_V6_ADDR_MASK,
                Anonymous: FWP_CONDITION_VALUE0_0 {
                    v6AddrMask: &mut addr_mask,
                },
            },
        };

        let mut filter = FWPM_FILTER0 {
            displayData: FWPM_DISPLAY_DATA0 {
                name: PWSTR(name.as_mut_ptr()),
                description: PWSTR(desc.as_mut_ptr()),
            },
            flags: FWPM_FILTER_FLAG_PERSISTENT,
            providerKey: &mut provider_key,
            layerKey: layer_key,
            subLayerKey: MONOLITH_SUBLAYER_GUID,
            weight: FWP_VALUE0 {
                r#type: FWP_UINT8,
                Anonymous: FWP_VALUE0_0 { uint8: 15 },
            },
            numFilterConditions: 1,
            filterCondition: &mut cond,
            ..Default::default()
        };
        filter.action.r#type = FWP_ACTION_BLOCK;

        let mut filter_id: u64 = 0;
        let res = FwpmFilterAdd0(engine, &filter, None, Some(&mut filter_id));
        if res != ERROR_SUCCESS.0 {
            return Err(format!("FwpmFilterAdd0 v6 failed: 0x{:08X}", res));
        }
        Ok(())
    }

    /// Install matching IPv6 block filters on BOTH ALE_AUTH_CONNECT_V6 (new flows) and
    /// OUTBOUND_TRANSPORT_V6 (immediately drops subsequent packets of already-open IPv6 TCP & UDP/QUIC flows).
    unsafe fn add_v6_block_filter(engine: HANDLE, addr: Ipv6Addr, label: &str) -> Result<usize, String> {
        let mut added = 0usize;
        add_v6_block_filter_on_layer(engine, FWPM_LAYER_ALE_AUTH_CONNECT_V6, addr, label)?;
        added += 1;
        add_v6_block_filter_on_layer(engine, FWPM_LAYER_OUTBOUND_TRANSPORT_V6, addr, label)?;
        added += 1;
        Ok(added)
    }

    pub fn apply_lock(sites: &[String], v4_ips: &[Ipv4Addr], v6_ips: &[Ipv6Addr]) -> EnforcementReport {
        let mut report = EnforcementReport::default();

        match enforce_hosts_inner(true, sites) {
            Ok(active) => report.hosts_active = active,
            Err(e) => append_error(&mut report.last_error, e),
        }

        let block_x_cidrs = sites.iter().any(|s| s.eq_ignore_ascii_case("x.com"));

        unsafe {
            let mut engine = HANDLE::default();
            let open_res = FwpmEngineOpen0(
                PCWSTR::null(),
                RPC_C_AUTHN_DEFAULT as u32,
                None,
                None,
                &mut engine,
            );
            if open_res == ERROR_SUCCESS.0 {
                let begin_res = FwpmTransactionBegin0(engine, 0);
                if begin_res == ERROR_SUCCESS.0 {
                    let mut ok = true;
                    if let Err(e) = ensure_wfp_provider_and_sublayer(engine) {
                        append_error(&mut report.last_error, e);
                        ok = false;
                    }
                    if ok {
                        if let Err(e) = clear_wfp_filters(engine) {
                            append_error(&mut report.last_error, e);
                            ok = false;
                        }
                    }
                    if ok {
                        let mut count = 0usize;

                        if block_x_cidrs {
                            for (net, mask, _) in X_IPV4_CIDRS {
                                let addr_u32 = u32::from_be_bytes(*net);
                                let mask_u32 = u32::from_be_bytes(*mask);
                                if let Ok(n) = add_v4_block_filter(
                                    engine,
                                    addr_u32,
                                    mask_u32,
                                    "Monolith X CIDR",
                                ) {
                                    count += n;
                                }
                            }
                        }

                        for ip in v4_ips {
                            let addr_u32 = u32::from_be_bytes(ip.octets());
                            if let Ok(n) = add_v4_block_filter(
                                engine,
                                addr_u32,
                                0xFFFF_FFFF,
                                &format!("Monolith IPv4 {}", ip),
                            ) {
                                count += n;
                            }
                        }

                        for ip in v6_ips {
                            if let Ok(n) =
                                add_v6_block_filter(engine, *ip, &format!("Monolith IPv6 {}", ip))
                            {
                                count += n;
                            }
                        }

                        let commit_res = FwpmTransactionCommit0(engine);
                        if commit_res == ERROR_SUCCESS.0 {
                            report.wfp_active = true;
                            report.wfp_filter_count = count;
                        } else {
                            let _ = FwpmTransactionAbort0(engine);
                            append_error(
                                &mut report.last_error,
                                format!("FwpmTransactionCommit0 failed: 0x{:08X}", commit_res),
                            );
                        }
                    } else {
                        let _ = FwpmTransactionAbort0(engine);
                    }
                } else {
                    append_error(
                        &mut report.last_error,
                        format!("FwpmTransactionBegin0 failed: 0x{:08X}", begin_res),
                    );
                }
                let _ = FwpmEngineClose0(engine);
            } else {
                append_error(
                    &mut report.last_error,
                    format!("WFP requires elevation/SYSTEM (0x{:08X})", open_res),
                );
            }
        }

        report.killed_connections = sever_active_connections(v4_ips, block_x_cidrs);
        flush_dns_cache();
        report
    }

    pub fn apply_unlock_for_mode(keep_hosts: bool) -> EnforcementReport {
        let mut report = EnforcementReport::default();
        if keep_hosts {
            report.hosts_active = true;
        } else {
            match enforce_hosts_inner(false, &[]) {
                Ok(_) => report.hosts_active = false,
                Err(e) => {
                    report.hosts_active = true;
                    append_error(&mut report.last_error, e);
                }
            }
        }

        unsafe {
            let mut engine = HANDLE::default();
            let open_res = FwpmEngineOpen0(
                PCWSTR::null(),
                RPC_C_AUTHN_DEFAULT as u32,
                None,
                None,
                &mut engine,
            );
            if open_res == ERROR_SUCCESS.0 {
                let begin_res = FwpmTransactionBegin0(engine, 0);
                if begin_res == ERROR_SUCCESS.0 {
                    match clear_wfp_filters(engine) {
                        Ok(_) => {
                            let commit_res = FwpmTransactionCommit0(engine);
                            if commit_res == ERROR_SUCCESS.0 {
                                report.wfp_active = false;
                                report.wfp_filter_count = 0;
                            } else {
                                let _ = FwpmTransactionAbort0(engine);
                                report.wfp_active = true;
                                append_error(
                                    &mut report.last_error,
                                    format!(
                                        "WFP unlock commit failed: 0x{:08X}",
                                        commit_res
                                    ),
                                );
                            }
                        }
                        Err(e) => {
                            let _ = FwpmTransactionAbort0(engine);
                            report.wfp_active = true;
                            append_error(&mut report.last_error, e);
                        }
                    }
                } else {
                    report.wfp_active = true;
                    append_error(
                        &mut report.last_error,
                        format!("WFP unlock transaction begin failed: 0x{:08X}", begin_res),
                    );
                }
                let _ = FwpmEngineClose0(engine);
            } else {
                report.wfp_active = true;
                append_error(
                    &mut report.last_error,
                    format!("WFP unlock open failed: 0x{:08X}", open_res),
                );
            }
        }
        if !keep_hosts {
            flush_dns_cache();
        }
        report
    }

    pub fn cleanup_all_enforcement() -> EnforcementReport {
        let mut report = EnforcementReport::default();
        match enforce_hosts_inner(false, &[]) {
            Ok(_) => report.hosts_active = false,
            Err(e) => {
                report.hosts_active = true;
                append_error(&mut report.last_error, e);
            }
        }
        unsafe {
            let mut engine = HANDLE::default();
            let open_res = FwpmEngineOpen0(
                PCWSTR::null(),
                RPC_C_AUTHN_DEFAULT as u32,
                None,
                None,
                &mut engine,
            );
            if open_res == ERROR_SUCCESS.0 {
                let begin_res = FwpmTransactionBegin0(engine, 0);
                if begin_res == ERROR_SUCCESS.0 {
                    match clear_wfp_filters(engine) {
                        Ok(_) => {
                            let sub_res =
                                FwpmSubLayerDeleteByKey0(engine, &MONOLITH_SUBLAYER_GUID);
                            if sub_res != ERROR_SUCCESS.0
                                && sub_res != FWP_E_SUBLAYER_NOT_FOUND_CODE
                            {
                                append_error(
                                    &mut report.last_error,
                                    format!("FwpmSubLayerDeleteByKey0 failed: 0x{:08X}", sub_res),
                                );
                            }
                            let prov_res =
                                FwpmProviderDeleteByKey0(engine, &MONOLITH_PROVIDER_GUID);
                            if prov_res != ERROR_SUCCESS.0
                                && prov_res != FWP_E_PROVIDER_NOT_FOUND_CODE
                            {
                                append_error(
                                    &mut report.last_error,
                                    format!("FwpmProviderDeleteByKey0 failed: 0x{:08X}", prov_res),
                                );
                            }
                            let commit_res = FwpmTransactionCommit0(engine);
                            if commit_res == ERROR_SUCCESS.0 {
                                report.wfp_active = false;
                                report.wfp_filter_count = 0;
                            } else {
                                let _ = FwpmTransactionAbort0(engine);
                                report.wfp_active = true;
                                append_error(
                                    &mut report.last_error,
                                    format!(
                                        "WFP cleanup commit failed: 0x{:08X}",
                                        commit_res
                                    ),
                                );
                            }
                        }
                        Err(e) => {
                            let _ = FwpmTransactionAbort0(engine);
                            report.wfp_active = true;
                            append_error(&mut report.last_error, e);
                        }
                    }
                } else {
                    report.wfp_active = true;
                    append_error(
                        &mut report.last_error,
                        format!("WFP cleanup transaction begin failed: 0x{:08X}", begin_res),
                    );
                }
                let _ = FwpmEngineClose0(engine);
            } else {
                report.wfp_active = true;
                append_error(
                    &mut report.last_error,
                    format!("WFP cleanup open failed: 0x{:08X}", open_res),
                );
            }
        }
        flush_dns_cache();
        report
    }
}

// ============================================================================
// MACOS: PF (Packet Filter) Kernel Anchor + State Kill + mDNSResponder Flush
// ============================================================================
#[cfg(target_os = "macos")]
mod platform {
    use super::*;
    use std::process::Command;

    const PF_ANCHOR_NAME: &str = "com.monolith";
    const PF_ANCHOR_FILE: &str = "/etc/pf.anchors/com.monolith";

    pub fn flush_dns_cache() {
        let _ = Command::new("dscacheutil").args(["-flushcache"]).output();
        let _ = Command::new("killall")
            .args(["-HUP", "mDNSResponder"])
            .output();
    }

    pub fn apply_lock(sites: &[String], v4_ips: &[Ipv4Addr], v6_ips: &[Ipv6Addr]) -> EnforcementReport {
        let mut report = EnforcementReport::default();

        match enforce_hosts_inner(true, sites) {
            Ok(active) => report.hosts_active = active,
            Err(e) => append_error(&mut report.last_error, e),
        }

        let block_x_cidrs = sites.iter().any(|s| s.eq_ignore_ascii_case("x.com"));
        let mut rules = String::new();
        let mut count = 0usize;

        if block_x_cidrs {
            for (net, _, prefix) in X_IPV4_CIDRS {
                rules.push_str(&format!(
                    "block drop out quick proto {{ tcp, udp }} to {}.{}.{}.{}/{}\n",
                    net[0], net[1], net[2], net[3], prefix
                ));
                count += 1;
            }
        }
        for ip in v4_ips {
            rules.push_str(&format!(
                "block drop out quick proto {{ tcp, udp }} to {}\n",
                ip
            ));
            count += 1;
        }
        for ip in v6_ips {
            rules.push_str(&format!(
                "block drop out quick proto {{ tcp, udp }} to {}\n",
                ip
            ));
            count += 1;
        }

        if fs::write(PF_ANCHOR_FILE, &rules).is_ok() {
            // Ensure /etc/pf.conf references our anchor once
            if let Ok(pf_conf) = fs::read_to_string("/etc/pf.conf") {
                if !pf_conf.contains("anchor \"com.monolith\"") {
                    let appended = format!(
                        "{}\nanchor \"com.monolith\"\nload anchor \"com.monolith\" from \"{}\"\n",
                        pf_conf.trim_end(),
                        PF_ANCHOR_FILE
                    );
                    let _ = fs::write("/etc/pf.conf", appended);
                    let _ = Command::new("pfctl").args(["-f", "/etc/pf.conf"]).output();
                }
            }
            let _ = Command::new("pfctl").args(["-e"]).output();
            if Command::new("pfctl")
                .args(["-a", PF_ANCHOR_NAME, "-f", PF_ANCHOR_FILE])
                .status()
                .is_ok_and(|s| s.success())
            {
                report.wfp_active = true;
                report.wfp_filter_count = count;
            }
            // Kill active PF states to blocked IPv4, IPv6, and X CIDRs
            for ip in v4_ips {
                let _ = Command::new("pfctl")
                    .args(["-k", "0.0.0.0/0", "-k", &ip.to_string()])
                    .output();
            }
            for ip in v6_ips {
                let _ = Command::new("pfctl")
                    .args(["-k", "::/0", "-k", &ip.to_string()])
                    .output();
            }
            if block_x_cidrs {
                for (net, _, prefix) in X_IPV4_CIDRS {
                    let cidr = format!("{}.{}.{}.{}/{}", net[0], net[1], net[2], net[3], prefix);
                    let _ = Command::new("pfctl")
                        .args(["-k", "0.0.0.0/0", "-k", &cidr])
                        .output();
                }
            }
        }

        flush_dns_cache();
        report
    }

    pub fn apply_unlock_for_mode(keep_hosts: bool) -> EnforcementReport {
        let mut report = EnforcementReport::default();
        if keep_hosts {
            report.hosts_active = true;
        } else {
            match enforce_hosts_inner(false, &[]) {
                Ok(_) => report.hosts_active = false,
                Err(e) => {
                    report.hosts_active = true;
                    append_error(&mut report.last_error, e);
                }
            }
        }
        match Command::new("pfctl")
            .args(["-a", PF_ANCHOR_NAME, "-F", "all"])
            .output()
        {
            Ok(out) if out.status.success() => {
                report.wfp_active = false;
                report.wfp_filter_count = 0;
            }
            Ok(out) => {
                report.wfp_active = true;
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                append_error(
                    &mut report.last_error,
                    format!("pfctl flush failed ({}): {}", out.status, stderr),
                );
            }
            Err(e) => {
                report.wfp_active = true;
                append_error(&mut report.last_error, format!("pfctl spawn failed: {}", e));
            }
        }
        if !keep_hosts {
            flush_dns_cache();
        }
        report
    }

    pub fn cleanup_all_enforcement() -> EnforcementReport {
        let mut report = apply_unlock_for_mode(false);
        if let Err(e) = fs::remove_file(PF_ANCHOR_FILE) {
            if e.kind() != std::io::ErrorKind::NotFound {
                append_error(
                    &mut report.last_error,
                    format!("remove {} failed: {}", PF_ANCHOR_FILE, e),
                );
            }
        }
        report
    }
}

// ============================================================================
// LINUX: nftables (Netfilter Kernel Hook) + resolvectl DNS Flush
// ============================================================================
#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub fn flush_dns_cache() {
        let _ = Command::new("resolvectl").args(["flush-caches"]).output();
        let _ = Command::new("systemd-resolve")
            .args(["--flush-caches"])
            .output();
    }

    pub fn apply_lock(sites: &[String], v4_ips: &[Ipv4Addr], v6_ips: &[Ipv6Addr]) -> EnforcementReport {
        let mut report = EnforcementReport::default();

        match enforce_hosts_inner(true, sites) {
            Ok(active) => report.hosts_active = active,
            Err(e) => append_error(&mut report.last_error, e),
        }

        let block_x_cidrs = sites.iter().any(|s| s.eq_ignore_ascii_case("x.com"));
        let mut script = String::from(
            "table inet monolith\n\
             delete table inet monolith\n\
             table inet monolith {\n\
               chain output {\n\
                 type filter hook output priority 0; policy accept;\n",
        );

        let mut count = 0usize;
        if block_x_cidrs {
            for (net, _, prefix) in X_IPV4_CIDRS {
                script.push_str(&format!(
                    "    ip daddr {}.{}.{}.{}/{} drop\n",
                    net[0], net[1], net[2], net[3], prefix
                ));
                count += 1;
            }
        }
        for ip in v4_ips {
            script.push_str(&format!("    ip daddr {} drop\n", ip));
            count += 1;
        }
        for ip in v6_ips {
            script.push_str(&format!("    ip6 daddr {} drop\n", ip));
            count += 1;
        }
        script.push_str("  }\n}\n");

        if let Ok(mut child) = Command::new("nft")
            .args(["-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(script.as_bytes());
            }
            if child.wait().is_ok_and(|s| s.success()) {
                report.wfp_active = true;
                report.wfp_filter_count = count;
            }
        }

        flush_dns_cache();
        report
    }

    pub fn apply_unlock_for_mode(keep_hosts: bool) -> EnforcementReport {
        let mut report = EnforcementReport::default();
        if keep_hosts {
            report.hosts_active = true;
        } else {
            match enforce_hosts_inner(false, &[]) {
                Ok(_) => report.hosts_active = false,
                Err(e) => {
                    report.hosts_active = true;
                    append_error(&mut report.last_error, e);
                }
            }
        }
        match Command::new("nft")
            .args(["delete", "table", "inet", "monolith"])
            .output()
        {
            Ok(out) if out.status.success() => {
                report.wfp_active = false;
                report.wfp_filter_count = 0;
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if stderr.to_lowercase().contains("no such file or directory") {
                    report.wfp_active = false;
                    report.wfp_filter_count = 0;
                } else {
                    report.wfp_active = true;
                    append_error(
                        &mut report.last_error,
                        format!("nft delete table failed ({}): {}", out.status, stderr),
                    );
                }
            }
            Err(e) => {
                report.wfp_active = true;
                append_error(&mut report.last_error, format!("nft spawn failed: {}", e));
            }
        }
        if !keep_hosts {
            flush_dns_cache();
        }
        report
    }

    pub fn cleanup_all_enforcement() -> EnforcementReport {
        apply_unlock_for_mode(false)
    }
}

pub fn flush_dns_cache() {
    platform::flush_dns_cache();
}

pub fn apply_lock(sites: &[String], v4_ips: &[Ipv4Addr], v6_ips: &[Ipv6Addr]) -> EnforcementReport {
    let _guard = enforcement_lock();
    platform::apply_lock(sites, v4_ips, v6_ips)
}

pub fn apply_unlock_for_mode(keep_hosts: bool) -> EnforcementReport {
    let _guard = enforcement_lock();
    platform::apply_unlock_for_mode(keep_hosts)
}

#[allow(dead_code)]
pub fn apply_unlock() -> EnforcementReport {
    apply_unlock_for_mode(false)
}

pub fn cleanup_all_enforcement() -> EnforcementReport {
    let _guard = enforcement_lock();
    platform::cleanup_all_enforcement()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_ip_filter_rejects_loopback_and_unspecified() {
        assert!(!is_valid_upstream_ip(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        assert!(!is_valid_upstream_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 1, 1))));
        assert!(!is_valid_upstream_ip(IpAddr::V4(Ipv4Addr::UNSPECIFIED)));
        assert!(!is_valid_upstream_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(!is_valid_upstream_ip(IpAddr::V6(Ipv6Addr::UNSPECIFIED)));
        assert!(is_valid_upstream_ip(IpAddr::V4(Ipv4Addr::new(104, 244, 42, 1))));
        assert!(is_valid_upstream_ip(IpAddr::V6(
            "2606:4700:4700::1111".parse().unwrap()
        )));
    }

    #[test]
    fn resolve_host_ips_rejects_empty_localhost_and_ip_literals() {
        assert!(resolve_host_ips("").is_empty());
        assert!(resolve_host_ips("   ").is_empty());
        assert!(resolve_host_ips("localhost").is_empty());
        assert!(resolve_host_ips("LOCALHOST.").is_empty());
        assert!(resolve_host_ips("127.0.0.1").is_empty());
        assert!(resolve_host_ips("::1").is_empty());
        assert!(resolve_host_ips("0.0.0.0").is_empty());
    }

    #[test]
    fn expand_domains_includes_spa_api_subdomains() {
        let domains = expand_domains_for_sites(&[
            "instagram.com".to_string(),
            "reddit.com".to_string(),
            "youtube.com".to_string(),
        ]);
        assert!(domains.contains(&"gateway.instagram.com".to_string()));
        assert!(domains.contains(&"gql.reddit.com".to_string()));
        assert!(domains.contains(&"youtubei.googleapis.com".to_string()));
    }

    #[test]
    fn recent_passthrough_ips_matches_only_blocked_sites() {
        let blocked_ip = IpAddr::V4(Ipv4Addr::new(157, 240, 22, 174));
        let other_ip = IpAddr::V4(Ipv4Addr::new(140, 82, 114, 4));
        record_passthrough_ips("gateway.instagram.com", &[blocked_ip]);
        record_passthrough_ips("github.com", &[other_ip]);

        let (v4, _v6) = recent_passthrough_ips_for_sites(
            &["instagram.com".to_string()],
            Duration::from_secs(60),
        );
        assert!(v4.contains(&Ipv4Addr::new(157, 240, 22, 174)));
        assert!(!v4.contains(&Ipv4Addr::new(140, 82, 114, 4)));
    }
}
