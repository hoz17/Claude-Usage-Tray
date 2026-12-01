//! Small Win32 helpers shared by the UI modules.

pub mod dpi;
pub mod gdi;
pub mod registry;
pub mod shell;
pub mod shortcut;
pub mod theme;

use crate::taskbar::geometry::Rect;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, RECT};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClassNameW, GetWindowRect, IsWindow};

/// NUL-terminated UTF-16.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 without terminator (for APIs taking a length).
pub fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

/// Reads a NUL-terminated UTF-16 string from a raw pointer (bounded).
///
/// # Safety
/// `p` must be null or point to readable UTF-16 data terminated by NUL
/// within `max` units.
pub unsafe fn from_wide_ptr(p: *const u16, max: usize) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while len < max && *p.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
}

pub fn hinstance() -> HINSTANCE {
    // SAFETY: NULL asks for the module handle of the executable.
    unsafe { GetModuleHandleW(std::ptr::null()) as HINSTANCE }
}

pub fn to_rect(r: &RECT) -> Rect {
    Rect::new(r.left, r.top, r.right, r.bottom)
}

pub fn to_win_rect(r: &Rect) -> RECT {
    RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    }
}

pub fn window_rect(hwnd: HWND) -> Option<Rect> {
    if hwnd.is_null() {
        return None;
    }
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: valid out-pointer.
    if unsafe { GetWindowRect(hwnd, &mut r) } == 0 {
        None
    } else {
        Some(to_rect(&r))
    }
}

pub fn is_window(hwnd: HWND) -> bool {
    // SAFETY: IsWindow accepts any value.
    !hwnd.is_null() && unsafe { IsWindow(hwnd) } != 0
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: buffer length passed correctly.
    let n = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

pub fn loword(v: usize) -> u16 {
    (v & 0xFFFF) as u16
}

pub fn hiword(v: usize) -> u16 {
    ((v >> 16) & 0xFFFF) as u16
}

/// Signed x coordinate from an LPARAM (GET_X_LPARAM).
pub fn x_lparam(lp: LPARAM) -> i32 {
    (lp & 0xFFFF) as u16 as i16 as i32
}

/// Signed y coordinate from an LPARAM (GET_Y_LPARAM).
pub fn y_lparam(lp: LPARAM) -> i32 {
    ((lp >> 16) & 0xFFFF) as u16 as i16 as i32
}

/// RGB → COLORREF (0x00BBGGRR).
pub const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) | ((g as u32) << 8) | ((b as u32) << 16)
}

/// Window messages and constants used across modules (defined here so the
/// code does not depend on where windows-sys files each one).
pub mod msg {
    pub const WM_APP: u32 = 0x8000;
    /// Tray icon callback.
    pub const WM_APP_TRAY: u32 = WM_APP + 1;
    /// Worker result; LPARAM = `Box<WorkerEvent>` raw pointer.
    pub const WM_APP_USAGE: u32 = WM_APP + 2;
    /// WinEvent hook notification; WPARAM = event id, LPARAM = hwnd.
    pub const WM_APP_TASKBAR_EVENT: u32 = WM_APP + 3;
    /// Another instance was started.
    pub const WM_APP_SECOND_INSTANCE: u32 = WM_APP + 4;
    /// Reposition the widget now.
    pub const WM_APP_REPOSITION: u32 = WM_APP + 5;
    /// Re-read theme / geometry (posted when a broadcast arrived while busy).
    pub const WM_APP_REFRESH_ENV: u32 = WM_APP + 6;
    /// First message after the loop starts.
    pub const WM_APP_START: u32 = WM_APP + 7;
    /// Mouse button pressed somewhere while the popup is pinned;
    /// WPARAM = x, LPARAM = y (screen coordinates, sign-extended).
    pub const WM_APP_OUTSIDE_CLICK: u32 = WM_APP + 8;
    /// Sent by `ClaudeUsageTray.exe --exit`: quit cleanly (removes the tray icon).
    pub const WM_APP_EXIT: u32 = WM_APP + 9;

    pub const WM_NULL: u32 = 0x0000;
    pub const WM_CREATE: u32 = 0x0001;
    pub const WM_DESTROY: u32 = 0x0002;
    pub const WM_PAINT: u32 = 0x000F;
    pub const WM_CLOSE: u32 = 0x0010;
    pub const WM_QUERYENDSESSION: u32 = 0x0011;
    pub const WM_ERASEBKGND: u32 = 0x0014;
    pub const WM_ENDSESSION: u32 = 0x0016;
    pub const WM_SETTINGCHANGE: u32 = 0x001A;
    pub const WM_MOUSEACTIVATE: u32 = 0x0021;
    pub const WM_SETFONT: u32 = 0x0030;
    pub const WM_CONTEXTMENU: u32 = 0x007B;
    pub const WM_DISPLAYCHANGE: u32 = 0x007E;
    pub const WM_NCHITTEST: u32 = 0x0084;
    pub const WM_COMMAND: u32 = 0x0111;
    pub const WM_TIMER: u32 = 0x0113;
    pub const WM_MOUSEMOVE: u32 = 0x0200;
    pub const WM_LBUTTONDOWN: u32 = 0x0201;
    pub const WM_LBUTTONUP: u32 = 0x0202;
    pub const WM_LBUTTONDBLCLK: u32 = 0x0203;
    pub const WM_RBUTTONDOWN: u32 = 0x0204;
    pub const WM_RBUTTONUP: u32 = 0x0205;
    pub const WM_MOUSEHOVER: u32 = 0x02A1;
    pub const WM_MOUSELEAVE: u32 = 0x02A3;
    pub const WM_DPICHANGED: u32 = 0x02E0;

    pub const MA_NOACTIVATE: isize = 3;
    pub const IDOK: u16 = 1;
    pub const IDCANCEL: u16 = 2;

    pub const EVENT_SYSTEM_FOREGROUND: u32 = 0x0003;
    pub const EVENT_OBJECT_LOCATIONCHANGE: u32 = 0x800B;
    pub const WINEVENT_OUTOFCONTEXT: u32 = 0x0000;
    pub const WINEVENT_SKIPOWNPROCESS: u32 = 0x0002;
    pub const OBJID_WINDOW: i32 = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lparam_coordinates() {
        let lp: LPARAM = ((-5i16 as u16 as isize) << 16) | (1234u16 as isize);
        assert_eq!(x_lparam(lp), 1234);
        assert_eq!(y_lparam(lp), -5);
        assert_eq!(loword(0x0012_0034), 0x34);
        assert_eq!(hiword(0x0012_0034), 0x12);
        assert_eq!(rgb(0x11, 0x22, 0x33), 0x0033_2211);
        assert_eq!(wide("ab"), vec![97, 98, 0]);
    }
}
