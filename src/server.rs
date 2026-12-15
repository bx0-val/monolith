use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::thread;
use std::time::Duration;

use rustls::{ServerConfig, ServerConnection, StreamOwned};

use crate::blocker;
use crate::state::{AppState, RankChange, SolveOutcome, TrafficMeter};
use crate::tls;

pub const BIND_ADDR: &str = "127.0.0.1:47391";
const UI_HTML: &str = include_str!("ui.html");
const FAVICON_ICO: &[u8] = include_bytes!("../assets/monolith.ico");

pub type SharedTlsConfig = Arc<RwLock<Option<Arc<ServerConfig>>>>;

#[derive(Deserialize)]
struct SolveRequest {
    target: String,
    grid: Vec<u8>,
    domain: Option<String>,
    #[serde(default)]
    allowances: Option<[u64; 3]>,
}

#[derive(Deserialize)]
struct AllowancesRequest {
    standard: u64,
    stretch: u64,
    killer: u64,
}

#[derive(Deserialize)]
struct AddSiteRequest {
    domain: String,
}

#[derive(Deserialize)]
struct DraftRequest {
    id: String,
    values: Vec<u8>,
    notes: Vec<u16>,
}

#[derive(Deserialize)]
struct HintRequest {
    target: String,
    grid: Vec<u8>,
    #[serde(default)]
    notes: Vec<u16>,
}

#[derive(Serialize)]
struct ApiResponse {
    ok: bool,
    message: String,
    disabled: bool,
}

