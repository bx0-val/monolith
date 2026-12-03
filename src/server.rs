use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::thread;
use std::time::Duration;

use rustls::{ServerConfig, ServerConnection, StreamOwned};

use crate::blocker;
use crate::state::{AppState, SolveOutcome};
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
                let _ = st.check_timer_and_lock_state();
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
                        let st = state.lock().unwrap();
                        st.get_hint(&payload.target, &payload.grid)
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
                            // Hot-reload TLS leaf cert with new domain SAN immediately
                            reload_tls_for_sites(is_service, &sites, &tls_slot);
                            if locked {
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
        ("POST", "/api/solve") => {
            let body_str = String::from_utf8_lossy(&body_buf);
            match serde_json::from_str::<SolveRequest>(&body_str) {
                Ok(payload) => {
                    let (res, sites, locked) = {
                        let mut st = state.lock().unwrap();
                        let r = st.submit_solution(
                            &payload.target,
                            &payload.grid,
                            payload.domain.as_deref(),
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
                                message: "Monolith disabled. Removing Ring-0 filters and restoring access."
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
                        Ok(SolveOutcome::RemovedSite(dom)) => {
                            reload_tls_for_sites(is_service, &sites, &tls_slot);
                            if locked {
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
                        Ok(SolveOutcome::UnlockedAccess(mins, ranked_up)) => {
                            let report = blocker::apply_unlock();
                            {
                                let mut st = state.lock().unwrap();
                                st.update_enforcement(report);
                            }
                            let msg = if ranked_up {
                                format!("Rank up! Unlocked for {} minutes.", mins)
                            } else {
                                format!("Unlocked for {} minutes.", mins)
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
        ("POST", "/api/relock") => {
            {
                let mut st = state.lock().unwrap();
                st.relock_now();
            }
            let resp = serde_json::to_vec(&ApiResponse {
                ok: true,
                message: "Locked.".to_string(),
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
            write_http_response(
                &mut stream,
                200,
                "OK",
                "text/html; charset=utf-8",
                UI_HTML.as_bytes(),
            );
        }
        _ => {
            write_http_response(&mut stream, 405, "Method Not Allowed", "text/plain", b"");
        }
    }
}

fn spawn_listener(
    addr: &'static str,
    use_tls: bool,
    is_service: bool,
    tls_slot: SharedTlsConfig,
    state: Arc<Mutex<AppState>>,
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
                    let dis = Arc::clone(&disable_triggered);
                    let slot = Arc::clone(&tls_slot);

                    thread::spawn(move || {
                        if use_tls {
                            let cfg_opt = slot.read().ok().and_then(|g| g.clone());
                            if let Some(tls_cfg) = cfg_opt {
                                if let Ok(conn) = ServerConnection::new(tls_cfg) {
                                    let tls_stream = StreamOwned::new(conn, tcp);
                                    handle_stream(tls_stream, is_service, st, slot, dis);
                                }
                            }
                        } else {
                            handle_stream(tcp, is_service, st, slot, dis);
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
    let initial_sites = {
        let st = state.lock().unwrap();
        st.data.blocked_sites.clone()
    };

    let initial_tls = if no_ca {
        None
    } else {
        tls::load_rustls_config(is_service, &initial_sites).ok()
    };
    let tls_slot: SharedTlsConfig = Arc::new(RwLock::new(initial_tls));

    let mut bindings: Vec<(&'static str, bool)> = vec![
        (BIND_ADDR, false),
        ("127.0.0.1:80", false),
        ("[::1]:80", false),
    ];
    if !no_ca {
        bindings.push(("127.0.0.1:443", true));
        bindings.push(("[::1]:443", true));
    }

    for (addr, use_tls) in bindings {
        spawn_listener(
            addr,
            use_tls,
            is_service,
            Arc::clone(&tls_slot),
            Arc::clone(&state),
            Arc::clone(&disable_triggered),
            Arc::clone(&stop_flag),
        );
    }

    tls_slot
}
