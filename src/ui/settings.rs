//! Compact settings dialog built from standard Win32 controls (no resource
//! script needed). Tab/Enter/Esc work through `IsDialogMessageW` in the
//! main message loop.

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, RECT};
use windows_sys::Win32::Graphics::Gdi::{GetSysColorBrush, COLOR_BTNFACE};
use windows_sys::Win32::UI::HiDpi::AdjustWindowRectExForDpi;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadCursorW, MoveWindow, RegisterClassExW, SendMessageW,
    SetForegroundWindow, SetWindowPos, ShowWindow, HMENU, IDC_ARROW, SWP_NOACTIVATE, SWP_NOZORDER,
    SW_SHOW, WNDCLASSEXW, WNDPROC,
};

use crate::config::{refresh_label, WidgetLayout, REFRESH_CHOICES};
use crate::taskbar::geometry::{scale, Rect};
use crate::taskbar::monitor;
use crate::win::dpi::Font;
use crate::win::msg::{IDCANCEL, IDOK, WM_SETFONT};
use crate::win::wide;

pub const SETTINGS_CLASS: &str = "ClaudeUsageTray.Settings";

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_TABSTOP: u32 = 0x0001_0000;
const WS_GROUP: u32 = 0x0002_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_SYSMENU: u32 = 0x0008_0000;
const WS_EX_DLGMODALFRAME: u32 = 0x0000_0001;
const WS_EX_CONTROLPARENT: u32 = 0x0001_0000;
const WS_EX_APPWINDOW: u32 = 0x0004_0000;
const BS_PUSHBUTTON: u32 = 0x0;
const BS_DEFPUSHBUTTON: u32 = 0x1;
const BS_AUTOCHECKBOX: u32 = 0x3;
const CBS_DROPDOWNLIST: u32 = 0x3;
const BM_GETCHECK: u32 = 0x00F0;
const BM_SETCHECK: u32 = 0x00F1;
const BST_CHECKED: usize = 1;
const CB_ADDSTRING: u32 = 0x0143;
const CB_GETCURSEL: u32 = 0x0147;
const CB_SETCURSEL: u32 = 0x014E;

const STYLE: u32 = WS_CAPTION | WS_SYSMENU;
const EX_STYLE: u32 = WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT | WS_EX_APPWINDOW;

/// Values edited by the dialog.
#[derive(Debug, Clone, PartialEq)]
pub struct SettingsValues {
    pub run_at_startup: bool,
    pub show_widget: bool,
    pub show_five_hour: bool,
    pub show_weekly: bool,
    pub refresh_seconds: u32,
    pub layout: WidgetLayout,
}

// Control indices.
const C_STARTUP: usize = 0;
const C_WIDGET: usize = 1;
const C_FIVE: usize = 2;
const C_WEEKLY: usize = 3;
const C_LBL_INTERVAL: usize = 4;
const C_INTERVAL: usize = 5;
const C_LBL_LAYOUT: usize = 6;
const C_LAYOUT: usize = 7;
const C_SAVE: usize = 8;
const C_CANCEL: usize = 9;
const N_CONTROLS: usize = 10;

pub struct SettingsWindow {
    hwnd: HWND,
    font: Option<Font>,
    dpi: u32,
    controls: [HWND; N_CONTROLS],
}

pub fn register_class(hinst: HINSTANCE, wndproc: WNDPROC) -> bool {
    let class = wide(SETTINGS_CLASS);
    // SAFETY: zeroed POD with required fields set.
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = wndproc;
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.hbrBackground = GetSysColorBrush(COLOR_BTNFACE);
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc) != 0
    }
}

fn child(parent: HWND, hinst: HINSTANCE, class: &str, text: &str, style: u32, id: u16) -> HWND {
    let c = wide(class);
    let t = wide(text);
    // SAFETY: valid parent; control id passed through the HMENU parameter.
    unsafe {
        CreateWindowExW(
            0,
            c.as_ptr(),
            t.as_ptr(),
            WS_CHILD | WS_VISIBLE | style,
            0,
            0,
            10,
            10,
            parent,
            id as isize as HMENU,
            hinst,
            std::ptr::null(),
        )
    }
}

