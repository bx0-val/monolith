mod blocker;
mod server;
mod service;
mod state;
mod sudoku;
mod tls;

use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

#[cfg(any(windows, test))]
const TARGET_WINDOW_WIDTH: i64 = 560;
#[cfg(any(windows, test))]
const TARGET_WINDOW_HEIGHT: i64 = 600;
#[cfg(any(windows, test))]
const MIN_WINDOW_WIDTH: i64 = 460;
#[cfg(any(windows, test))]
const MAX_WINDOW_WIDTH: i64 = 720;
#[cfg(any(windows, test))]
const MIN_WINDOW_HEIGHT: i64 = 480;
#[cfg(any(windows, test))]
const MAX_WINDOW_HEIGHT: i64 = 760;

#[cfg(any(windows, test))]
fn app_placement_key_segments(bind_addr: &str) -> Vec<String> {
    let host = bind_addr.split(':').next().unwrap_or("127.0.0.1");
    let app_name = format!("{}_/", host);
    app_name.split('.').map(|s| s.to_string()).collect()
}

#[cfg(any(windows, test))]
fn ensure_object<'a>(
    map: &'a mut serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> &'a mut serde_json::Map<String, serde_json::Value> {
    let entry = map
        .entry(key.to_string())
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
    if !entry.is_object() {
        *entry = serde_json::Value::Object(serde_json::Map::new());
    }
    entry.as_object_mut().expect("entry ensured to be object")
}

#[cfg(any(windows, test))]
fn normalize_placement_dict(placement: &mut serde_json::Map<String, serde_json::Value>) -> bool {
    let maximized = placement
        .get("maximized")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let left = placement.get("left").and_then(|v| v.as_i64());
    let top = placement.get("top").and_then(|v| v.as_i64());
    let right = placement.get("right").and_then(|v| v.as_i64());
    let bottom = placement.get("bottom").and_then(|v| v.as_i64());

    let valid_compact = match (left, top, right, bottom) {
        (Some(l), Some(t), Some(r), Some(b)) => {
            let w = r - l;
            let h = b - t;
            !maximized
                && (MIN_WINDOW_WIDTH..=MAX_WINDOW_WIDTH).contains(&w)
                && (MIN_WINDOW_HEIGHT..=MAX_WINDOW_HEIGHT).contains(&h)
        }
        _ => false,
    };

    if valid_compact {
        return false;
    }

    let (new_left, new_top) = match (
        placement.get("work_area_left").and_then(|v| v.as_i64()),
        placement.get("work_area_top").and_then(|v| v.as_i64()),
        placement.get("work_area_right").and_then(|v| v.as_i64()),
        placement.get("work_area_bottom").and_then(|v| v.as_i64()),
    ) {
        (Some(wl), Some(wt), Some(wr), Some(wb)) if wr > wl && wb > wt => {
            let l = wl + ((wr - wl - TARGET_WINDOW_WIDTH).max(0) / 2);
            let t = wt + ((wb - wt - TARGET_WINDOW_HEIGHT).max(0) / 2);
            (l, t)
        }
        _ => (160, 100),
    };

    placement.insert("left".to_string(), serde_json::json!(new_left));
    placement.insert("top".to_string(), serde_json::json!(new_top));
    placement.insert(
        "right".to_string(),
        serde_json::json!(new_left + TARGET_WINDOW_WIDTH),
    );
    placement.insert(
        "bottom".to_string(),
        serde_json::json!(new_top + TARGET_WINDOW_HEIGHT),
    );
    placement.insert("maximized".to_string(), serde_json::json!(false));
    placement.insert("docked".to_string(), serde_json::json!(false));
    true
}

/// Edge/Chrome ignores `--window-size` for `--app=` windows on first launch (defaulting to
/// half-screen width x full work-area height) and persists that oversized rect in
/// `Default/Preferences` under `browser.app_window_placement.<host>_/` (split on `.`).
/// Pre-seed or clamp that placement before spawning so the window always opens compact.
#[cfg(any(windows, test))]
fn prepare_app_window_preferences(profile_dir: &std::path::Path, bind_addr: &str) {
    let default_dir = profile_dir.join("Default");
    let prefs_path = default_dir.join("Preferences");

    let mut root = match std::fs::read_to_string(&prefs_path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw)
            .ok()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| serde_json::Value::Object(serde_json::Map::new())),
        Err(_) => serde_json::Value::Object(serde_json::Map::new()),
    };

    let root_obj = root.as_object_mut().expect("root ensured to be object");
    let browser = ensure_object(root_obj, "browser");

    let mut changed = false;

    // 1. Normalize `browser.app_window_placement.<host>_/` (dotted path split into nested dicts)
    {
        let mut cursor = ensure_object(browser, "app_window_placement");
        for seg in app_placement_key_segments(bind_addr) {
            cursor = ensure_object(cursor, &seg);
        }
        if normalize_placement_dict(cursor) {
            changed = true;
        }
    }

    // 2. Also normalize fallback `browser.window_placement`
    {
        let wp = ensure_object(browser, "window_placement");
        if normalize_placement_dict(wp) {
            changed = true;
        }
    }

    if changed || !prefs_path.exists() {
        if std::fs::create_dir_all(&default_dir).is_ok() {
            if let Ok(serialized) = serde_json::to_string(&root) {
                let _ = std::fs::write(&prefs_path, serialized);
            }
        }
    }
}

