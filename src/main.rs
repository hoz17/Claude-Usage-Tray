//! Claude Usage Tray – entry point.
//!
//! GUI subsystem: no console window is ever created.
//!
//! Command line:
//! * (none)              run; outside the install folder, offer to install/update
//! * `--install`         install for the current user (`--quiet`, `--no-start`)
//! * `--uninstall`       same as ClaudeUsageTray-Uninstall.exe (`--quiet`, `--remove-data`)
//! * `--portable`        run this copy without the install offer
//! * `--exit`            ask a running instance to quit
//! * `--autostart`       used by the Run key (delayed first refresh, no install offer)

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() {
    std::process::exit(real_main());
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Claude Usage Tray only runs on Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn real_main() -> i32 {
    use claude_usage_tray::app::{self, LaunchOptions, MAIN_CLASS};
    use claude_usage_tray::installer::{self, Startup};
    use claude_usage_tray::paths::AppPaths;
    use claude_usage_tray::startup::AUTOSTART_ARG;
    use claude_usage_tray::{log_error, log_info, logging, single_instance, win, APP_DISPLAY_NAME, APP_VERSION};

    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|a| a.eq_ignore_ascii_case(flag));

    // Before the log file is opened: the uninstaller may delete the data folder.
    if has("--uninstall") {
        return installer::run_uninstaller(&args);
    }

    let autostart = has(AUTOSTART_ARG);
    let paths = AppPaths::resolve();
    let _ = paths.ensure_dirs();
    logging::init(&paths.log_file);
    std::panic::set_hook(Box::new(|info| {
        log_error!("panic: {info}");
    }));
    // Fallback if the embedded manifest is missing (fails harmlessly otherwise).
    let _ = win::dpi::enable_per_monitor_awareness();

    // `--exit`: ask a running instance to quit cleanly (no stale tray icon).
    if has("--exit") {
        let done = single_instance::request_exit(MAIN_CLASS, std::time::Duration::from_secs(5));
        return if done { 0 } else { 1 };
    }
    if has("--install") {
        return installer::run_install_command(&args);
    }
    if let Startup::Exit(code) = installer::offer_install_if_needed(autostart, has("--portable")) {
        return code;
    }

    let Some(guard) = single_instance::acquire() else {
        log_info!("Another instance is already running; notifying it and exiting");
        single_instance::signal_existing(MAIN_CLASS);
        return 0;
    };

    log_info!(
        "==== {APP_DISPLAY_NAME} {APP_VERSION} starting (pid {}, autostart={autostart}) ====",
        std::process::id()
    );
    let code = app::run(paths, LaunchOptions { autostart });
    log_info!("==== exited with code {code} ====");
    drop(guard);
    code
}