fn write_http_response<W: Write>(
    stream: &mut W,
    status: u16,
    reason: &str,
    content_type: &str,
    body: &[u8],
) {
    let header = format!(
        "HTTP/1.1 {} {}\r\n\
         Content-Type: {}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store, no-cache, must-revalidate\r\n\
         Pragma: no-cache\r\n\
         Connection: close\r\n\r\n",
        status,
        reason,
        content_type,
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

pub fn reload_tls_for_sites(is_service: bool, sites: &[String], tls_slot: &SharedTlsConfig) {
    if tls::is_no_ca_mode(is_service) {
        return;
    }
    if let Ok(cfg) = tls::load_rustls_config(is_service, sites) {
        if let Ok(mut guard) = tls_slot.write() {
            *guard = Some(cfg);
        }
    }
}

fn handle_stream<S: Read + Write>(
    mut stream: S,
    is_service: bool,
    state: Arc<Mutex<AppState>>,
    tls_slot: SharedTlsConfig,
    disable_triggered: Arc<AtomicBool>,
) {
    let mut reader = BufReader::new(&mut stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }

    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let raw_path = parts.next().unwrap_or("/").to_string();
    let path = raw_path.split('?').next().unwrap_or("/").to_string();

    let mut content_length: usize = 0;
    loop {
        let mut line = String::new();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    break;
                }
                if let Some((k, v)) = trimmed.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        content_length = v.trim().parse().unwrap_or(0).min(65536);
                    }
                }
            }
        }
    }

    let mut body_buf = vec![0u8; content_length];
    if content_length > 0 && reader.read_exact(&mut body_buf).is_err() {
        return;
    }
    drop(reader);

    match (method.as_str(), path.as_str()) {
        ("GET", "/api/state") => {
            let pub_state = {
                let mut st = state.lock().unwrap();
                let _ = st.tick_session();
                st.to_public()
            };
            let json = serde_json::to_vec(&pub_state).unwrap_or_else(|_| b"{}".to_vec());
            write_http_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &json,
            );
        }
        ("POST", "/api/hint") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<HintRequest>(&body_str) {
                Ok(payload) => {
                    let res = {
                        let mut st = state.lock().unwrap();
                        st.get_hint(&payload.target, &payload.grid, &payload.notes)
                    };
                    match res {
                        Ok(hint) => {
                            let json = serde_json::to_vec(&hint).unwrap_or_else(|_| b"{}".to_vec());
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &json,
                            );
                        }
                        Err(msg) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: false,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                    }
                }
                Err(_) => {
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        br#"{"ok":false,"message":"Invalid hint request."}"#,
                    );
                }
            }
        }
        ("POST", "/api/draft") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            if let Ok(payload) = serde_json::from_str::<DraftRequest>(&body_str) {
                let mut st = state.lock().unwrap();
                let _ = st.save_draft(&payload.id, payload.values, payload.notes);
            }
            write_http_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                br#"{"ok":true}"#,
            );
        }
        ("POST", "/api/sites") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<AddSiteRequest>(&body_str) {
                Ok(payload) => {
                    let res = {
                        let mut st = state.lock().unwrap();
                        let added = st.add_site(&payload.domain);
                        let sites = st.data.blocked_sites.clone();
                        let locked = st.check_timer_and_lock_state();
                        (added, sites, locked)
                    };
                    match res.0 {
                        Ok(domain) => {
                            let sites = res.1;
                            let locked = res.2;
                            let no_ca = tls::is_no_ca_mode(is_service);
                            // Hot-reload TLS leaf cert with new domain SAN immediately
                            reload_tls_for_sites(is_service, &sites, &tls_slot);
                            if locked || !no_ca {
                                let _ = blocker::enforce_hosts(true, &sites);
                            }
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: format!("{} is now locked.", domain),
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Err(msg) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: false,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: false,
                        message: "Invalid request.".to_string(),
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
            }
        }
        ("POST", "/api/setup") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<AllowancesRequest>(&body_str) {
                Ok(payload) => {
                    let res = {
                        let mut st = state.lock().unwrap();
                        st.complete_setup(payload.standard, payload.stretch, payload.killer)
                    };
                    match res {
                        Ok((s, st_m, k)) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: format!(
                                    "Allowances locked in ({}m / {}m / {}m).",
                                    s, st_m, k
                                ),
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Err(msg) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: false,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: false,
                        message: "Invalid allowances payload.".to_string(),
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
            }
        }
        ("POST", "/api/allowances") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<AllowancesRequest>(&body_str) {
                Ok(payload) => {
                    let res = {
                        let mut st = state.lock().unwrap();
                        st.tighten_allowances(payload.standard, payload.stretch, payload.killer)
                    };
                    match res {
                        Ok((s, st_m, k)) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: format!(
                                    "Allowances tightened ({}m / {}m / {}m).",
                                    s, st_m, k
                                ),
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Err(msg) => {
                            let status = if msg.contains("Diabolical Sudoku") {
                                (403, "Forbidden")
                            } else {
                                (400, "Bad Request")
                            };
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: false,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                status.0,
                                status.1,
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: false,
                        message: "Invalid allowances payload.".to_string(),
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
            }
        }
        ("POST", "/api/solve") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<SolveRequest>(&body_str) {
                Ok(payload) => {
                    let allowances_tuple = payload.allowances.map(|a| (a[0], a[1], a[2]));
                    let (res, sites, locked) = {
                        let mut st = state.lock().unwrap();
                        let r = st.submit_solution(
                            &payload.target,
                            &payload.grid,
                            payload.domain.as_deref(),
                            allowances_tuple,
                        );
                        let s = st.data.blocked_sites.clone();
                        let l = st.check_timer_and_lock_state();
                        (r, s, l)
                    };
                    match res {
                        Ok(SolveOutcome::DisabledUtility) => {
                            disable_triggered.store(true, Ordering::Relaxed);
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: "Monolith disabled. Removing OS firewall rules and restoring access."
                                    .to_string(),
                                disabled: true,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Ok(SolveOutcome::UpdatedAllowances(s, st_m, k)) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: format!(
                                    "Allowances updated ({}m / {}m / {}m).",
                                    s, st_m, k
                                ),
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Ok(SolveOutcome::RemovedSite(dom)) => {
                            let no_ca = tls::is_no_ca_mode(is_service);
                            reload_tls_for_sites(is_service, &sites, &tls_slot);
                            if locked || !no_ca {
                                let _ = blocker::enforce_hosts(true, &sites);
                            }
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: format!("{} removed.", dom),
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Ok(SolveOutcome::UnlockedAccess(mins, rank_change)) => {
                            let no_ca = tls::is_no_ca_mode(is_service);
                            let report = blocker::apply_unlock_for_mode(!no_ca);
                            let skill_label = {
                                let mut st = state.lock().unwrap();
                                st.update_enforcement(report);
                                st.to_public().skill_label
                            };
                            let msg = match rank_change {
                                RankChange::Promoted => {
                                    format!("Ranked up to {}! Unlocked for {} minutes.", skill_label, mins)
                                }
                                RankChange::Demoted => {
                                    format!("Rank adjusted to {}. Unlocked for {} minutes.", skill_label, mins)
                                }
                                RankChange::Unchanged => format!("Unlocked for {} minutes.", mins),
                            };
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: true,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                200,
                                "OK",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                        Err(msg) => {
                            let resp = serde_json::to_vec(&ApiResponse {
                                ok: false,
                                message: msg,
                                disabled: false,
                            })
                            .unwrap();
                            write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json; charset=utf-8",
                                &resp,
                            );
                        }
                    }
                }
                Err(_) => {
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: false,
                        message: "Invalid request.".to_string(),
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
            }
        }
        ("POST", "/api/use-bank") => {
            let res = {
                let mut st = state.lock().unwrap();
                st.start_session()
            };
            match res {
                Ok(secs) => {
                    let no_ca = tls::is_no_ca_mode(is_service);
                    let report = blocker::apply_unlock_for_mode(!no_ca);
                    {
                        let mut st = state.lock().unwrap();
                        st.update_enforcement(report);
                    }
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: true,
                        message: format!("Session resumed ({}s banked).", secs),
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        200,
                        "OK",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
                Err(msg) => {
                    let resp = serde_json::to_vec(&ApiResponse {
                        ok: false,
                        message: msg,
                        disabled: false,
                    })
                    .unwrap();
                    write_http_response(
                        &mut stream,
                        400,
                        "Bad Request",
                        "application/json; charset=utf-8",
                        &resp,
                    );
                }
            }
        }
        ("POST", "/api/bank") | ("POST", "/api/relock") => {
            let banked = {
                let mut st = state.lock().unwrap();
                st.pause_and_bank()
            };
            shutdown_all_passthrough_tunnels();
            let msg = if banked > 0 {
                format!("Paused and banked ({}s saved).", banked)
            } else {
                "Locked.".to_string()
            };
            let resp = serde_json::to_vec(&ApiResponse {
                ok: true,
                message: msg,
                disabled: false,
            })
            .unwrap();
            write_http_response(
                &mut stream,
                200,
                "OK",
                "application/json; charset=utf-8",
                &resp,
            );
        }
        ("GET", "/favicon.ico") => {
            write_http_response(&mut stream, 200, "OK", "image/x-icon", FAVICON_ICO);
        }
        ("GET", _) => {
            let header = format!(
                "HTTP/1.1 200 OK\r\n\
                 Content-Type: text/html; charset=utf-8\r\n\
                 Content-Length: {}\r\n\
                 Cache-Control: no-store, no-cache, must-revalidate\r\n\
                 Pragma: no-cache\r\n\
                 Clear-Site-Data: \"cache\"\r\n\
                 Connection: close\r\n\r\n",
                UI_HTML.len()
            );
            let _ = stream.write_all(header.as_bytes());
            let _ = stream.write_all(UI_HTML.as_bytes());
            let _ = stream.flush();
        }
        _ => {
            write_http_response(&mut stream, 405, "Method Not Allowed", "text/plain", b"");
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum ListenerKind {
    ManagementHttp,
    InterceptHttp,
    InterceptHttps,
}

fn is_state_locked(state: &Arc<Mutex<AppState>>) -> bool {
    match state.lock() {
        Ok(mut st) => st.tick_session().is_locked(),
        Err(_) => true,
    }
}

struct ActiveConnGuard {
    meter: Arc<TrafficMeter>,
}

impl ActiveConnGuard {
    fn new(meter: Arc<TrafficMeter>) -> Self {
        meter.record_conn_open();
        Self { meter }
    }
}

impl Drop for ActiveConnGuard {
    fn drop(&mut self) {
        self.meter.record_conn_close();
    }
}

fn is_passthrough_host(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if h.is_empty() || h.len() > 253 || !h.contains('.') {
        return false;
    }
    if h == "localhost" || h.ends_with(".localhost") {
        return false;
    }
    let unbracketed = h.trim_start_matches('[').trim_end_matches(']');
    if unbracketed.parse::<IpAddr>().is_ok() {
        return false;
    }
    h.bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
}

/// Extract the SNI hostname (TLS extension 0x0000) from a TLS ClientHello record.
pub(crate) fn extract_tls_sni(data: &[u8]) -> Option<String> {
    // TLS record header: ContentType (1) + Version (2) + Length (2)
    if data.len() < 5 {
        return None;
    }
    if data[0] != 0x16 || data[1] != 0x03 {
        return None;
    }
    let record_len = u16::from_be_bytes([data[3], data[4]]) as usize;
    let record_end = (5 + record_len).min(data.len());

    // Handshake header: HandshakeType (1) + Length (3)
    let mut pos = 5;
    if pos + 4 > record_end {
        return None;
    }
    if data[pos] != 0x01 {
        // Not a ClientHello
        return None;
    }
    let handshake_len = ((data[pos + 1] as usize) << 16)
        | ((data[pos + 2] as usize) << 8)
        | (data[pos + 3] as usize);
    pos += 4;
    let hello_end = (pos + handshake_len).min(record_end);

    // ClientVersion (2) + Random (32)
    if pos + 34 > hello_end {
        return None;
    }
    pos += 34;

    // SessionID (1-byte length + bytes)
    if pos + 1 > hello_end {
        return None;
    }
    let sid_len = data[pos] as usize;
    pos += 1;
    if pos + sid_len > hello_end {
        return None;
    }
    pos += sid_len;

    // CipherSuites (2-byte length + bytes)
    if pos + 2 > hello_end {
        return None;
    }
    let cs_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2;
    if pos + cs_len > hello_end {
        return None;
    }
    pos += cs_len;

    // CompressionMethods (1-byte length + bytes)
    if pos + 1 > hello_end {
        return None;
    }
    let cm_len = data[pos] as usize;
    pos += 1;
    if pos + cm_len > hello_end {
        return None;
    }
    pos += cm_len;

    // Extensions (optional 2-byte length + extension entries)
    if pos + 2 > hello_end {
        return None;
    }
    let ext_total_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total_len).min(hello_end);

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([data[pos], data[pos + 1]]);
        let ext_len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos + ext_len > ext_end {
            break;
        }
        if ext_type == 0x0000 {
            if ext_len < 2 {
                return None;
            }
            let list_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            let mut p = pos + 2;
            let list_end = (p + list_len).min(pos + ext_len);
            while p + 3 <= list_end {
                let name_type = data[p];
                let name_len = u16::from_be_bytes([data[p + 1], data[p + 2]]) as usize;
                p += 3;
                if p + name_len > list_end {
                    break;
                }
                if name_type == 0x00 && name_len > 0 {
                    let sni = std::str::from_utf8(&data[p..p + name_len]).ok()?;
                    let normalized = sni.trim().trim_end_matches('.').to_ascii_lowercase();
                    if !normalized.is_empty() {
                        return Some(normalized);
                    }
                }
                p += name_len;
            }
            return None;
        }
        pos += ext_len;
    }

    None
}

fn read_tls_client_hello(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut header = [0u8; 5];
    stream.read_exact(&mut header).ok()?;
    if header[0] != 0x16 || header[1] != 0x03 {
        return None;
    }
    let record_len = u16::from_be_bytes([header[3], header[4]]) as usize;
    if record_len == 0 || record_len > 18432 {
        return None;
    }
    let mut buf = vec![0u8; 5 + record_len];
    buf[..5].copy_from_slice(&header);
    stream.read_exact(&mut buf[5..]).ok()?;
    Some(buf)
}

fn extract_http_host(data: &[u8]) -> Option<String> {
    let header_end = data
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .unwrap_or(data.len());
    let head = std::str::from_utf8(&data[..header_end]).ok()?;
    for line in head.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("host") {
                let val = v.trim();
                let host = if val.starts_with('[') {
                    // Bracketed IPv6 literal
                    val
                } else if let Some((h, _port)) = val.split_once(':') {
                    h
                } else {
                    val
                };
                let normalized = host.trim().trim_end_matches('.').to_ascii_lowercase();
                if !normalized.is_empty() {
                    return Some(normalized);
                }
            }
        }
    }
    None
}

fn read_initial_http_bytes(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut buf = Vec::with_capacity(2048);
    let mut chunk = [0u8; 2048];
    while buf.len() < 16384 {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    return Some(buf);
                }
            }
            Err(_) => break,
        }
    }
    if buf.is_empty() {
        None
    } else {
        Some(buf)
    }
}

fn connect_upstream(host: &str, port: u16) -> Option<TcpStream> {
    let mut ips: Vec<IpAddr> = blocker::resolve_host_ips(host)
        .into_iter()
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect();
    if ips.is_empty() {
        return None;
    }
    // Prefer IPv4 first to avoid slow IPv6 timeouts on IPv4-only networks
    ips.sort_by_key(|ip| if ip.is_ipv4() { 0u8 } else { 1u8 });

    for ip in ips.into_iter().take(4) {
        let addr = SocketAddr::new(ip, port);
        if let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_secs(4)) {
            let _ = stream.set_nodelay(true);
            return Some(stream);
        }
    }
    None
}

fn copy_one_way(
    mut src: TcpStream,
    mut dst: TcpStream,
    locked_flag: Arc<AtomicBool>,
    traffic_meter: Arc<TrafficMeter>,
    stop_flag: Arc<AtomicBool>,
    done: Arc<AtomicBool>,
) {
    let mut buf = [0u8; 16384];
    while !done.load(Ordering::Relaxed) && !stop_flag.load(Ordering::Relaxed) {
        if locked_flag.load(Ordering::Acquire) {
            done.store(true, Ordering::Relaxed);
            let _ = src.shutdown(Shutdown::Both);
            let _ = dst.shutdown(Shutdown::Both);
            return;
        }
        match src.read(&mut buf) {
            Ok(0) => {
                let _ = dst.shutdown(Shutdown::Write);
                return;
            }
            Ok(n) => {
                if dst.write_all(&buf[..n]).is_err() {
                    done.store(true, Ordering::Relaxed);
                    let _ = src.shutdown(Shutdown::Both);
                    let _ = dst.shutdown(Shutdown::Both);
                    return;
                }
                traffic_meter.record_bytes(n as u64);
            }
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => {
                done.store(true, Ordering::Relaxed);
                let _ = src.shutdown(Shutdown::Both);
                let _ = dst.shutdown(Shutdown::Both);
                return;
            }
        }
    }
    let _ = src.shutdown(Shutdown::Both);
    let _ = dst.shutdown(Shutdown::Both);
}

fn active_tunnels() -> &'static Mutex<HashMap<u64, (TcpStream, TcpStream)>> {
    static TUNNELS: OnceLock<Mutex<HashMap<u64, (TcpStream, TcpStream)>>> = OnceLock::new();
    TUNNELS.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_TUNNEL_ID: AtomicU64 = AtomicU64::new(1);

struct ActiveTunnelGuard {
    id: u64,
}

impl ActiveTunnelGuard {
    fn register(client: &TcpStream, upstream: &TcpStream) -> Option<Self> {
        let c = client.try_clone().ok()?;
        let u = upstream.try_clone().ok()?;
        let id = NEXT_TUNNEL_ID.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut guard) = active_tunnels().lock() {
            guard.insert(id, (c, u));
        }
        Some(Self { id })
    }
}