fn open_app_window() {
    let url = format!("http://{}", server::BIND_ADDR);

    #[cfg(windows)]
    {
        use std::path::Path;
        let browser_candidates = [
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
            r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe",
        ];

        let profile_dir = std::env::var("LOCALAPPDATA")
            .map(|d| format!(r"{}\Monolith\ui-profile", d))
            .unwrap_or_else(|_| r"C:\ProgramData\Monolith\ui-profile".to_string());
        prepare_app_window_preferences(Path::new(&profile_dir), server::BIND_ADDR);

        let window_size_arg = format!(
            "--window-size={},{}",
            TARGET_WINDOW_WIDTH, TARGET_WINDOW_HEIGHT
        );

        for browser in browser_candidates {
            if Path::new(browser).exists() {
                let mut cmd = Command::new(browser);
                cmd.args([
                    &format!("--app={}", url),
                    &format!("--user-data-dir={}", profile_dir),
                    &window_size_arg,
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--disable-features=Translate,msEdgeTranslate",
                    "--class=Monolith",
                ]);
                if cmd.spawn().is_ok() {
                    return;
                }
            }
        }
        let _ = Command::new("cmd").args(["/C", "start", "", &url]).spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg(&url).spawn();
    }

    #[cfg(target_os = "linux")]
    {
        let _ = Command::new("xdg-open").arg(&url).spawn();
    }
}

fn run_puzzle_selftest() {
    println!("=== MONOLITH PUZZLE ENGINE SELF-TEST ===\n");

    let t0 = Instant::now();
    let classic = sudoku::generate_diabolical_classic(false);
    println!(
        "[Classic Diabolical] generated in {:?} | clues: {} | score: {} | label: {} | valid: {}",
        t0.elapsed(),
        classic.clue_count,
        classic.difficulty_score,
        classic.difficulty_label,
        classic.verify_solution(&classic.solution)
    );

    let t1 = Instant::now();
    let killer = sudoku::generate_killer_sudoku();
    println!(
        "[Killer Sudoku]      generated in {:?} | clues: {} | cages: {} | score: {} | label: {} | valid: {}",
        t1.elapsed(),
        killer.clue_count,
        killer.cages.len(),
        killer.difficulty_score,
        killer.difficulty_label,
        killer.verify_solution(&killer.solution)
    );

    let t2 = Instant::now();
    let disable = sudoku::generate_diabolical_classic(true);
    println!(
        "[Final Gate Disable] generated in {:?} | clues: {} | score: {} | label: {} | valid: {}",
        t2.elapsed(),
        disable.clue_count,
        disable.difficulty_score,
        disable.difficulty_label,
        disable.verify_solution(&disable.solution)
    );

    let mut wrong = classic.solution.clone();
    wrong.swap(0, 1);
    assert!(
        !classic.verify_solution(&wrong),
        "Wrong solution must be rejected!"
    );
    println!("\nAll puzzle invariants verified.");
}

