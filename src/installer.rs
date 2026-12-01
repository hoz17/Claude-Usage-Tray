//! Per-user installation, built into the executables (no PowerShell).
//!
//! * `ClaudeUsageTray.exe` started outside the install folder offers to
//!   install (or update) itself; `--install [--quiet] [--no-start]` does it
//!   without asking.
//! * `ClaudeUsageTray-Uninstall.exe [--quiet] [--remove-data]` (also
//!   `ClaudeUsageTray.exe --uninstall`) removes everything again.
//!
//! Install location: `%LOCALAPPDATA%\Programs\ClaudeUsageTray`, Start Menu
//! shortcuts, and an "Apps & features" entry under HKCU. No administrator
//! rights. "Run at Windows startup" is never switched on by the installer.

use std::path::{Path, PathBuf};

/// File name of the main executable.
pub const MAIN_EXE: &str = "ClaudeUsageTray.exe";
/// File name of the uninstaller executable.
pub const UNINSTALLER_EXE: &str = "ClaudeUsageTray-Uninstall.exe";
/// HKCU key of the "Apps & features" entry.
pub const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\ClaudeUsageTray";

/// Where everything goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    pub dir: PathBuf,
    pub exe: PathBuf,
    pub uninstaller: PathBuf,
    pub app_shortcut: PathBuf,
    pub uninstall_shortcut: PathBuf,
}

impl Layout {
    /// Layout for a given `%LOCALAPPDATA%` and Start Menu Programs folder.
    pub fn under(local_app_data: &Path, programs: &Path) -> Layout {
        let dir = local_app_data.join("Programs").join(crate::APP_NAME);
        Layout {
            exe: dir.join(MAIN_EXE),
            uninstaller: dir.join(UNINSTALLER_EXE),
            app_shortcut: programs.join("Claude Usage Tray.lnk"),
            uninstall_shortcut: programs.join("Uninstall Claude Usage Tray.lnk"),
            dir,
        }
    }
}

/// True for `...\target\debug\x.exe`, `...\target\release\x.exe` and
/// `...\target\<triple>\release\x.exe`: developer builds never offer to install.
pub fn is_cargo_build_output(exe: &Path) -> bool {
    let names: Vec<String> = exe
        .ancestors()
        .skip(1)
        .take(3)
        .map(|p| p.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default())
        .collect();
    let profile = names.first().map(String::as_str);
    if !matches!(profile, Some("debug") | Some("release")) {
        return false;
    }
    names.get(1).map(String::as_str) == Some("target") || names.get(2).map(String::as_str) == Some("target")
}

/// Case-insensitive path equality (after resolving if possible).
pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .to_ascii_lowercase()
    };
    norm(a) == norm(b)
}

/// What to do when the app is started normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LaunchDecision {
    /// Just run (installed copy, developer build, autostart, `--portable`, …).
    Run,
    /// Not installed yet: offer to install.
    OfferInstall,
    /// A different build is installed: offer to replace it.
    OfferUpdate,
}

/// Facts the launch decision depends on (gathered by `LaunchFacts::gather`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LaunchFacts {
    pub running_from_install_dir: bool,
    pub developer_build: bool,
    pub installed_exe_exists: bool,
    pub identical_to_installed: bool,
    pub autostart: bool,
    pub portable: bool,
}

pub fn decide(f: &LaunchFacts) -> LaunchDecision {
    if f.running_from_install_dir || f.developer_build || f.autostart || f.portable {
        LaunchDecision::Run
    } else if !f.installed_exe_exists {
        LaunchDecision::OfferInstall
    } else if !f.identical_to_installed {
        LaunchDecision::OfferUpdate
    } else {
        LaunchDecision::Run
    }
}

/// Values of the "Apps & features" entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValue {
    Str(String),
    Dword(u32),
}

