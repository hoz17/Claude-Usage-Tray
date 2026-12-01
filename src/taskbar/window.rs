//! The taskbar widget: a borderless, layered, non-activating, topmost tool
//! window rendered with per-pixel alpha.
//!
//! * `WS_EX_TOOLWINDOW` – no taskbar button, not in Alt+Tab.
//! * `WS_EX_NOACTIVATE` (+ `MA_NOACTIVATE` in the window procedure) – never
//!   takes focus, also not when clicked.
//! * `WS_EX_LAYERED` + `UpdateLayeredWindow(ULW_ALPHA)` – transparent
//!   background (alpha 1, so it stays hit-testable), anti-aliased text.
//! * `WS_EX_TOPMOST` – same z-band as the taskbar.

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, POINT, SIZE};
use windows_sys::Win32::Graphics::Gdi::{AC_SRC_ALPHA, AC_SRC_OVER, BLENDFUNCTION};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindow, LoadCursorW, RegisterClassExW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, GW_HWNDPREV, HWND_TOPMOST, IDC_ARROW, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WNDCLASSEXW,
    WNDPROC, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use super::geometry::{scale, Rect, Size};
use crate::ui::format::{RunRole, WidgetModel};
use crate::win::dpi::{Font, ANTIALIASED_QUALITY};
use crate::win::gdi::{composite, coverage, premultiplied, Dib, MemDc, ScreenDc};
use crate::win::theme::{Rgb, WidgetPalette};
use crate::win::wide;
use crate::models::Severity;

pub const WIDGET_CLASS: &str = "ClaudeUsageTray.Widget";

/// Horizontal padding inside the widget (DIP).
const PAD_X_DIP: i32 = 8;
/// Vertical padding (DIP) – only matters for vertical taskbars.
const PAD_Y_DIP: i32 = 4;

struct Fonts {
    dpi: u32,
    label: Font,
    value: Font,
    line_height: i32,
}

#[derive(Clone, PartialEq)]
struct RenderKey {
    rect: Rect,
    model: WidgetModel,
    palette: WidgetPalette,
    hovered: bool,
    dpi: u32,
}

pub struct WidgetWindow {
    hwnd: HWND,
    visible: bool,
    rect: Rect,
    dpi: u32,
    pub hovered: bool,
    pub tracking: bool,
    fonts: Option<Fonts>,
    model: WidgetModel,
    palette: Option<WidgetPalette>,
    last_render: Option<RenderKey>,
    measure_cache: Option<(WidgetModel, u32, Size)>,
}

pub fn register_class(hinst: HINSTANCE, wndproc: WNDPROC) -> bool {
    let class = wide(WIDGET_CLASS);
    // SAFETY: zeroed POD with the required fields set; class name outlives the call.
    unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = wndproc;
        wc.hInstance = hinst;
        wc.hCursor = LoadCursorW(std::ptr::null_mut(), IDC_ARROW);
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc) != 0
    }
}

