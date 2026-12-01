//! Monitor information (rectangles, work area, DPI).

use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, MonitorFromRect, MonitorFromWindow,
    HDC, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
};

use super::geometry::Rect;
use crate::win::{dpi, to_rect, to_win_rect};

const MONITORINFOF_PRIMARY: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub handle: HMONITOR,
    pub rect: Rect,
    pub work: Rect,
    pub dpi: u32,
    pub primary: bool,
}

fn info(handle: HMONITOR) -> Option<MonitorInfo> {
    if handle.is_null() {
        return None;
    }
    // SAFETY: zeroed POD with cbSize set.
    unsafe {
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(handle, &mut mi) == 0 {
            return None;
        }
        Some(MonitorInfo {
            handle,
            rect: to_rect(&mi.rcMonitor),
            work: to_rect(&mi.rcWork),
            dpi: dpi::monitor_dpi(handle),
            primary: mi.dwFlags & MONITORINFOF_PRIMARY != 0,
        })
    }
}

pub fn for_window(hwnd: HWND) -> Option<MonitorInfo> {
    // SAFETY: plain call.
    info(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })
}

pub fn for_rect(r: &Rect) -> Option<MonitorInfo> {
    let wr = to_win_rect(r);
    // SAFETY: valid RECT pointer.
    info(unsafe { MonitorFromRect(&wr, MONITOR_DEFAULTTONEAREST) })
}

pub fn for_point(x: i32, y: i32) -> Option<MonitorInfo> {
    // SAFETY: plain call.
    info(unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST) })
}

pub fn primary() -> Option<MonitorInfo> {
    // SAFETY: plain call.
    info(unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) })
}

unsafe extern "system" fn enum_proc(handle: HMONITOR, _hdc: HDC, _rect: *mut RECT, data: LPARAM) -> BOOL {
    let list = &mut *(data as *mut Vec<MonitorInfo>);
    if let Some(i) = info(handle) {
        list.push(i);
    }
    1
}

/// All monitors (for diagnostics / future per-monitor widgets).
pub fn enumerate() -> Vec<MonitorInfo> {
    let mut list: Vec<MonitorInfo> = Vec::new();
    // SAFETY: the callback only runs during this call and receives a pointer
    // to `list`, which outlives it.
    unsafe {
        EnumDisplayMonitors(
            std::ptr::null_mut(),
            std::ptr::null(),
            Some(enum_proc),
            &mut list as *mut Vec<MonitorInfo> as LPARAM,
        );
    }
    list
}