#[cfg(windows)]
fn is_service_installed() -> bool {
    Command::new("sc")
        .args(["query", service::SERVICE_NAME])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
fn ensure_installed_then_open_ui() {
    if !is_service_installed() {
        if let Ok(exe) = std::env::current_exe() {
            let ps = format!(
                "Start-Process -FilePath '{}' -ArgumentList 'install' -Verb RunAs -Wait",
                exe.to_string_lossy().replace('\'', "''")
            );
            let _ = Command::new("powershell")
                .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
                .status();
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
    }
    open_app_window();
}

#[cfg(not(windows))]
fn ensure_installed_then_open_ui() {
    open_app_window();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("launch");

    match cmd {
        "launch" => ensure_installed_then_open_ui(),
        "service" => {
            if let Err(e) = service::run_windows_service() {
                eprintln!("Service error: {}", e);
                std::process::exit(1);
            }
        }
        "install" => {
            let no_ca = args.iter().any(|a| a == "--no-ca");
            match service::install_service(no_ca) {
                Ok(()) => {
                    println!("Monolith installed and kernel focus guard started.");
                    if no_ca {
                        println!("Mode: --no-ca (block-only, no local Root CA installed).");
                    }
                    println!("UI available at http://{}", server::BIND_ADDR);
                }
                Err(e) => {
                    eprintln!("Install failed: {}", e);
                    std::process::exit(1);
                }
            }
        }
        "shortcut" => {
            if let Err(e) = service::install_start_menu_shortcut() {
                eprintln!("Shortcut failed: {}", e);
                std::process::exit(1);
            }
            println!("Shortcut installed.");
        }
        "dev" => {
            println!(
                "Running Monolith in foreground dev mode at http://{}",
                server::BIND_ADDR
            );
            let stop = Arc::new(AtomicBool::new(false));
            service::run_daemon_loop(false, stop);
        }
        "ui" => open_app_window(),
        "test-puzzles" => run_puzzle_selftest(),
        _ => {
            println!("Monolith — Cross-Platform Kernel Sudoku Focus Gate");
            println!("Usage:");
            println!("  monolith install       Install & start hardened root/SYSTEM guard daemon");
            println!("  monolith ui            Open the Monolith window");
            println!("  monolith dev           Run foreground daemon for testing");
            println!("  monolith test-puzzles  Benchmark and verify Diabolical & Killer Sudoku engine");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_profile_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "monolith-window-test-{}-{}",
            name,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn seeds_compact_placement_on_fresh_profile() {
        let dir = temp_profile_dir("fresh");
        prepare_app_window_preferences(&dir, "127.0.0.1:47391");

        let raw = std::fs::read_to_string(dir.join("Default").join("Preferences"))
            .expect("Preferences should be created");
        let v: serde_json::Value = serde_json::from_str(&raw).expect("valid JSON");
        let p = &v["browser"]["app_window_placement"]["127"]["0"]["0"]["1_/"];
        assert_eq!(p["right"].as_i64().unwrap() - p["left"].as_i64().unwrap(), TARGET_WINDOW_WIDTH);
        assert_eq!(p["bottom"].as_i64().unwrap() - p["top"].as_i64().unwrap(), TARGET_WINDOW_HEIGHT);
        assert_eq!(p["maximized"].as_bool(), Some(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamps_oversized_edge_placement_and_centers_in_work_area() {
        let dir = temp_profile_dir("oversized");
        let default_dir = dir.join("Default");
        std::fs::create_dir_all(&default_dir).unwrap();
        let initial = serde_json::json!({
            "browser": {
                "has_used_default_theme": true,
                "app_window_placement": {
                    "127": { "0": { "0": { "1_/": {
                        "left": 10,
                        "top": 10,
                        "right": 1275,
                        "bottom": 1382,
                        "maximized": false,
                        "work_area_left": 0,
                        "work_area_top": 0,
                        "work_area_right": 2560,
                        "work_area_bottom": 1392
                    }}}}
                }
            }
        });
        std::fs::write(default_dir.join("Preferences"), initial.to_string()).unwrap();

        prepare_app_window_preferences(&dir, "127.0.0.1:47391");

        let raw = std::fs::read_to_string(default_dir.join("Preferences")).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["browser"]["has_used_default_theme"].as_bool(), Some(true));
        let p = &v["browser"]["app_window_placement"]["127"]["0"]["0"]["1_/"];
        assert_eq!(p["left"].as_i64(), Some(1000));
        assert_eq!(p["top"].as_i64(), Some(396));
        assert_eq!(p["right"].as_i64(), Some(1560));
        assert_eq!(p["bottom"].as_i64(), Some(996));
        assert_eq!(p["maximized"].as_bool(), Some(false));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resets_maximized_window_and_preserves_compact_user_resize() {
        let dir = temp_profile_dir("max-and-compact");
        let default_dir = dir.join("Default");
        std::fs::create_dir_all(&default_dir).unwrap();

        // 1. Maximized compact rect must still be un-maximized and reset
        let maximized_pref = serde_json::json!({
            "browser": {
                "app_window_placement": {
                    "127": { "0": { "0": { "1_/": {
                        "left": 200, "top": 150, "right": 760, "bottom": 750,
                        "maximized": true
                    }}}}
                }
            }
        });
        std::fs::write(default_dir.join("Preferences"), maximized_pref.to_string()).unwrap();
        prepare_app_window_preferences(&dir, "127.0.0.1:47391");
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(default_dir.join("Preferences")).unwrap())
                .unwrap();
        assert_eq!(
            v["browser"]["app_window_placement"]["127"]["0"]["0"]["1_/"]["maximized"].as_bool(),
            Some(false)
        );

        // 2. Compact non-maximized user resize (600x640) must be preserved
        let compact_pref = serde_json::json!({
            "browser": {
                "app_window_placement": {
                    "127": { "0": { "0": { "1_/": {
                        "left": 300, "top": 200, "right": 900, "bottom": 840,
                        "maximized": false
                    }}}}
                }
            }
        });
        std::fs::write(default_dir.join("Preferences"), compact_pref.to_string()).unwrap();
        prepare_app_window_preferences(&dir, "127.0.0.1:47391");
        let v2: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(default_dir.join("Preferences")).unwrap())
                .unwrap();
        let p = &v2["browser"]["app_window_placement"]["127"]["0"]["0"]["1_/"];
        assert_eq!(p["left"].as_i64(), Some(300));
        assert_eq!(p["right"].as_i64(), Some(900));
        assert_eq!(p["top"].as_i64(), Some(200));
        assert_eq!(p["bottom"].as_i64(), Some(840));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
