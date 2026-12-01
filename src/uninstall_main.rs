//! `ClaudeUsageTray-Uninstall.exe`: removes Claude Usage Tray for the current
//! user. Flags: `--quiet` (no dialogs), `--remove-data` (also delete
//! settings, cache and logs; kept by default).

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(claude_usage_tray::installer::run_uninstaller(&args));
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Claude Usage Tray only runs on Windows.");
    std::process::exit(1);
}