impl Drop for ActiveTunnelGuard {
    fn drop(&mut self) {
        if let Ok(mut guard) = active_tunnels().lock() {
            guard.remove(&self.id);
        }
    }
}

/// Immediately shut down every active passthrough tunnel (client + upstream sockets)
/// so browsers evict stale HTTP/2 keep-alive connections at t=0ms on expiry/pause.
pub fn shutdown_all_passthrough_tunnels() {
    let drained: Vec<(TcpStream, TcpStream)> = {
        let mut guard = active_tunnels().lock().unwrap_or_else(|e| e.into_inner());
        guard.drain().map(|(_, pair)| pair).collect()
    };
    for (c, u) in drained {
        let _ = c.shutdown(Shutdown::Both);
        let _ = u.shutdown(Shutdown::Both);
    }
}

fn splice_streams(
    client: TcpStream,
    upstream: TcpStream,
    locked_flag: Arc<AtomicBool>,
    traffic_meter: Arc<TrafficMeter>,
    stop_flag: Arc<AtomicBool>,
) {
    let _ = client.set_nodelay(true);
    let _ = upstream.set_nodelay(true);
    let _ = client.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = upstream.set_read_timeout(Some(Duration::from_millis(250)));
    let _ = client.set_write_timeout(Some(Duration::from_secs(5)));
    let _ = upstream.set_write_timeout(Some(Duration::from_secs(5)));

    let _tunnel_guard = ActiveTunnelGuard::register(&client, &upstream);

    let (Ok(client_r), Ok(upstream_w)) = (client.try_clone(), upstream.try_clone()) else {
        return;
    };

    let done = Arc::new(AtomicBool::new(false));
    let done_bg = Arc::clone(&done);
    let locked_bg = Arc::clone(&locked_flag);
    let meter_bg = Arc::clone(&traffic_meter);
    let stop_bg = Arc::clone(&stop_flag);

    let bg = thread::spawn(move || {
        copy_one_way(upstream, client, locked_bg, meter_bg, stop_bg, done_bg);
    });

    copy_one_way(client_r, upstream_w, locked_flag, traffic_meter, stop_flag, done);
    let _ = bg.join();
}

