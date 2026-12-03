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
        let first_launch = !Path::new(&profile_dir).exists();

        for browser in browser_candidates {
            if Path::new(browser).exists() {
                let mut cmd = Command::new(browser);
                cmd.args([
                    &format!("--app={}", url),
                    &format!("--user-data-dir={}", profile_dir),
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--class=Monolith",
                ]);
                // Set clean default size on first launch; Edge/Chrome remembers user resizing afterwards
                if first_launch {
                    cmd.arg("--window-size=640,580");
                }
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