fn send(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    // SAFETY: plain message to one of our controls.
    unsafe { SendMessageW(h, msg, wp, lp) }
}

impl SettingsWindow {
    /// Creates and shows the dialog centred in `work` (a monitor work area).
    pub fn open(hinst: HINSTANCE, owner: HWND, values: &SettingsValues, work: Rect) -> Option<SettingsWindow> {
        let dpi = monitor::for_rect(&work).map(|m| m.dpi).unwrap_or(96);
        let class = wide(SETTINGS_CLASS);
        let title = wide("Claude Usage Tray Settings");
        let (cx, cy) = work.center();
        // SAFETY: registered class; owner is our hidden main window.
        let hwnd = unsafe {
            CreateWindowExW(
                EX_STYLE,
                class.as_ptr(),
                title.as_ptr(),
                STYLE,
                cx - scale(170, dpi),
                cy - scale(140, dpi),
                scale(340, dpi),
                scale(280, dpi),
                owner,
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        let mut controls = [std::ptr::null_mut(); N_CONTROLS];
        controls[C_STARTUP] = child(hwnd, hinst, "BUTTON", "Run at Windows startup", BS_AUTOCHECKBOX | WS_TABSTOP | WS_GROUP, 101);
        controls[C_WIDGET] = child(hwnd, hinst, "BUTTON", "Show taskbar widget", BS_AUTOCHECKBOX | WS_TABSTOP, 102);
        controls[C_FIVE] = child(hwnd, hinst, "BUTTON", "Show 5-hour usage", BS_AUTOCHECKBOX | WS_TABSTOP, 103);
        controls[C_WEEKLY] = child(hwnd, hinst, "BUTTON", "Show weekly usage", BS_AUTOCHECKBOX | WS_TABSTOP, 104);
        controls[C_LBL_INTERVAL] = child(hwnd, hinst, "STATIC", "Refresh interval:", WS_GROUP, 105);
        controls[C_INTERVAL] = child(hwnd, hinst, "COMBOBOX", "", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 106);
        controls[C_LBL_LAYOUT] = child(hwnd, hinst, "STATIC", "Widget layout:", WS_GROUP, 107);
        controls[C_LAYOUT] = child(hwnd, hinst, "COMBOBOX", "", CBS_DROPDOWNLIST | WS_VSCROLL | WS_TABSTOP, 108);
        controls[C_SAVE] = child(hwnd, hinst, "BUTTON", "Save", BS_DEFPUSHBUTTON | WS_TABSTOP | WS_GROUP, IDOK);
        controls[C_CANCEL] = child(hwnd, hinst, "BUTTON", "Cancel", BS_PUSHBUTTON | WS_TABSTOP, IDCANCEL);

        for secs in REFRESH_CHOICES {
            let label = wide(&refresh_label(secs));
            send(controls[C_INTERVAL], CB_ADDSTRING, 0, label.as_ptr() as isize);
        }
        for layout in WidgetLayout::ALL {
            let label = wide(layout.label());
            send(controls[C_LAYOUT], CB_ADDSTRING, 0, label.as_ptr() as isize);
        }

        let mut win = SettingsWindow {
            hwnd,
            font: None,
            dpi,
            controls,
        };
        win.set_values(values);
        let (w, h) = win.layout();
        // SAFETY: our window.
        unsafe {
            SetWindowPos(hwnd, std::ptr::null_mut(), cx - w / 2, cy - h / 2, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            ShowWindow(hwnd, SW_SHOW);
            SetForegroundWindow(hwnd);
            SetFocus(win.controls[C_STARTUP]);
        }
        Some(win)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn focus(&self) {
        // SAFETY: our window.
        unsafe {
            ShowWindow(self.hwnd, SW_SHOW);
            SetForegroundWindow(self.hwnd);
        }
    }

    fn set_values(&self, v: &SettingsValues) {
        let check = |i: usize, on: bool| {
            send(self.controls[i], BM_SETCHECK, if on { BST_CHECKED } else { 0 }, 0);
        };
        check(C_STARTUP, v.run_at_startup);
        check(C_WIDGET, v.show_widget);
        check(C_FIVE, v.show_five_hour);
        check(C_WEEKLY, v.show_weekly);
        let interval_idx = REFRESH_CHOICES
            .iter()
            .enumerate()
            .min_by_key(|(_, c)| c.abs_diff(v.refresh_seconds))
            .map(|(i, _)| i)
            .unwrap_or(2);
        send(self.controls[C_INTERVAL], CB_SETCURSEL, interval_idx, 0);
        let layout_idx = WidgetLayout::ALL.iter().position(|l| *l == v.layout).unwrap_or(0);
        send(self.controls[C_LAYOUT], CB_SETCURSEL, layout_idx, 0);
    }

    /// Reads the current values from the controls.
    pub fn values(&self) -> SettingsValues {
        let checked = |i: usize| send(self.controls[i], BM_GETCHECK, 0, 0) as usize == BST_CHECKED;
        let interval = send(self.controls[C_INTERVAL], CB_GETCURSEL, 0, 0);
        let layout = send(self.controls[C_LAYOUT], CB_GETCURSEL, 0, 0);
        SettingsValues {
            run_at_startup: checked(C_STARTUP),
            show_widget: checked(C_WIDGET),
            show_five_hour: checked(C_FIVE),
            show_weekly: checked(C_WEEKLY),
            refresh_seconds: REFRESH_CHOICES
                .get(usize::try_from(interval).unwrap_or(2))
                .copied()
                .unwrap_or(60),
            layout: WidgetLayout::ALL
                .get(usize::try_from(layout).unwrap_or(0))
                .copied()
                .unwrap_or_default(),
        }
    }

    /// Positions the controls for the current DPI; returns the window size.
    fn layout(&mut self) -> (i32, i32) {
        let dpi = self.dpi;
        let s = |v: i32| scale(v, dpi);
        // Give the controls the new font before the old one is deleted.
        let new_font = Font::from_message_font(dpi, 400, 0, 100);
        if let Some(font) = &new_font {
            for &h in &self.controls {
                send(h, WM_SETFONT, font.0 as usize, 1);
            }
        }
        if new_font.is_some() {
            self.font = new_font;
        }
        let client_w = s(340);
        let margin = s(14);
        let mut y = s(14);
        let place = |h: HWND, x: i32, y: i32, w: i32, hh: i32| {
            // SAFETY: our child control.
            unsafe {
                MoveWindow(h, x, y, w, hh, 1);
            }
        };
        for i in [C_STARTUP, C_WIDGET, C_FIVE, C_WEEKLY] {
            place(self.controls[i], margin, y, client_w - 2 * margin, s(22));
            y += s(26);
        }
        y += s(10);
        let label_w = s(130);
        let combo_x = margin + label_w + s(8);
        let combo_w = client_w - combo_x - margin;
        place(self.controls[C_LBL_INTERVAL], margin, y + s(4), label_w, s(20));
        place(self.controls[C_INTERVAL], combo_x, y, combo_w, s(200));
        y += s(34);
        place(self.controls[C_LBL_LAYOUT], margin, y + s(4), label_w, s(20));
        place(self.controls[C_LAYOUT], combo_x, y, combo_w, s(200));
        y += s(34) + s(10);
        let bw = s(88);
        let bh = s(28);
        place(self.controls[C_CANCEL], client_w - margin - bw, y, bw, bh);
        place(self.controls[C_SAVE], client_w - margin - 2 * bw - s(8), y, bw, bh);
        y += bh + s(14);

        let mut r = RECT {
            left: 0,
            top: 0,
            right: client_w,
            bottom: y,
        };
        // SAFETY: valid RECT pointer.
        unsafe {
            AdjustWindowRectExForDpi(&mut r, STYLE, 0, EX_STYLE, dpi);
        }
        (r.right - r.left, r.bottom - r.top)
    }

    /// WM_DPICHANGED: re-layout for the new DPI at the suggested position.
    pub fn on_dpi_changed(&mut self, dpi: u32, suggested: Option<RECT>) {
        self.dpi = dpi.max(96);
        let (w, h) = self.layout();
        if let Some(r) = suggested {
            // SAFETY: our window.
            unsafe {
                SetWindowPos(self.hwnd, std::ptr::null_mut(), r.left, r.top, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: our window.
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        self.destroy();
    }
}