fn handle_tls_passthrough(
    mut client: TcpStream,
    locked_flag: Arc<AtomicBool>,
    traffic_meter: Arc<TrafficMeter>,
    stop_flag: Arc<AtomicBool>,
) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = client.set_write_timeout(Some(Duration::from_secs(5)));

    let Some(hello_bytes) = read_tls_client_hello(&mut client) else {
        return;
    };
    let Some(sni) = extract_tls_sni(&hello_bytes) else {
        return;
    };
    if !is_passthrough_host(&sni) {
        return;
    }
    let Some(mut upstream) = connect_upstream(&sni, 443) else {
        return;
    };
    let _ = upstream.set_write_timeout(Some(Duration::from_secs(5)));
    if upstream.write_all(&hello_bytes).is_err() {
        return;
    }
    let _conn_guard = ActiveConnGuard::new(Arc::clone(&traffic_meter));
    traffic_meter.record_bytes(hello_bytes.len() as u64);
    splice_streams(client, upstream, locked_flag, traffic_meter, stop_flag);
}

fn handle_http_passthrough(
    mut client: TcpStream,
    locked_flag: Arc<AtomicBool>,
    traffic_meter: Arc<TrafficMeter>,
    stop_flag: Arc<AtomicBool>,
) {
    let _ = client.set_read_timeout(Some(Duration::from_secs(3)));
    let _ = client.set_write_timeout(Some(Duration::from_secs(5)));

    let Some(initial_bytes) = read_initial_http_bytes(&mut client) else {
        return;
    };
    let Some(host) = extract_http_host(&initial_bytes) else {
        return;
    };
    if !is_passthrough_host(&host) {
        return;
    }
    let Some(mut upstream) = connect_upstream(&host, 80) else {
        return;
    };
    let _ = upstream.set_write_timeout(Some(Duration::from_secs(5)));
    if upstream.write_all(&initial_bytes).is_err() {
        return;
    }
    let _conn_guard = ActiveConnGuard::new(Arc::clone(&traffic_meter));
    traffic_meter.record_bytes(initial_bytes.len() as u64);
    splice_streams(client, upstream, locked_flag, traffic_meter, stop_flag);
}

