//! Context menu shared by the tray icon and the taskbar widget.

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, SetMenuDefaultItem, TrackPopupMenu, HMENU,
    MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON,
};

use crate::win::wide;

pub const ID_DETAILS: usize = 1000;
pub const ID_REFRESH: usize = 1001;
pub const ID_SETTINGS: usize = 1002;
pub const ID_STARTUP: usize = 1003;
pub const ID_SHOW_WIDGET: usize = 1004;
pub const ID_OPEN_CLAUDE: usize = 1005;
pub const ID_OPEN_CONFIG: usize = 1006;
pub const ID_OPEN_LOGS: usize = 1007;
pub const ID_ABOUT: usize = 1008;
pub const ID_EXIT: usize = 1009;

/// State needed to build the menu.
#[derive(Debug, Clone)]
pub struct MenuModel {
    /// Usage summary lines, e.g. `5-Hour: 72%`.
    pub header: Vec<String>,
    pub startup_checked: bool,
    pub widget_checked: bool,
    pub refreshing: bool,
}

fn append(menu: HMENU, flags: u32, id: usize, text: &str) {
    let t = wide(text);
    // SAFETY: valid menu handle and NUL-terminated string (copied by the menu).
    unsafe {
        AppendMenuW(menu, flags, id, t.as_ptr());
    }
}

fn separator(menu: HMENU) {
    // SAFETY: valid menu handle.
    unsafe {
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
    }
}

/// Shows the menu at screen point (x, y) and returns the chosen command.
/// The caller must have made `owner` the foreground window.
pub fn track(owner: HWND, model: &MenuModel, x: i32, y: i32) -> Option<usize> {
    // SAFETY: menu handle is created and destroyed here.
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return None;
    }
    append(menu, MF_STRING, ID_DETAILS, crate::APP_DISPLAY_NAME);
    for line in &model.header {
        append(menu, MF_STRING, ID_DETAILS, line);
    }
    separator(menu);
    append(
        menu,
        MF_STRING | if model.refreshing { MF_GRAYED } else { 0 },
        ID_REFRESH,
        if model.refreshing { "Refreshing…" } else { "Refresh" },
    );
    append(menu, MF_STRING, ID_SETTINGS, "Settings…");
    append(
        menu,
        MF_STRING | if model.startup_checked { MF_CHECKED } else { 0 },
        ID_STARTUP,
        "Run at Windows startup",
    );
    append(
        menu,
        MF_STRING | if model.widget_checked { MF_CHECKED } else { 0 },
        ID_SHOW_WIDGET,
        "Show Taskbar Widget",
    );
    separator(menu);
    append(menu, MF_STRING, ID_OPEN_CLAUDE, "Open Claude Code");
    append(menu, MF_STRING, ID_OPEN_CONFIG, "Open Config Folder");
    append(menu, MF_STRING, ID_OPEN_LOGS, "Open Logs Folder");
    append(menu, MF_STRING, ID_ABOUT, "About");
    separator(menu);
    append(menu, MF_STRING, ID_EXIT, "Exit");

    // SAFETY: valid menu and owner window.
    let cmd = unsafe {
        SetMenuDefaultItem(menu, ID_DETAILS as u32, 0);
        let r = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            x,
            y,
            0,
            owner,
            std::ptr::null(),
        );
        if r == 0 {
            let err = windows_sys::Win32::Foundation::GetLastError();
            if err != 0 {
                crate::log_warn!("TrackPopupMenu failed: error {err}");
            }
        }
        DestroyMenu(menu);
        r
    };
    (cmd > 0).then_some(cmd as usize)
}
