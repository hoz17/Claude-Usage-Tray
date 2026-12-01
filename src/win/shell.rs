//! Shell actions: open folders, open Claude Code in a terminal, message boxes.

use std::path::Path;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, SW_SHOWNORMAL};

use crate::win::wide;

fn shell_execute(file: &str, params: Option<&str>, dir: Option<&Path>) -> bool {
    let op = wide("open");
    let f = wide(file);
    let p = params.map(wide);
    let d = dir.map(|d| wide(&d.display().to_string()));
    // SAFETY: all strings are NUL-terminated and outlive the call.
    let r = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            op.as_ptr(),
            f.as_ptr(),
            p.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            d.as_ref().map_or(std::ptr::null(), |v| v.as_ptr()),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecute returns a value > 32 on success.
    (r as isize) > 32
}

/// Opens a folder in Explorer (creating it first if needed).
pub fn open_folder(path: &Path) -> bool {
    let _ = std::fs::create_dir_all(path);
    shell_execute(&path.display().to_string(), None, None)
}

/// Opens a new terminal running Claude Code: Windows Terminal if available,
/// otherwise a classic console.
pub fn open_claude_terminal(claude: &Path, workdir: &Path) -> Result<(), String> {
    let exe = claude.display().to_string();
    let wt_params = format!("-d \"{}\" \"{}\"", workdir.display(), exe);
    if shell_execute("wt.exe", Some(&wt_params), Some(workdir)) {
        return Ok(());
    }
    let cmd_params = format!("/K \"{exe}\"");
    if shell_execute("cmd.exe", Some(&cmd_params), Some(workdir)) {
        return Ok(());
    }
    Err("could not start a terminal (wt.exe / cmd.exe)".into())
}

pub fn info_box(owner: HWND, title: &str, text: &str) {
    let t = wide(title);
    let m = wide(text);
    // SAFETY: NUL-terminated strings.
    unsafe {
        MessageBoxW(owner, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND);
    }
}

pub fn error_box(owner: HWND, title: &str, text: &str) {
    let t = wide(title);
    let m = wide(text);
    // SAFETY: NUL-terminated strings.
    unsafe {
        MessageBoxW(owner, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR | MB_SETFOREGROUND);
    }
}