fn spawn_listener(
    addr: &'static str,
    kind: ListenerKind,
    is_service: bool,
    tls_slot: SharedTlsConfig,
    state: Arc<Mutex<AppState>>,
    locked_flag: Arc<AtomicBool>,
    traffic_meter: Arc<TrafficMeter>,
    disable_triggered: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
) {
    thread::spawn(move || {
        let Ok(listener) = TcpListener::bind(addr) else {
            return;
        };
        let _ = listener.set_nonblocking(true);

        while !stop_flag.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((tcp, _)) => {
                    let _ = tcp.set_nonblocking(false);
                    let _ = tcp.set_read_timeout(Some(Duration::from_secs(5)));
                    let _ = tcp.set_write_timeout(Some(Duration::from_secs(5)));
                    let st = Arc::clone(&state);
                    let lf = Arc::clone(&locked_flag);
                    let tm = Arc::clone(&traffic_meter);
                    let dis = Arc::clone(&disable_triggered);
                    let slot = Arc::clone(&tls_slot);
                    let stop = Arc::clone(&stop_flag);

                    thread::spawn(move || match kind {
                        ListenerKind::ManagementHttp => {
                            handle_stream(tcp, is_service, st, slot, dis);
                        }
                        ListenerKind::InterceptHttp => {
                            if is_state_locked(&st) {
                                handle_stream(tcp, is_service, st, slot, dis);
                            } else {
                                handle_http_passthrough(tcp, lf, tm, stop);
                            }
                        }
                        ListenerKind::InterceptHttps => {
                            if is_state_locked(&st) {
                                let cfg_opt = slot.read().ok().and_then(|g| g.clone());
                                if let Some(tls_cfg) = cfg_opt {
                                    if let Ok(conn) = ServerConnection::new(tls_cfg) {
                                        let tls_stream = StreamOwned::new(conn, tcp);
                                        handle_stream(tls_stream, is_service, st, slot, dis);
                                    }
                                }
                            } else {
                                handle_tls_passthrough(tcp, lf, tm, stop);
                            }
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(25));
                }
                Err(_) => {
                    thread::sleep(Duration::from_millis(50));
                }
            }
        }
    });
}

