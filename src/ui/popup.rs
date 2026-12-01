//! Small detail card shown on hover / click. Non-activating, topmost,
//! painted with GDI (opaque background, so ClearType text is fine here).

use std::ffi::c_void;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND};
use windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute;
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateSolidBrush, DeleteObject, EndPaint,
    FillRect, InvalidateRect, SetBkMode, SetTextColor, TextOutW, HDC, PAINTSTRUCT, SRCCOPY,
    TRANSPARENT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, LoadCursorW, RegisterClassExW, SetWindowPos, ShowWindow,
    CS_DROPSHADOW, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE, SW_HIDE, SW_SHOWNOACTIVATE,
    WNDCLASSEXW, WNDPROC, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::models::Severity;
use crate::taskbar::geometry::{scale, Edge, Rect, Size};
use crate::taskbar::positioning::popup_rect;
use crate::ui::format::DetailRow;
use crate::win::dpi::{Font, CLEARTYPE_QUALITY};
use crate::win::gdi::MemDc;
use crate::win::theme::{PopupPalette, Rgb};
use crate::win::{rgb, utf16, wide};

pub const POPUP_CLASS: &str = "ClaudeUsageTray.Popup";

const MIN_WIDTH_DIP: i32 = 280;
const PAD_DIP: i32 = 14;
const BAR_H_DIP: i32 = 6;
const SPACER_DIP: i32 = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PopupMode {
    /// Opened by hovering the widget; closes when the mouse leaves.
    Hover,
    /// Opened by a click; stays until clicked again / focus moves / timeout.
    Pinned,
}

struct Fonts {
    dpi: u32,
    title: Font,
    normal: Font,
    value: Font,
    small: Font,
}

pub struct DetailPopup {
    hwnd: HWND,
    visible: bool,
    mode: PopupMode,
    rows: Vec<DetailRow>,
    palette: Option<PopupPalette>,
    dpi: u32,
    fonts: Option<Fonts>,
    anchor: Rect,
    edge: Edge,
    work: Rect,
    rect: Rect,
    pub hovered: bool,
    pub tracking: bool,
}

pub fn register_class(hinst: HINSTANCE, wndproc: WNDPROC) -> bool {
    let class = wide(POPUP_CLASS);
    // SAFETY: zeroed POD with required fields set.
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.style = CS_DROPSHADOW;
        wc.lpfnWndProc = wndproc;
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc) != 0
    }
}

fn fill(hdc: HDC, r: Rect, c: Rgb) {
    let wr = crate::win::to_win_rect(&r);
    // SAFETY: brush created and deleted here.
    unsafe {
        let brush = CreateSolidBrush(rgb(c.0, c.1, c.2));
        FillRect(hdc, &wr, brush);
        DeleteObject(brush);
    }
}

fn text(hdc: HDC, x: i32, y: i32, s: &str, c: Rgb) {
    let u = utf16(s);
    // SAFETY: valid DC and buffer.
    unsafe {
        SetTextColor(hdc, rgb(c.0, c.1, c.2));
        TextOutW(hdc, x, y, u.as_ptr(), u.len() as i32);
    }
}

