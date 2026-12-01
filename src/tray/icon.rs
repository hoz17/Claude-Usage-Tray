//! Pixel rendering of the tray icon (pure, unit tested).

use crate::models::{Severity, Thresholds, UsageSnapshot, UsageWindow};
use chrono::{DateTime, Utc};

/// Everything that determines the icon's pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct IconKey {
    /// Percent (0-100, clamped) and severity of the 5-hour window.
    pub five_hour: Option<(u8, Severity)>,
    pub weekly: Option<(u8, Severity)>,
    pub light_taskbar: bool,
    pub dimmed: bool,
    pub size: i32,
}

fn window_part(w: Option<&UsageWindow>, th: &Thresholds, now: DateTime<Utc>) -> Option<(u8, Severity)> {
    let w = w?;
    if w.has_reset(now) {
        return None;
    }
    Some((w.used_percent.clamp(0.0, 100.0).round() as u8, th.classify(w.used_percent)))
}

impl IconKey {
    pub fn from_snapshot(
        snapshot: Option<&UsageSnapshot>,
        thresholds: &Thresholds,
        now: DateTime<Utc>,
        light_taskbar: bool,
        dimmed: bool,
        size: i32,
    ) -> IconKey {
        IconKey {
            five_hour: snapshot.and_then(|s| window_part(s.five_hour.as_ref(), thresholds, now)),
            weekly: snapshot.and_then(|s| window_part(s.weekly.as_ref(), thresholds, now)),
            light_taskbar,
            dimmed,
            size,
        }
    }
}

type Argb = (u8, u8, u8, u8);

fn colors(key: &IconKey, sev: Severity) -> (u8, u8, u8) {
    match (key.light_taskbar, sev) {
        (false, Severity::Normal) => (0x60, 0xCD, 0xFF),
        (true, Severity::Normal) => (0x00, 0x5F, 0xB8),
        (false, Severity::Warning) => (0xFF, 0xC8, 0x57),
        (true, Severity::Warning) => (0xA8, 0x5A, 0x00),
        (false, Severity::Critical) => (0xFF, 0x6B, 0x6B),
        (true, Severity::Critical) => (0xC4, 0x2B, 0x1C),
    }
}

fn pack((a, r, g, b): Argb) -> u32 {
    ((a as u32) << 24) | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
}

/// Renders a `size × size` icon as non-premultiplied ARGB (`0xAARRGGBB`),
/// row-major, top row first.
pub fn render_icon(key: &IconKey) -> Vec<u32> {
    let s = key.size.clamp(16, 64);
    let mut px = vec![0u32; (s * s) as usize];
    let fg: (u8, u8, u8) = if key.light_taskbar { (0, 0, 0) } else { (255, 255, 255) };
    let dim = |a: u8| if key.dimmed { (a as u32 * 150 / 255) as u8 } else { a };

    let margin = (s / 8).max(1);
    let gap = (s / 8).max(2);
    let border = (s / 16).max(1);
    let bar_w = (s - 2 * margin - gap) / 2;
    let top = margin;
    let bottom = s - margin; // exclusive

    let mut fill_rect = |x0: i32, y0: i32, x1: i32, y1: i32, c: Argb| {
        for y in y0.max(0)..y1.min(s) {
            for x in x0.max(0)..x1.min(s) {
                px[(y * s + x) as usize] = pack(c);
            }
        }
    };

    for (i, part) in [key.five_hour, key.weekly].iter().enumerate() {
        let x0 = margin + i as i32 * (bar_w + gap);
        let x1 = x0 + bar_w;
        let outline_alpha = if part.is_some() { 235 } else { 120 };
        let oc = (dim(outline_alpha), fg.0, fg.1, fg.2);
        // Outline.
        fill_rect(x0, top, x1, top + border, oc);
        fill_rect(x0, bottom - border, x1, bottom, oc);
        fill_rect(x0, top, x0 + border, bottom, oc);
        fill_rect(x1 - border, top, x1, bottom, oc);
        // Fill from the bottom.
        if let Some((pct, sev)) = part {
            let inner_top = top + border;
            let inner_bottom = bottom - border;
            let inner_h = (inner_bottom - inner_top).max(0);
            let mut h = (inner_h * *pct as i32 + 50) / 100;
            if *pct > 0 && h == 0 {
                h = 1;
            }
            let (r, g, b) = colors(key, *sev);
            fill_rect(x0 + border, inner_bottom - h, x1 - border, inner_bottom, (dim(255), r, g, b));
        }
    }
    px
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(five: Option<(u8, Severity)>, weekly: Option<(u8, Severity)>) -> IconKey {
        IconKey {
            five_hour: five,
            weekly,
            light_taskbar: false,
            dimmed: false,
            size: 16,
        }
    }

    fn alpha(p: u32) -> u32 {
        p >> 24
    }

    #[test]
    fn size_and_transparency() {
        let px = render_icon(&key(None, None));
        assert_eq!(px.len(), 256);
        // Corners are transparent.
        assert_eq!(alpha(px[0]), 0);
        assert_eq!(alpha(px[255]), 0);
        // Outline is present even without data, but faint.
        assert!(px.iter().any(|&p| alpha(p) == 120));
    }

    #[test]
    fn fill_proportional_to_usage() {
        let count_colored = |px: &[u32], rgb: u32| px.iter().filter(|&&p| p & 0x00FF_FFFF == rgb && alpha(p) == 255).count();
        let blue = 0x0060_CDFF;
        let empty = render_icon(&key(Some((0, Severity::Normal)), None));
        let half = render_icon(&key(Some((50, Severity::Normal)), None));
        let full = render_icon(&key(Some((100, Severity::Normal)), None));
        assert_eq!(count_colored(&empty, blue), 0);
        let (h, f) = (count_colored(&half, blue), count_colored(&full, blue));
        assert!(h > 0 && f > h, "half={h} full={f}");
        assert!((f as i32 - 2 * h as i32).abs() <= 4, "half={h} full={f}");
        // 1 % still shows a sliver.
        let one = render_icon(&key(Some((1, Severity::Normal)), None));
        assert!(count_colored(&one, blue) > 0);
    }

    #[test]
    fn severity_colours_and_dimming() {
        let red = 0x00FF_6B6B;
        let px = render_icon(&key(None, Some((95, Severity::Critical))));
        assert!(px.iter().any(|&p| p & 0x00FF_FFFF == red));
        let mut k = key(Some((50, Severity::Normal)), None);
        k.dimmed = true;
        assert!(render_icon(&k).iter().all(|&p| alpha(p) <= 150));
    }

    #[test]
    fn scales_with_dpi() {
        let mut k = key(Some((50, Severity::Warning)), Some((20, Severity::Normal)));
        k.size = 32;
        assert_eq!(render_icon(&k).len(), 32 * 32);
    }
}