/// Start HTTP (47391, 80) and hot-reloadable HTTPS/TLS (443) listeners on IPv4 & IPv6 loopback
pub fn start_all_servers(
    is_service: bool,
    state: Arc<Mutex<AppState>>,
    disable_triggered: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
) -> SharedTlsConfig {
    let no_ca = tls::is_no_ca_mode(is_service);
    let (initial_sites, locked_flag, traffic_meter) = {
        let st = state.lock().unwrap();
        (
            st.data.blocked_sites.clone(),
            Arc::clone(&st.locked_flag),
            Arc::clone(&st.traffic_meter),
        )
    };

    let initial_tls = if no_ca {
        None
    } else {
        tls::load_rustls_config(is_service, &initial_sites).ok()
    };
    let tls_slot: SharedTlsConfig = Arc::new(RwLock::new(initial_tls));

    let mut bindings: Vec<(&'static str, ListenerKind)> = vec![
        (BIND_ADDR, ListenerKind::ManagementHttp),
        ("127.0.0.1:80", ListenerKind::InterceptHttp),
        ("[::1]:80", ListenerKind::InterceptHttp),
    ];
    if !no_ca {
        bindings.push(("127.0.0.1:443", ListenerKind::InterceptHttps));
        bindings.push(("[::1]:443", ListenerKind::InterceptHttps));
    }

    for (addr, kind) in bindings {
        spawn_listener(
            addr,
            kind,
            is_service,
            Arc::clone(&tls_slot),
            Arc::clone(&state),
            Arc::clone(&locked_flag),
            Arc::clone(&traffic_meter),
            Arc::clone(&disable_triggered),
            Arc::clone(&stop_flag),
        );
    }

    tls_slot
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_client_hello(sni: Option<&str>, extra_exts: bool) -> Vec<u8> {
        let mut exts = Vec::new();

        if extra_exts {
            // GREASE extension (0x0a0a, empty)
            exts.extend_from_slice(&[0x0a, 0x0a, 0x00, 0x00]);
        }

        if let Some(host) = sni {
            let host_bytes = host.as_bytes();
            let entry_len = 1 + 2 + host_bytes.len();
            let ext_len = 2 + entry_len;
            exts.extend_from_slice(&0x0000u16.to_be_bytes());
            exts.extend_from_slice(&(ext_len as u16).to_be_bytes());
            exts.extend_from_slice(&(entry_len as u16).to_be_bytes());
            exts.push(0x00); // host_name
            exts.extend_from_slice(&(host_bytes.len() as u16).to_be_bytes());
            exts.extend_from_slice(host_bytes);
        }

        if extra_exts {
            // supported_versions (0x002b) -> TLS 1.3 (0x0304)
            exts.extend_from_slice(&[0x00, 0x2b, 0x00, 0x03, 0x02, 0x03, 0x04]);
        }

        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]); // ClientVersion TLS 1.2
        body.extend_from_slice(&[0x11; 32]); // Random
        body.push(32); // Session ID len (Chrome-like 32-byte legacy session ID)
        body.extend_from_slice(&[0x22; 32]);
        // Cipher suites (2 suites = 4 bytes)
        body.extend_from_slice(&4u16.to_be_bytes());
        body.extend_from_slice(&[0x13, 0x01, 0x13, 0x02]);
        // Compression methods (1 byte: null)
        body.push(1);
        body.push(0x00);

        if !exts.is_empty() {
            body.extend_from_slice(&(exts.len() as u16).to_be_bytes());
            body.extend_from_slice(&exts);
        }

        let mut handshake = Vec::new();
        handshake.push(0x01); // ClientHello
        let hlen = body.len();
        handshake.push(((hlen >> 16) & 0xff) as u8);
        handshake.push(((hlen >> 8) & 0xff) as u8);
        handshake.push((hlen & 0xff) as u8);
        handshake.extend_from_slice(&body);

        let mut record = Vec::new();
        record.push(0x16); // Handshake
        record.extend_from_slice(&[0x03, 0x01]); // TLS 1.0 record layer
        record.extend_from_slice(&(handshake.len() as u16).to_be_bytes());
        record.extend_from_slice(&handshake);
        record
    }

    #[test]
    fn test_extract_tls_sni_chrome_like() {
        let record = build_client_hello(Some("www.instagram.com"), true);
        assert_eq!(
            extract_tls_sni(&record),
            Some("www.instagram.com".to_string())
        );
    }

    #[test]
    fn test_extract_tls_sni_normalizes_case_and_trailing_dot() {
        let record = build_client_hello(Some("X.COM."), false);
        assert_eq!(extract_tls_sni(&record), Some("x.com".to_string()));
    }

    #[test]
    fn test_extract_tls_sni_missing_sni_extension() {
        let record = build_client_hello(None, true);
        assert_eq!(extract_tls_sni(&record), None);
    }

    #[test]
    fn test_extract_tls_sni_no_extensions() {
        let record = build_client_hello(None, false);
        assert_eq!(extract_tls_sni(&record), None);
    }

    #[test]
    fn test_extract_tls_sni_truncated_and_invalid() {
        assert_eq!(extract_tls_sni(&[]), None);
        assert_eq!(extract_tls_sni(&[0x16, 0x03, 0x01]), None);

        let valid = build_client_hello(Some("x.com"), true);
        for cut in 0..valid.len().saturating_sub(15) {
            // Must never panic on any truncation boundary
            let _ = extract_tls_sni(&valid[..cut]);
        }
        // Truncated right before SNI bytes should return None
        assert_eq!(extract_tls_sni(&valid[..40]), None);
    }

    #[test]
    fn test_extract_tls_sni_non_tls_bytes() {
        let http = b"GET / HTTP/1.1\r\nHost: x.com\r\n\r\n";
        assert_eq!(extract_tls_sni(http), None);
        assert_eq!(extract_tls_sni(&[0x00, 0x01, 0x02, 0x03, 0x04, 0x05]), None);
    }

    #[test]
    fn test_extract_http_host_and_passthrough_validation() {
        let req = b"GET /home HTTP/1.1\r\nHost: www.x.com:80\r\nUser-Agent: test\r\n\r\n";
        assert_eq!(extract_http_host(req), Some("www.x.com".to_string()));

        let no_host = b"GET / HTTP/1.1\r\nUser-Agent: test\r\n\r\n";
        assert_eq!(extract_http_host(no_host), None);

        assert!(is_passthrough_host("x.com"));
        assert!(is_passthrough_host("www.instagram.com"));
        assert!(!is_passthrough_host("localhost"));
        assert!(!is_passthrough_host("sub.localhost"));
        assert!(!is_passthrough_host("127.0.0.1"));
        assert!(!is_passthrough_host("::1"));
        assert!(!is_passthrough_host("[::1]"));
        assert!(!is_passthrough_host("104.244.42.1"));
        assert!(!is_passthrough_host(""));
    }

    #[test]
    fn test_hint_json_contract_fields() {
        let ch = crate::sudoku::generate_killer_sudoku();
        let hint = crate::sudoku::compute_technique_hint(&ch, &ch.puzzle);
        let val: serde_json::Value = serde_json::to_value(&hint).expect("serialize hint");
        let obj = val.as_object().expect("hint must be a JSON object");
        for key in [
            "technique",
            "nudge",
            "walkthrough",
            "target_cells",
            "context_cells",
            "eliminate_cells",
            "eliminate_digits",
            "focus_digits",
            "focus_cages",
            "candidate_combos",
            "is_conflict",
            "message",
        ] {
            assert!(obj.contains_key(key), "Missing JSON field '{}' in /api/hint response", key);
        }
        assert!(obj["target_cells"].is_array());
        assert!(obj["context_cells"].is_array());
        assert!(obj["eliminate_cells"].is_array());
        assert!(obj["eliminate_digits"].is_array());
        assert!(obj["focus_digits"].is_array());
        assert!(obj["focus_cages"].is_array());
        assert!(obj["candidate_combos"].is_array());
        assert!(obj["is_conflict"].is_boolean());
    }
}
