//! Finding the taskbar and its notification area with public Win32 calls.
//!
//! Only window-manager state is read (`FindWindowExW`, `GetWindowRect`,
//! `GetWindowLongW`, …). None of these send messages to Explorer, so a hung
//! Explorer cannot hang this app. `SHAppBarMessage` (which does send a
//! message) is only used once per taskbar instance as a cross-check.

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::Shell::{SHAppBarMessage, ABM_GETTASKBARPOS, APPBARDATA};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible,
    GWL_EXSTYLE, WS_EX_TOPMOST,
};

use super::geometry::{self, detect_edge, sanitize_notify_rect, Edge, Rect};
use super::monitor::{self, MonitorInfo};
use crate::win::{to_rect, wide, window_rect};

pub const PRIMARY_TASKBAR_CLASS: &str = "Shell_TrayWnd";
pub const SECONDARY_TASKBAR_CLASS: &str = "Shell_SecondaryTrayWnd";
pub const NOTIFY_AREA_CLASS: &str = "TrayNotifyWnd";

#[derive(Debug, Clone, PartialEq)]
pub struct TaskbarInfo {
    pub hwnd: HWND,
    /// `TrayNotifyWnd` (null on secondary taskbars or if not found).
    pub notify_hwnd: HWND,
    pub primary: bool,
    pub rect: Rect,
    /// Validated notification-area rectangle.
    pub notify_rect: Option<Rect>,
    /// Raw rectangle of `TrayNotifyWnd` before validation (diagnostics).
    pub raw_notify_rect: Option<Rect>,
    pub monitor: MonitorInfo,
    pub edge: Edge,
    pub topmost: bool,
    pub visible: bool,
    pub explorer_pid: u32,
}

impl TaskbarInfo {
    /// Visible part of the taskbar.
    pub fn band(&self) -> Rect {
        geometry::visible_band(self.rect, self.monitor.rect)
    }

    /// Auto-hide taskbar currently slid off-screen.
    pub fn slid_out(&self) -> bool {
        geometry::is_slid_out(self.rect, self.monitor.rect, self.edge)
    }

    /// Compact description for change logging.
    pub fn describe(&self) -> String {
        format!(
            "hwnd={:?} rect={:?} edge={} notify={:?} (raw {:?}) monitor={:?} work={:?} dpi={} primary_monitor={}",
            self.hwnd,
            (self.rect.left, self.rect.top, self.rect.right, self.rect.bottom),
            self.edge.name(),
            self.notify_rect.map(|r| (r.left, r.top, r.right, r.bottom)),
            self.raw_notify_rect.map(|r| (r.left, r.top, r.right, r.bottom)),
            (self.monitor.rect.left, self.monitor.rect.top, self.monitor.rect.right, self.monitor.rect.bottom),
            (self.monitor.work.left, self.monitor.work.top, self.monitor.work.right, self.monitor.work.bottom),
            self.monitor.dpi,
            self.monitor.primary,
        )
    }
}

fn describe(hwnd: HWND, primary: bool) -> Option<TaskbarInfo> {
    let rect = window_rect(hwnd)?;
    if rect.is_empty() {
        return None;
    }
    let monitor = monitor::for_window(hwnd)?;
    let edge = detect_edge(rect, monitor.rect);

    let class = wide(NOTIFY_AREA_CLASS);
    // SAFETY: valid parent HWND and class string.
    let notify_hwnd = if primary {
        unsafe { FindWindowExW(hwnd, std::ptr::null_mut(), class.as_ptr(), std::ptr::null()) }
    } else {
        std::ptr::null_mut()
    };
    // SAFETY: IsWindowVisible accepts any HWND.
    let notify_visible = !notify_hwnd.is_null() && unsafe { IsWindowVisible(notify_hwnd) } != 0;
    let raw_notify_rect = if notify_visible { window_rect(notify_hwnd) } else { None };
    let notify_rect = raw_notify_rect.and_then(|r| sanitize_notify_rect(r, rect, edge));

    // SAFETY: plain reads of window state.
    let (topmost, visible, pid) = unsafe {
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (ex & WS_EX_TOPMOST != 0, IsWindowVisible(hwnd) != 0, pid)
    };

    Some(TaskbarInfo {
        hwnd,
        notify_hwnd,
        primary,
        rect,
        notify_rect,
        raw_notify_rect,
        monitor,
        edge,
        topmost,
        visible,
        explorer_pid: pid,
    })
}

/// The primary taskbar (the one hosting the notification area).
pub fn find_primary() -> Option<TaskbarInfo> {
    let class = wide(PRIMARY_TASKBAR_CLASS);
    // SAFETY: valid class string.
    let hwnd = unsafe { FindWindowW(class.as_ptr(), std::ptr::null()) };
    if hwnd.is_null() {
        return None;
    }
    describe(hwnd, true)
}

/// Taskbars on the other monitors ("show taskbar on all displays").
pub fn find_secondary() -> Vec<TaskbarInfo> {
    let class = wide(SECONDARY_TASKBAR_CLASS);
    let mut out = Vec::new();
    let mut after: HWND = std::ptr::null_mut();
    for _ in 0..16 {
        // SAFETY: valid class string; NULL parent = top-level windows.
        let h = unsafe { FindWindowExW(std::ptr::null_mut(), after, class.as_ptr(), std::ptr::null()) };
        if h.is_null() {
            break;
        }
        if let Some(info) = describe(h, false) {
            out.push(info);
        }
        after = h;
    }
    out
}

/// `SHAppBarMessage(ABM_GETTASKBARPOS)`: edge and rectangle of the primary
/// taskbar as reported by the shell.
pub fn appbar_position() -> Option<(Edge, Rect)> {
    // SAFETY: zeroed POD with cbSize set.
    unsafe {
        let mut abd: APPBARDATA = std::mem::zeroed();
        abd.cbSize = std::mem::size_of::<APPBARDATA>() as u32;
        if SHAppBarMessage(ABM_GETTASKBARPOS, &mut abd) == 0 {
            return None;
        }
        let rc: RECT = abd.rc;
        Some((Edge::from_abe(abd.uEdge)?, to_rect(&rc)))
    }
}
