//! Widget placement matrix: DPI × taskbar edge × monitor layout.

use claude_usage_tray::taskbar::geometry::{detect_edge, is_slid_out, sanitize_notify_rect, scale, Edge, Rect, Size};
use claude_usage_tray::taskbar::positioning::{popup_rect, widget_rect, Anchor, PlacementInput};

const DPIS: [u32; 5] = [96, 120, 144, 168, 192];

/// Builds a taskbar + notification area for a monitor, edge and DPI using
/// DIP sizes similar to Windows 10 (40 DIP thick horizontal, 62 DIP vertical,
/// tray 300 DIP long).
fn layout(monitor: Rect, edge: Edge, dpi: u32) -> (Rect, Rect) {
    let h = scale(40, dpi);
    let v = scale(62, dpi);
    let tray = scale(300, dpi);
    match edge {
        Edge::Bottom => {
            let tb = Rect::new(monitor.left, monitor.bottom - h, monitor.right, monitor.bottom);
            (tb, Rect::new(tb.right - tray, tb.top, tb.right, tb.bottom))
        }
        Edge::Top => {
            let tb = Rect::new(monitor.left, monitor.top, monitor.right, monitor.top + h);
            (tb, Rect::new(tb.right - tray, tb.top, tb.right, tb.bottom))
        }
        Edge::Left => {
            let tb = Rect::new(monitor.left, monitor.top, monitor.left + v, monitor.bottom);
            (tb, Rect::new(tb.left, tb.bottom - tray, tb.right, tb.bottom))
        }
        Edge::Right => {
            let tb = Rect::new(monitor.right - v, monitor.top, monitor.right, monitor.bottom);
            (tb, Rect::new(tb.left, tb.bottom - tray, tb.right, tb.bottom))
        }
    }
}

fn monitors() -> Vec<Rect> {
    vec![
        // Single 1080p monitor.
        Rect::new(0, 0, 1920, 1080),
        // Secondary monitor left of the primary (negative x), portrait.
        Rect::new(-1200, -634, 0, 1286),
        // Third monitor right of the primary, 4K.
        Rect::new(1920, 0, 1920 + 3840, 2160),
    ]
}

#[test]
fn widget_hugs_the_tray_on_every_edge_dpi_and_monitor() {
    for monitor in monitors() {
        for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
            for dpi in DPIS {
                let (tb, notify) = layout(monitor, edge, dpi);
                assert_eq!(detect_edge(tb, monitor), edge, "edge detection {monitor:?} {edge:?} {dpi}");
                let notify = sanitize_notify_rect(notify, tb, edge).expect("valid notify rect");
                let content = if edge.is_horizontal() {
                    Size::new(scale(110, dpi), scale(24, dpi))
                } else {
                    Size::new(scale(50, dpi), scale(40, dpi))
                };
                let gap = scale(2, dpi);
                let r = widget_rect(&PlacementInput {
                    taskbar: tb,
                    monitor,
                    edge,
                    anchor: Anchor::NotifyArea(notify),
                    content,
                    gap,
                })
                .unwrap_or_else(|| panic!("placement failed {monitor:?} {edge:?} {dpi}"));

                // Inside the taskbar and on the monitor.
                assert!(tb.contains_rect(&r), "{r:?} not inside {tb:?}");
                assert!(monitor.contains_rect(&r));
                // Never overlaps the notification area.
                assert!(r.intersect(&notify).is_empty(), "{r:?} overlaps {notify:?}");
                if edge.is_horizontal() {
                    // Immediately left of the tray, full taskbar height.
                    assert_eq!(r.right, notify.left - gap);
                    assert_eq!(r.width(), content.width);
                    assert_eq!((r.top, r.bottom), (tb.top, tb.bottom));
                } else {
                    // Immediately above the tray, full taskbar width.
                    assert_eq!(r.bottom, notify.top - gap);
                    assert_eq!(r.height(), content.height);
                    assert_eq!((r.left, r.right), (tb.left, tb.right));
                }
            }
        }
    }
}

#[test]
fn popup_stays_in_the_work_area() {
    for monitor in monitors() {
        for edge in [Edge::Bottom, Edge::Top, Edge::Left, Edge::Right] {
            let dpi = 144;
            let (tb, notify) = layout(monitor, edge, dpi);
            let work = match edge {
                Edge::Bottom => Rect::new(monitor.left, monitor.top, monitor.right, tb.top),
                Edge::Top => Rect::new(monitor.left, tb.bottom, monitor.right, monitor.bottom),
                Edge::Left => Rect::new(tb.right, monitor.top, monitor.right, monitor.bottom),
                Edge::Right => Rect::new(monitor.left, monitor.top, tb.left, monitor.bottom),
            };
            let widget = widget_rect(&PlacementInput {
                taskbar: tb,
                monitor,
                edge,
                anchor: Anchor::NotifyArea(notify),
                content: Size::new(scale(60, dpi), scale(40, dpi)),
                gap: 3,
            })
            .unwrap();
            let p = popup_rect(widget, Size::new(scale(280, dpi), scale(220, dpi)), edge, work, scale(8, dpi));
            assert!(work.contains_rect(&p), "{p:?} outside work area {work:?} ({edge:?})");
            assert!(p.intersect(&tb).is_empty(), "popup covers the taskbar");
        }
    }
}

#[test]
fn auto_hidden_taskbar_detected_on_every_edge() {
    let m = Rect::new(0, 0, 1920, 1080);
    assert!(is_slid_out(Rect::new(0, 1078, 1920, 1118), m, Edge::Bottom));
    assert!(is_slid_out(Rect::new(0, -38, 1920, 2), m, Edge::Top));
    assert!(is_slid_out(Rect::new(-60, 0, 2, 1080), m, Edge::Left));
    assert!(is_slid_out(Rect::new(1918, 0, 1980, 1080), m, Edge::Right));
    assert!(!is_slid_out(Rect::new(0, 1040, 1920, 1080), m, Edge::Bottom));
}

#[test]
fn crowded_taskbar_hides_instead_of_overlapping_start() {
    let m = Rect::new(0, 0, 800, 600);
    let tb = Rect::new(0, 560, 800, 600);
    let notify = Rect::new(150, 560, 800, 600);
    let r = widget_rect(&PlacementInput {
        taskbar: tb,
        monitor: m,
        edge: Edge::Bottom,
        anchor: Anchor::NotifyArea(notify),
        content: Size::new(200, 20),
        gap: 2,
    });
    assert!(r.is_none());
}