impl DetailPopup {
    pub fn create(hinst: HINSTANCE) -> Option<DetailPopup> {
        let class = wide(POPUP_CLASS);
        let title = wide("Claude Usage");
        // SAFETY: registered class, no parent.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                10,
                10,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        // Rounded corners on Windows 11 (DWMWA_WINDOW_CORNER_PREFERENCE =
        // 33, DWMWCP_ROUND = 2). Fails harmlessly on Windows 10.
        let pref: u32 = 2;
        // SAFETY: pointer to a local u32 with the correct size.
        unsafe {
            DwmSetWindowAttribute(hwnd, 33, &pref as *const u32 as *const c_void, 4);
        }
        Some(DetailPopup {
            hwnd,
            visible: false,
            mode: PopupMode::Hover,
            rows: Vec::new(),
            palette: None,
            dpi: 96,
            fonts: None,
            anchor: Rect::default(),
            edge: Edge::Bottom,
            work: Rect::default(),
            rect: Rect::default(),
            hovered: false,
            tracking: false,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn mode(&self) -> PopupMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: PopupMode) {
        self.mode = mode;
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    fn ensure_fonts(&mut self) {
        if self.fonts.as_ref().map(|f| f.dpi) == Some(self.dpi) {
            return;
        }
        let dpi = self.dpi;
        let mk = |w: i32, pct: i32| Font::from_message_font(dpi, w, CLEARTYPE_QUALITY, pct);
        if let (Some(title), Some(normal), Some(value), Some(small)) =
            (mk(600, 115), mk(400, 100), mk(600, 100), mk(400, 92))
        {
            self.fonts = Some(Fonts {
                dpi,
                title,
                normal,
                value,
                small,
            });
        }
    }

    /// Heights: (title, normal, small).
    fn line_heights(dc: &mut MemDc, f: &Fonts) -> (i32, i32, i32) {
        dc.select_font(f.title.0);
        let t = dc.font_metrics().0;
        dc.select_font(f.normal.0);
        let n = dc.font_metrics().0;
        dc.select_font(f.small.0);
        let s = dc.font_metrics().0;
        (t, n, s)
    }

    fn measure(&mut self) -> Size {
        self.ensure_fonts();
        let dpi = self.dpi;
        let Some(f) = self.fonts.as_ref() else {
            return Size::new(scale(MIN_WIDTH_DIP, dpi), scale(120, dpi));
        };
        let Some(mut dc) = MemDc::new() else {
            return Size::new(scale(MIN_WIDTH_DIP, dpi), scale(120, dpi));
        };
        let (th, nh, sh) = Self::line_heights(&mut dc, f);
        let mut width = 0;
        let mut height = 0;
        for row in &self.rows {
            match row {
                DetailRow::Title(t) => {
                    dc.select_font(f.title.0);
                    width = width.max(dc.text_size(t).width);
                    height += th + scale(6, dpi);
                }
                DetailRow::Metric { label, value, bar, .. } => {
                    dc.select_font(f.normal.0);
                    let lw = dc.text_size(label).width;
                    dc.select_font(f.value.0);
                    let vw = dc.text_size(value).width;
                    width = width.max(lw + scale(24, dpi) + vw);
                    height += nh;
                    if bar.is_some() {
                        height += scale(4, dpi) + scale(BAR_H_DIP, dpi) + scale(2, dpi);
                    }
                }
                DetailRow::Note(t) | DetailRow::Alert(t) => {
                    dc.select_font(f.small.0);
                    width = width.max(dc.text_size(t).width);
                    height += sh + scale(1, dpi);
                }
                DetailRow::Spacer => height += scale(SPACER_DIP, dpi),
            }
        }
        let pad = scale(PAD_DIP, dpi);
        Size::new((width + 2 * pad).max(scale(MIN_WIDTH_DIP, dpi)), height + 2 * pad)
    }

    fn apply_geometry(&mut self) {
        let size = self.measure();
        self.rect = popup_rect(self.anchor, size, self.edge, self.work, scale(8, self.dpi));
        // SAFETY: our window; no activation.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                self.rect.left,
                self.rect.top,
                self.rect.width(),
                self.rect.height(),
                SWP_NOACTIVATE,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn show(
        &mut self,
        anchor: Rect,
        edge: Edge,
        work: Rect,
        rows: Vec<DetailRow>,
        palette: PopupPalette,
        dpi: u32,
        mode: PopupMode,
    ) {
        self.anchor = anchor;
        self.edge = edge;
        self.work = work;
        self.rows = rows;
        self.palette = Some(palette);
        self.dpi = dpi;
        self.mode = mode;
        self.apply_geometry();
        if !self.visible {
            // SAFETY: our window.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.visible = true;
        }
        self.invalidate();
    }

    /// Updates the content of a visible popup (no-op if unchanged).
    pub fn update(&mut self, rows: Vec<DetailRow>, palette: PopupPalette) {
        if !self.visible || (rows == self.rows && Some(palette) == self.palette) {
            return;
        }
        self.rows = rows;
        self.palette = Some(palette);
        self.apply_geometry();
        self.invalidate();
    }

    fn invalidate(&self) {
        // SAFETY: our window; asynchronous repaint.
        unsafe {
            InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            // SAFETY: our window.
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
            self.visible = false;
        }
        self.hovered = false;
        self.tracking = false;
    }

    pub fn destroy(&mut self) {
        if !self.hwnd.is_null() {
            // SAFETY: our window.
            unsafe {
                DestroyWindow(self.hwnd);
            }
            self.hwnd = std::ptr::null_mut();
            self.visible = false;
        }
    }

    /// Handles WM_PAINT (double-buffered).
    pub fn paint(&mut self) {
        // SAFETY: BeginPaint/EndPaint pair on our window.
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(self.hwnd, &mut ps);
            if !hdc.is_null() {
                self.paint_into(hdc);
            }
            EndPaint(self.hwnd, &ps);
        }
    }

    fn paint_into(&mut self, target: HDC) {
        self.ensure_fonts();
        let (Some(p), Some(f)) = (self.palette, self.fonts.as_ref()) else { return };
        let (w, h) = (self.rect.width(), self.rect.height());
        if w <= 0 || h <= 0 {
            return;
        }
        let dpi = self.dpi;
        let Some(mut dc) = MemDc::new() else { return };
        // SAFETY: bitmap compatible with the window DC; deleted below after
        // the MemDc released it.
        let bmp = unsafe { CreateCompatibleBitmap(target, w, h) };
        if bmp.is_null() {
            return;
        }
        dc.select_bitmap(bmp);
        let hdc = dc.hdc;
        // SAFETY: valid DC.
        unsafe {
            SetBkMode(hdc, TRANSPARENT as i32);
        }

        let full = Rect::new(0, 0, w, h);
        fill(hdc, full, p.border);
        fill(hdc, Rect::new(1, 1, w - 1, h - 1), p.background);

        let (th, nh, sh) = Self::line_heights(&mut dc, f);
        let pad = scale(PAD_DIP, dpi);
        let inner_w = w - 2 * pad;
        let mut y = pad;
        let sev_color = |s: Severity| match s {
            Severity::Normal => p.text,
            Severity::Warning => p.warning,
            Severity::Critical => p.critical,
        };
        let bar_color = |s: Severity| match s {
            Severity::Normal => p.bar,
            Severity::Warning => p.warning,
            Severity::Critical => p.critical,
        };
        for row in &self.rows {
            match row {
                DetailRow::Title(t) => {
                    dc.select_font(f.title.0);
                    text(hdc, pad, y, t, p.text);
                    y += th + scale(6, dpi);
                }
                DetailRow::Metric { label, value, severity, bar } => {
                    dc.select_font(f.normal.0);
                    text(hdc, pad, y, label, p.text);
                    dc.select_font(f.value.0);
                    let vw = dc.text_size(value).width;
                    text(hdc, w - pad - vw, y, value, sev_color(*severity));
                    y += nh;
                    if let Some(pct) = bar {
                        y += scale(4, dpi);
                        let bh = scale(BAR_H_DIP, dpi);
                        fill(hdc, Rect::from_xywh(pad, y, inner_w, bh), p.track);
                        let filled = ((inner_w as f32) * pct.clamp(0.0, 100.0) / 100.0).round() as i32;
                        if filled > 0 {
                            fill(hdc, Rect::from_xywh(pad, y, filled, bh), bar_color(*severity));
                        }
                        y += bh + scale(2, dpi);
                    }
                }
                DetailRow::Note(t) => {
                    dc.select_font(f.small.0);
                    text(hdc, pad, y, t, p.muted);
                    y += sh + scale(1, dpi);
                }
                DetailRow::Alert(t) => {
                    dc.select_font(f.small.0);
                    text(hdc, pad, y, t, p.warning);
                    y += sh + scale(1, dpi);
                }
                DetailRow::Spacer => y += scale(SPACER_DIP, dpi),
            }
        }

        // SAFETY: copy the finished frame to the window.
        unsafe {
            BitBlt(target, 0, 0, w, h, hdc, 0, 0, SRCCOPY);
        }
        drop(dc);
        // SAFETY: no longer selected into any DC.
        unsafe {
            DeleteObject(bmp);
        }
    }
}