/// Builds the uninstall-entry values (pure, unit tested).
pub fn uninstall_entry_values(layout: &Layout, uninstall_command: &str, size_kb: u32, install_date: &str) -> Vec<(&'static str, RegValue)> {
    vec![
        ("DisplayName", RegValue::Str(crate::APP_DISPLAY_NAME.into())),
        ("DisplayVersion", RegValue::Str(crate::APP_VERSION.into())),
        ("DisplayIcon", RegValue::Str(format!("{},0", layout.exe.display()))),
        ("InstallLocation", RegValue::Str(layout.dir.display().to_string())),
        ("InstallDate", RegValue::Str(install_date.into())),
        ("UninstallString", RegValue::Str(uninstall_command.into())),
        ("QuietUninstallString", RegValue::Str(format!("{uninstall_command} --quiet"))),
        ("Comments", RegValue::Str("Claude Code plan usage on the Windows taskbar".into())),
        ("EstimatedSize", RegValue::Dword(size_kb)),
        ("NoModify", RegValue::Dword(1)),
        ("NoRepair", RegValue::Dword(1)),
    ]
}

#[cfg(windows)]
pub use self::imp::*;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::app::MAIN_CLASS;
    use crate::paths::AppPaths;
    use crate::startup::StartupRegistry;
    use crate::win::{registry, shell, shortcut, wide};
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, WaitForSingleObject};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, MessageBoxW, IDCANCEL, IDYES, MB_DEFBUTTON2,
        MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MB_YESNOCANCEL,
    };

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const PROCESS_TERMINATE: u32 = 0x0001;
    const PROCESS_SYNCHRONIZE: u32 = 0x0010_0000;

    impl Layout {
        pub fn current_user() -> Result<Layout, String> {
            let local = std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .ok_or("LOCALAPPDATA is not set")?;
            let programs = shortcut::programs_dir().ok_or("Start Menu folder not found")?;
            Ok(Layout::under(&local, &programs))
        }
    }

    impl LaunchFacts {
        pub fn gather(current_exe: &Path, layout: &Layout, autostart: bool, portable: bool) -> LaunchFacts {
            let installed_exe_exists = layout.exe.is_file();
            let running_from_install_dir = current_exe.parent().map(|d| same_path(d, &layout.dir)).unwrap_or(false);
            let identical_to_installed = installed_exe_exists && files_identical(current_exe, &layout.exe);
            LaunchFacts {
                running_from_install_dir,
                developer_build: is_cargo_build_output(current_exe),
                installed_exe_exists,
                identical_to_installed,
                autostart,
                portable,
            }
        }
    }

    fn files_identical(a: &Path, b: &Path) -> bool {
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(ma), Ok(mb)) if ma.len() == mb.len() => {
                matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
            }
            _ => false,
        }
    }

    fn quote(p: &Path) -> String {
        format!("\"{}\"", p.display())
    }

    // -- dialogs ------------------------------------------------------------

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Answer {
        Yes,
        No,
        Cancel,
    }

    fn ask(text: &str, style: u32) -> Answer {
        let t = wide(crate::APP_DISPLAY_NAME);
        let m = wide(text);
        // SAFETY: NUL-terminated strings, no owner window.
        // MB_TOPMOST: the user just started us; the question must not end up
        // hidden behind other windows if Windows refuses us the foreground.
        let r = unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                m.as_ptr(),
                t.as_ptr(),
                style | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
            )
        };
        match r {
            IDYES => Answer::Yes,
            IDCANCEL => Answer::Cancel,
            _ => Answer::No,
        }
    }

    // -- running instance ---------------------------------------------------

    /// Asks a running instance to exit, terminating it if it does not.
    pub fn stop_running_instance() -> bool {
        if crate::single_instance::request_exit(MAIN_CLASS, Duration::from_secs(5)) {
            return true;
        }
        let class = wide(MAIN_CLASS);
        // SAFETY: plain Win32 calls; the process handle is closed below.
        unsafe {
            let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
            if hwnd.is_null() {
                return true;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            let h = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, 0, pid);
            if h.is_null() {
                return false;
            }
            TerminateProcess(h, 1);
            WaitForSingleObject(h, 5000);
            CloseHandle(h);
        }
        true
    }

    /// Copies, retrying while the destination is still locked by an exiting process.
    fn copy_with_retry(from: &Path, to: &Path) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..40 {
            match std::fs::copy(from, to) {
                Ok(_) => return Ok(()),
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(format!("copy {} → {}: {last}", from.display(), to.display()))
    }

    fn remove_file_with_retry(p: &Path) -> Result<(), String> {
        let mut last = String::new();
        for _ in 0..40 {
            match std::fs::remove_file(p) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Err(e) => last = e.to_string(),
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(format!("delete {}: {last}", p.display()))
    }

    fn dir_size_kb(dir: &Path) -> u32 {
        let bytes: u64 = std::fs::read_dir(dir)
            .map(|it| it.flatten().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum())
            .unwrap_or(0);
        (bytes / 1024).min(u64::from(u32::MAX)) as u32
    }

    fn today_yyyymmdd() -> String {
        crate::localtime::now_local().format("%Y%m%d").to_string()
    }

    // -- install ------------------------------------------------------------

    /// Installs (or updates) from `source_exe`. The uninstaller is taken from
    /// the same folder if present; otherwise the main exe's `--uninstall` is
    /// registered instead.
    pub fn install(source_exe: &Path, layout: &Layout) -> Result<Vec<String>, String> {
        let mut steps = Vec::new();
        if !stop_running_instance() {
            return Err("a running Claude Usage Tray could not be stopped".into());
        }
        std::fs::create_dir_all(&layout.dir).map_err(|e| format!("create {}: {e}", layout.dir.display()))?;

        if !same_path(source_exe, &layout.exe) {
            copy_with_retry(source_exe, &layout.exe)?;
            steps.push(format!("Copied {}", layout.exe.display()));
        }
        let sibling = source_exe.with_file_name(UNINSTALLER_EXE);
        let uninstall_command = if sibling.is_file() {
            if !same_path(&sibling, &layout.uninstaller) {
                copy_with_retry(&sibling, &layout.uninstaller)?;
                steps.push(format!("Copied {}", layout.uninstaller.display()));
            }
            quote(&layout.uninstaller)
        } else if layout.uninstaller.is_file() && !same_path(source_exe, &layout.exe) {
            // An older uninstaller would not match this build; use the main exe.
            let _ = remove_file_with_retry(&layout.uninstaller);
            format!("{} --uninstall", quote(&layout.exe))
        } else if layout.uninstaller.is_file() {
            quote(&layout.uninstaller)
        } else {
            format!("{} --uninstall", quote(&layout.exe))
        };

        let paths = AppPaths::resolve();
        paths
            .ensure_dirs()
            .map_err(|e| format!("create {}: {e}", paths.root.display()))?;

        shortcut::create(
            &layout.app_shortcut,
            &shortcut::Shortcut {
                target: &layout.exe,
                arguments: "",
                working_dir: &layout.dir,
                description: "Claude Code usage on the Windows taskbar",
                icon: Some((&layout.exe, 0)),
            },
        )?;
        steps.push(format!("Start Menu shortcut {}", layout.app_shortcut.display()));
        let (un_target, un_args) = if uninstall_command.ends_with("--uninstall") {
            (layout.exe.clone(), "--uninstall")
        } else {
            (layout.uninstaller.clone(), "")
        };
        shortcut::create(
            &layout.uninstall_shortcut,
            &shortcut::Shortcut {
                target: &un_target,
                arguments: un_args,
                working_dir: &layout.dir,
                description: "Uninstall Claude Usage Tray",
                icon: Some((&layout.exe, 0)),
            },
        )?;

        let _ = registry::delete_tree(UNINSTALL_KEY);
        for (name, value) in uninstall_entry_values(layout, &uninstall_command, dir_size_kb(&layout.dir), &today_yyyymmdd()) {
            match value {
                RegValue::Str(s) => registry::write_string(UNINSTALL_KEY, name, &s)?,
                RegValue::Dword(d) => registry::write_dword(UNINSTALL_KEY, name, d)?,
            }
        }
        steps.push("Registered in Settings → Apps".into());

        // Keep an existing startup entry pointing at the installed copy; never create one.
        if StartupRegistry::current_user().repoint_if_present(&layout.exe)? {
            steps.push("Existing startup entry now points to the installed copy".into());
        }
        Ok(steps)
    }

    fn launch(exe: &Path, dir: &Path) -> Result<(), String> {
        Command::new(exe)
            .current_dir(dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("start {}: {e}", exe.display()))
    }

    /// `ClaudeUsageTray.exe --install [--quiet] [--no-start]`.
    pub fn run_install_command(args: &[String]) -> i32 {
        let has = |f: &str| args.iter().any(|a| a.eq_ignore_ascii_case(f));
        let quiet = has("--quiet");
        let result = Layout::current_user().and_then(|layout| {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            install(&me, &layout)?;
            if !has("--no-start") {
                launch(&layout.exe, &layout.dir)?;
            }
            Ok(layout)
        });
        match result {
            Ok(layout) => {
                crate::log_info!("Installed to {}", layout.dir.display());
                if !quiet {
                    shell::info_box(
                        std::ptr::null_mut(),
                        crate::APP_DISPLAY_NAME,
                        &format!("Claude Usage Tray was installed to\n{}", layout.dir.display()),
                    );
                }
                0
            }
            Err(e) => {
                crate::log_error!("Install failed: {e}");
                if !quiet {
                    shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &format!("Installation failed:\n{e}"));
                }
                1
            }
        }
    }

    /// Outcome of the start-up check in `main`.
    pub enum Startup {
        /// Continue running this process as the app.
        Continue,
        /// Exit with this code (installed and launched, or cancelled).
        Exit(i32),
    }

    /// Offers to install / update when started outside the install folder.
    pub fn offer_install_if_needed(autostart: bool, portable: bool) -> Startup {
        let (Ok(me), Ok(layout)) = (std::env::current_exe(), Layout::current_user()) else {
            return Startup::Continue;
        };
        let facts = LaunchFacts::gather(&me, &layout, autostart, portable);
        let text = match decide(&facts) {
            LaunchDecision::Run => return Startup::Continue,
            LaunchDecision::OfferInstall => format!(
                "Install Claude Usage Tray for your Windows account?\n\n\
                 Yes — install to {}, add Start Menu shortcuts and start it\n\
                 No — just run this copy without installing\n\
                 Cancel — exit\n\n\
                 No administrator rights are needed. \"Run at Windows startup\" stays off until you turn it on.",
                layout.dir.display()
            ),
            LaunchDecision::OfferUpdate => format!(
                "A different version of Claude Usage Tray is installed in\n{}\n\n\
                 Yes — replace it with this version and start it\n\
                 No — just run this copy\n\
                 Cancel — exit",
                layout.dir.display()
            ),
        };
        match ask(&text, MB_YESNOCANCEL) {
            Answer::Cancel => Startup::Exit(0),
            Answer::No => Startup::Continue,
            Answer::Yes => match install(&me, &layout).and_then(|_| launch(&layout.exe, &layout.dir)) {
                Ok(()) => {
                    crate::log_info!("Installed to {} from {}", layout.dir.display(), me.display());
                    Startup::Exit(0)
                }
                Err(e) => {
                    crate::log_error!("Install failed: {e}");
                    shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &format!("Installation failed:\n{e}"));
                    Startup::Exit(1)
                }
            },
        }
    }

    // -- uninstall ----------------------------------------------------------

    #[derive(Debug, Default)]
    pub struct UninstallOutcome {
        /// The install folder still contains the running executable; call
        /// [`schedule_folder_removal`] right before this process exits.
        pub deferred_folder: Option<PathBuf>,
        pub data_removed: bool,
        pub warnings: Vec<String>,
    }

    /// Starts a hidden `cmd.exe` that deletes `dir` as soon as nothing in it
    /// is running any more (retries for ~30 s). Call it as the very last step.
    pub fn schedule_folder_removal(dir: &Path) -> Result<(), String> {
        let d = quote(dir);
        let script = format!(
            "for /l %i in (1,1,30) do @(rmdir /s /q {d} 2>nul & if not exist {d} exit & ping -n 2 127.0.0.1 >nul)"
        );
        let cmd = std::env::var_os("ComSpec").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("cmd.exe"));
        Command::new(cmd)
            .raw_arg(format!("/d /c \"{script}\""))
            .current_dir(std::env::temp_dir())
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("could not schedule removal of {}: {e}", dir.display()))
    }

    /// Removes the app. Never touches the data folder unless `remove_data`.
    pub fn uninstall(layout: &Layout, remove_data: bool) -> Result<UninstallOutcome, String> {
        let mut out = UninstallOutcome::default();
        if !stop_running_instance() {
            return Err("the running Claude Usage Tray could not be stopped".into());
        }
        if let Err(e) = StartupRegistry::current_user().disable() {
            out.warnings.push(e);
        }
        for lnk in [&layout.app_shortcut, &layout.uninstall_shortcut] {
            if let Err(e) = remove_file_with_retry(lnk) {
                out.warnings.push(e);
            }
        }
        if let Err(e) = registry::delete_tree(UNINSTALL_KEY) {
            out.warnings.push(e);
        }
        if remove_data {
            let paths = AppPaths::resolve();
            match std::fs::remove_dir_all(&paths.root) {
                Ok(()) => out.data_removed = true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => out.data_removed = true,
                Err(e) => out.warnings.push(format!("delete {}: {e}", paths.root.display())),
            }
        }

        let me = std::env::current_exe().unwrap_or_default();
        let running_inside = me.parent().map(|d| same_path(d, &layout.dir)).unwrap_or(false);
        if layout.dir.exists() {
            if running_inside {
                // Delete what we can now; the running executable (and then the
                // folder) goes once this process has exited.
                if let Ok(entries) = std::fs::read_dir(&layout.dir) {
                    for e in entries.flatten() {
                        let p = e.path();
                        if !same_path(&p, &me) {
                            let _ = remove_file_with_retry(&p);
                        }
                    }
                }
                out.deferred_folder = Some(layout.dir.clone());
            } else {
                let mut last = None;
                for _ in 0..20 {
                    match std::fs::remove_dir_all(&layout.dir) {
                        Ok(()) => {
                            last = None;
                            break;
                        }
                        Err(e) => last = Some(e),
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
                if let Some(e) = last {
                    return Err(format!("delete {}: {e}", layout.dir.display()));
                }
            }
        }
        Ok(out)
    }

    /// Entry point of `ClaudeUsageTray-Uninstall.exe` (and `--uninstall`).
    /// Flags: `--quiet` (no dialogs), `--remove-data` (also delete settings,
    /// cache and logs).
    pub fn run_uninstaller(args: &[String]) -> i32 {
        let has = |f: &str| args.iter().any(|a| a.eq_ignore_ascii_case(f));
        let quiet = has("--quiet");
        let mut remove_data = has("--remove-data");
        let layout = match Layout::current_user() {
            Ok(l) => l,
            Err(e) => {
                if !quiet {
                    shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &e);
                }
                return 1;
            }
        };
        let data_dir = AppPaths::resolve().root;
        if !quiet {
            let confirm = format!(
                "Uninstall Claude Usage Tray?\n\n\
                 This stops the app and removes {}, its Start Menu shortcuts, the startup entry and the Settings → Apps entry.",
                layout.dir.display()
            );
            if ask(&confirm, MB_YESNO) != Answer::Yes {
                return 1;
            }
            if !remove_data {
                remove_data = ask(
                    &format!(
                        "Also delete your settings, cached usage and logs?\n\n{}\n\nChoose No to keep them for a later reinstall.",
                        data_dir.display()
                    ),
                    MB_YESNO | MB_DEFBUTTON2,
                ) == Answer::Yes;
            }
        }
        match uninstall(&layout, remove_data) {
            Ok(mut outcome) => {
                if !quiet {
                    let mut text = String::from("Claude Usage Tray has been uninstalled.");
                    if !outcome.data_removed {
                        text.push_str(&format!("\n\nYour settings and logs were kept in\n{}", data_dir.display()));
                    }
                    if !outcome.warnings.is_empty() {
                        text.push_str("\n\nSome items could not be removed:\n");
                        text.push_str(&outcome.warnings.join("\n"));
                    }
                    shell::info_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &text);
                }
                // Last step: the folder holding this running exe is deleted
                // by a helper once we have exited (after the message above).
                if let Some(dir) = outcome.deferred_folder.take() {
                    if let Err(e) = schedule_folder_removal(&dir) {
                        if !quiet {
                            shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &e);
                        }
                        return 1;
                    }
                }
                0
            }
            Err(e) => {
                if !quiet {
                    shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &format!("Uninstall failed:\n{e}"));
                }
                1
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_paths() {
        let l = Layout::under(Path::new(r"C:\Users\u\AppData\Local"), Path::new(r"C:\SM\Programs"));
        assert_eq!(l.dir, PathBuf::from(r"C:\Users\u\AppData\Local\Programs\ClaudeUsageTray"));
        assert_eq!(l.exe, l.dir.join("ClaudeUsageTray.exe"));
        assert_eq!(l.uninstaller, l.dir.join("ClaudeUsageTray-Uninstall.exe"));
        assert_eq!(l.app_shortcut, PathBuf::from(r"C:\SM\Programs\Claude Usage Tray.lnk"));
        assert_eq!(l.uninstall_shortcut, PathBuf::from(r"C:\SM\Programs\Uninstall Claude Usage Tray.lnk"));
    }

    #[test]
    fn developer_builds_are_detected() {
        assert!(is_cargo_build_output(Path::new(r"D:\src\proj\target\release\ClaudeUsageTray.exe")));
        assert!(is_cargo_build_output(Path::new(r"D:\src\proj\target\debug\ClaudeUsageTray.exe")));
        assert!(is_cargo_build_output(Path::new(r"D:\p\target\x86_64-pc-windows-gnu\release\a.exe")));
        assert!(!is_cargo_build_output(Path::new(r"D:\src\proj\dist\ClaudeUsageTray.exe")));
        assert!(!is_cargo_build_output(Path::new(r"C:\Users\u\Downloads\release\ClaudeUsageTray.exe")));
        assert!(!is_cargo_build_output(Path::new(r"C:\ClaudeUsageTray.exe")));
    }

    #[test]
    fn launch_decisions() {
        let base = LaunchFacts::default();
        assert_eq!(decide(&base), LaunchDecision::OfferInstall);
        let installed_same = LaunchFacts { installed_exe_exists: true, identical_to_installed: true, ..base };
        assert_eq!(decide(&installed_same), LaunchDecision::Run);
        let installed_other = LaunchFacts { installed_exe_exists: true, ..base };
        assert_eq!(decide(&installed_other), LaunchDecision::OfferUpdate);
        for f in [
            LaunchFacts { running_from_install_dir: true, ..installed_other },
            LaunchFacts { developer_build: true, ..base },
            LaunchFacts { autostart: true, ..base },
            LaunchFacts { portable: true, ..installed_other },
        ] {
            assert_eq!(decide(&f), LaunchDecision::Run, "{f:?}");
        }
    }

    #[test]
    fn uninstall_entry() {
        let l = Layout::under(Path::new(r"C:\L"), Path::new(r"C:\P"));
        let cmd = r#""C:\L\Programs\ClaudeUsageTray\ClaudeUsageTray-Uninstall.exe""#;
        let v = uninstall_entry_values(&l, cmd, 1234, "20261201");
        let get = |k: &str| v.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        assert_eq!(get("DisplayName"), RegValue::Str("Claude Usage Tray".into()));
        assert_eq!(get("UninstallString"), RegValue::Str(cmd.into()));
        assert_eq!(get("QuietUninstallString"), RegValue::Str(format!("{cmd} --quiet")));
        assert_eq!(get("EstimatedSize"), RegValue::Dword(1234));
        assert_eq!(get("InstallDate"), RegValue::Str("20261201".into()));
        assert!(!v.iter().any(|(n, _)| *n == "Publisher"), "no publisher claimed");
    }
}