impl WidgetWindow {
    pub fn create(hinst: HINSTANCE) -> Option<WidgetWindow> {
        let class = wide(WIDGET_CLASS);
        let title = wide("Claude Usage");
        // SAFETY: registered class; no parent; all pointers valid for the call.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                class.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                hinst,
                std::ptr::null(),
            )
        };
        if hwnd.is_null() {
            return None;
        }
        Some(WidgetWindow {
            hwnd,
            visible: false,
            rect: Rect::default(),
            dpi: 96,
            hovered: false,
            tracking: false,
            fonts: None,
            model: WidgetModel::default(),
            palette: None,
            last_render: None,
            measure_cache: None,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.visible
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    fn ensure_fonts(&mut self, dpi: u32) -> bool {
        if self.fonts.as_ref().map(|f| f.dpi) == Some(dpi) {
            return true;
        }
        let (Some(label), Some(value)) = (
            Font::from_message_font(dpi, 400, ANTIALIASED_QUALITY, 100),
            Font::from_message_font(dpi, 600, ANTIALIASED_QUALITY, 100),
        ) else {
            return false;
        };
        let line_height = match MemDc::new() {
            Some(mut dc) => {
                dc.select_font(label.0);
                let (h1, _) = dc.font_metrics();
                dc.select_font(value.0);
                let (h2, _) = dc.font_metrics();
                h1.max(h2)
            }
            None => scale(16, dpi),
        };
        self.fonts = Some(Fonts {
            dpi,
            label,
            value,
            line_height,
        });
        self.measure_cache = None;
        true
    }

    /// Height of a two-line block including padding (to decide if two lines fit).
    pub fn two_line_height(&mut self, dpi: u32) -> i32 {
        if !self.ensure_fonts(dpi) {
            return i32::MAX;
        }
        let lh = self.fonts.as_ref().map(|f| f.line_height).unwrap_or(16);
        2 * lh + scale(PAD_Y_DIP, dpi)
    }

    fn run_widths(dc: &mut MemDc, fonts: &Fonts, line: &[crate::ui::format::TextRun]) -> Vec<i32> {
        line.iter()
            .map(|r| {
                let font = if matches!(r.role, RunRole::Value(_)) { &fonts.value } else { &fonts.label };
                dc.select_font(font.0);
                dc.text_size(&r.text).width
            })
            .collect()
    }

    /// Content size (text plus padding) of `model` at `dpi`.
    pub fn measure(&mut self, model: &WidgetModel, dpi: u32) -> Size {
        if let Some((m, d, s)) = &self.measure_cache {
            if m == model && *d == dpi {
                return *s;
            }
        }
        if !self.ensure_fonts(dpi) {
            return Size::new(0, 0);
        }
        let fonts = self.fonts.as_ref().expect("fonts ensured");
        let Some(mut dc) = MemDc::new() else {
            return Size::new(0, 0);
        };
        let mut width = 0;
        for line in &model.lines {
            let w: i32 = Self::run_widths(&mut dc, fonts, line).iter().sum();
            width = width.max(w);
        }
        let lines = model.lines.len().max(1) as i32;
        let size = Size::new(
            width + 2 * scale(PAD_X_DIP, dpi),
            lines * fonts.line_height + 2 * scale(PAD_Y_DIP, dpi),
        );
        drop(dc);
        self.measure_cache = Some((model.clone(), dpi, size));
        size
    }

    /// Shows the widget at `rect` with `model`, re-rendering only if
    /// something visible changed. Returns true if the rectangle changed.
    pub fn show(&mut self, rect: Rect, model: WidgetModel, palette: WidgetPalette, dpi: u32) -> bool {
        let moved = rect != self.rect || dpi != self.dpi;
        self.model = model;
        self.palette = Some(palette);
        self.rect = rect;
        self.dpi = dpi;
        self.render_if_needed();
        if !self.visible {
            // SAFETY: our window.
            unsafe {
                ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.visible = true;
            self.raise();
        }
        moved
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
        self.last_render = None;
    }

    pub fn set_hovered(&mut self, hovered: bool) {
        if self.hovered != hovered {
            self.hovered = hovered;
            if self.visible {
                self.render_if_needed();
            }
        }
    }

    fn raise(&self) {
        // SAFETY: our window; no activation, no move/size.
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER,
            );
        }
    }

    /// Re-raises the widget if the taskbar is above it in the z-order.
    /// Returns true if it had to be raised.
    pub fn ensure_above(&self, taskbar: HWND) -> bool {
        if !self.visible || taskbar.is_null() {
            return false;
        }
        // SAFETY: walking the z-order with GetWindow is read-only.
        let mut h = unsafe { GetWindow(self.hwnd, GW_HWNDPREV) };
        let mut steps = 0;
        while !h.is_null() && steps < 4096 {
            if h == taskbar {
                self.raise();
                return true;
            }
            // SAFETY: as above.
            h = unsafe { GetWindow(h, GW_HWNDPREV) };
            steps += 1;
        }
        false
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

    fn render_if_needed(&mut self) {
        let Some(palette) = self.palette else { return };
        let key = RenderKey {
            rect: self.rect,
            model: self.model.clone(),
            palette,
            hovered: self.hovered,
            dpi: self.dpi,
        };
        if self.last_render.as_ref() == Some(&key) {
            return;
        }
        if self.render(&palette) {
            self.last_render = Some(key);
        }
    }

    fn run_color(palette: &WidgetPalette, role: RunRole) -> (Rgb, u8) {
        match role {
            RunRole::Label => (palette.text, palette.label_alpha),
            RunRole::Separator => (palette.text, palette.separator_alpha),
            RunRole::Placeholder => (palette.text, palette.placeholder_alpha),
            RunRole::Value(Severity::Normal) => (palette.text, palette.value_alpha),
            RunRole::Value(Severity::Warning) => (palette.warning, 255),
            RunRole::Value(Severity::Critical) => (palette.critical, 255),
        }
    }

    fn render(&mut self, palette: &WidgetPalette) -> bool {
        let (w, h) = (self.rect.width(), self.rect.height());
        if w <= 0 || h <= 0 || !self.ensure_fonts(self.dpi) {
            return false;
        }
        let fonts = self.fonts.as_ref().expect("fonts ensured");
        let Some(mut dc) = MemDc::new() else { return false };
        let (Some(mut out), Some(mut mask)) = (Dib::new(dc.hdc, w, h), Dib::new(dc.hdc, w, h)) else {
            return false;
        };

        // Background: hover highlight, or alpha 1 (invisible but hit-testable).
        let bg = if self.hovered {
            premultiplied(palette.hover.0, palette.hover.1)
        } else {
            premultiplied(Rgb(0, 0, 0), 1)
        };
        out.pixels().fill(bg);

        let lines = &self.model.lines;
        let n = lines.len().max(1) as i32;
        let block_h = n * fonts.line_height;
        let mut y = (h - block_h) / 2;
        dc.select_bitmap(mask.bitmap);
        for line in lines {
            let widths = Self::run_widths(&mut dc, fonts, line);
            let line_w: i32 = widths.iter().sum();
            let mut x = ((w - line_w) / 2).max(0);
            for (run, run_w) in line.iter().zip(widths) {
                let font = if matches!(run.role, RunRole::Value(_)) { &fonts.value } else { &fonts.label };
                dc.select_font(font.0);
                let (font_h, _) = dc.font_metrics();
                // Clear the mask, draw the run white-on-black, then blend
                // its coverage into the output in the run's colour.
                dc.flush();
                mask.pixels().fill(0);
                dc.draw_mask_text(x, y + (fonts.line_height - font_h) / 2, &run.text);
                dc.flush();
                let (color, mut alpha) = Self::run_color(palette, run.role);
                if self.model.dimmed {
                    alpha = (alpha as u32 * palette.dimmed_alpha as u32 / 255) as u8;
                }
                let m = mask.pixels();
                let o = out.pixels();
                for (dst, &mp) in o.iter_mut().zip(m.iter()) {
                    let cov = coverage(mp);
                    if cov != 0 {
                        *dst = composite(*dst, cov, color, alpha);
                    }
                }
                x += run_w;
            }
            y += fonts.line_height;
        }

        dc.select_bitmap(out.bitmap);
        let screen = ScreenDc::get();
        let dst = POINT {
            x: self.rect.left,
            y: self.rect.top,
        };
        let size = SIZE { cx: w, cy: h };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // SAFETY: all pointers reference locals; `out` is selected into `dc`.
        let ok = unsafe {
            UpdateLayeredWindow(self.hwnd, screen.0, &dst, &size, dc.hdc, &src, 0, &blend, ULW_ALPHA)
        } != 0;
        // The DC must release the bitmaps before they are deleted.
        drop(dc);
        drop(out);
        drop(mask);
        ok
    }
}
