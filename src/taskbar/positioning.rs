//! Where the widget and the detail popup go. Pure functions, unit tested.

use super::geometry::{visible_band, Edge, Rect, Size};
use crate::config::WidgetLayout;

/// What the widget is anchored to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Anchor {
    /// The detected notification area: the widget ends right before it.
    NotifyArea(Rect),
    /// Fallback: the widget ends this many pixels before the trailing end of
    /// the taskbar (right end of a horizontal taskbar, bottom of a vertical).
    TrailingOffset(i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementInput {
    pub taskbar: Rect,
    pub monitor: Rect,
    pub edge: Edge,
    pub anchor: Anchor,
    /// Size of the content including padding.
    pub content: Size,
    /// Space between the widget and the notification area.
    pub gap: i32,
}

/// Computes the widget rectangle in screen pixels.
///
/// * Horizontal taskbar: full visible taskbar height, `content.width` wide,
///   ending `gap` pixels left of the anchor.
/// * Vertical taskbar: full visible taskbar width, `content.height` tall,
///   ending `gap` pixels above the anchor.
///
/// Returns `None` if there is no room (the widget would cross the start of
/// the taskbar) or the input is degenerate.
pub fn widget_rect(input: &PlacementInput) -> Option<Rect> {
    let band = visible_band(input.taskbar, input.monitor);
    if band.is_empty() || input.content.width <= 0 || input.content.height <= 0 {
        return None;
    }
    if input.edge.is_horizontal() {
        let anchor_left = match input.anchor {
            Anchor::NotifyArea(r) => r.left,
            Anchor::TrailingOffset(px) => band.right - px.max(0),
        };
        let right = anchor_left - input.gap;
        let left = right - input.content.width;
        if left < band.left || right > band.right {
            return None;
        }
        Some(Rect::new(left, band.top, right, band.bottom))
    } else {
        let anchor_top = match input.anchor {
            Anchor::NotifyArea(r) => r.top,
            Anchor::TrailingOffset(px) => band.bottom - px.max(0),
        };
        let bottom = anchor_top - input.gap;
        let top = bottom - input.content.height;
        if top < band.top || bottom > band.bottom {
            return None;
        }
        Some(Rect::new(band.left, top, band.right, bottom))
    }
}

/// Decides between one and two text lines.
///
/// * `Auto`: one line on horizontal taskbars, two lines on vertical ones.
/// * `TwoLines` is only honoured if two lines fit into the taskbar height.
pub fn use_two_lines(layout: WidgetLayout, edge: Edge, band_thickness: i32, two_line_height: i32) -> bool {
    match layout {
        WidgetLayout::SingleLine => false,
        WidgetLayout::Auto => !edge.is_horizontal(),
        WidgetLayout::TwoLines => !edge.is_horizontal() || two_line_height <= band_thickness,
    }
}

/// Places the popup next to `anchor` (the widget or the cursor), on the
/// screen side of the taskbar, clamped into the monitor work area.
pub fn popup_rect(anchor: Rect, size: Size, edge: Edge, work: Rect, gap: i32) -> Rect {
    let (acx, acy) = anchor.center();
    let r = match edge {
        Edge::Bottom => Rect::from_xywh(acx - size.width / 2, anchor.top - gap - size.height, size.width, size.height),
        Edge::Top => Rect::from_xywh(acx - size.width / 2, anchor.bottom + gap, size.width, size.height),
        Edge::Left => Rect::from_xywh(anchor.right + gap, acy - size.height / 2, size.width, size.height),
        Edge::Right => Rect::from_xywh(anchor.left - gap - size.width, acy - size.height / 2, size.width, size.height),
    };
    if work.is_empty() {
        r
    } else {
        r.clamped_into(&work)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect::new(0, 0, 1920, 1080);

    fn input(taskbar: Rect, edge: Edge, anchor: Anchor, content: Size) -> PlacementInput {
        PlacementInput {
            taskbar,
            monitor: MON,
            edge,
            anchor,
            content,
            gap: 2,
        }
    }

    #[test]
    fn bottom_taskbar_left_of_tray() {
        // Geometry measured on the development machine.
        let tb = Rect::new(0, 1040, 1920, 1080);
        let notify = Rect::new(1617, 1040, 1920, 1080);
        let r = widget_rect(&input(tb, Edge::Bottom, Anchor::NotifyArea(notify), Size::new(120, 18))).unwrap();
        assert_eq!(r, Rect::new(1495, 1040, 1615, 1080));
        // Never overlaps the notification area.
        assert!(r.right <= notify.left);
        // Full taskbar height -> vertically centred with the tray icons.
        assert_eq!(r.height(), tb.height());
    }

    #[test]
    fn top_taskbar() {
        let tb = Rect::new(0, 0, 1920, 40);
        let notify = Rect::new(1600, 0, 1920, 40);
        let r = widget_rect(&input(tb, Edge::Top, Anchor::NotifyArea(notify), Size::new(100, 18))).unwrap();
        assert_eq!(r, Rect::new(1498, 0, 1598, 40));
    }

    #[test]
    fn vertical_taskbars_stack_above_tray() {
        let tb = Rect::new(0, 0, 62, 1080);
        let notify = Rect::new(0, 700, 62, 1080);
        let r = widget_rect(&input(tb, Edge::Left, Anchor::NotifyArea(notify), Size::new(50, 40))).unwrap();
        assert_eq!(r, Rect::new(0, 658, 62, 698));
        let tb = Rect::new(1858, 0, 1920, 1080);
        let notify = Rect::new(1858, 700, 1920, 1080);
        let r = widget_rect(&input(tb, Edge::Right, Anchor::NotifyArea(notify), Size::new(50, 40))).unwrap();
        assert_eq!(r, Rect::new(1858, 658, 1920, 698));
    }

    #[test]
    fn high_dpi_and_negative_coordinates() {
        // 150 % on a secondary monitor left of the primary.
        let mon = Rect::new(-2880, 0, 0, 1620);
        let tb = Rect::new(-2880, 1560, 0, 1620);
        let notify = Rect::new(-450, 1560, 0, 1620);
        let r = widget_rect(&PlacementInput {
            taskbar: tb,
            monitor: mon,
            edge: Edge::Bottom,
            anchor: Anchor::NotifyArea(notify),
            content: Size::new(180, 27),
            gap: 3,
        })
        .unwrap();
        assert_eq!(r, Rect::new(-633, 1560, -453, 1620));
    }

    #[test]
    fn no_room_returns_none() {
        let tb = Rect::new(0, 1040, 300, 1080);
        let notify = Rect::new(100, 1040, 300, 1080);
        assert!(widget_rect(&input(tb, Edge::Bottom, Anchor::NotifyArea(notify), Size::new(200, 18))).is_none());
        assert!(widget_rect(&input(tb, Edge::Bottom, Anchor::NotifyArea(notify), Size::new(0, 18))).is_none());
    }

    #[test]
    fn slid_out_taskbar_uses_visible_band() {
        // Only 2 px visible: the band is tiny but valid; caller hides the
        // widget via `is_slid_out` before getting here.
        let tb = Rect::new(0, 1078, 1920, 1118);
        let notify = Rect::new(1617, 1078, 1920, 1118);
        let r = widget_rect(&input(tb, Edge::Bottom, Anchor::NotifyArea(notify), Size::new(100, 18))).unwrap();
        assert_eq!(r.height(), 2);
    }

    #[test]
    fn trailing_offset_fallback() {
        let tb = Rect::new(0, 1040, 1920, 1080);
        let r = widget_rect(&input(tb, Edge::Bottom, Anchor::TrailingOffset(300), Size::new(100, 18))).unwrap();
        assert_eq!(r, Rect::new(1518, 1040, 1618, 1080));
        let vtb = Rect::new(0, 0, 62, 1080);
        let r = widget_rect(&input(vtb, Edge::Left, Anchor::TrailingOffset(400), Size::new(50, 40))).unwrap();
        assert_eq!(r, Rect::new(0, 638, 62, 678));
    }

    #[test]
    fn two_line_choice() {
        assert!(!use_two_lines(WidgetLayout::Auto, Edge::Bottom, 40, 34));
        assert!(use_two_lines(WidgetLayout::Auto, Edge::Left, 62, 34));
        assert!(use_two_lines(WidgetLayout::TwoLines, Edge::Bottom, 40, 34));
        assert!(!use_two_lines(WidgetLayout::TwoLines, Edge::Bottom, 30, 34));
        assert!(!use_two_lines(WidgetLayout::SingleLine, Edge::Left, 62, 34));
    }

    #[test]
    fn popup_placement() {
        let work = Rect::new(0, 0, 1920, 1040);
        let widget = Rect::new(1495, 1040, 1615, 1080);
        let p = popup_rect(widget, Size::new(260, 200), Edge::Bottom, work, 8);
        assert_eq!(p, Rect::new(1425, 832, 1685, 1032));
        // Clamped at the right screen edge.
        let near_edge = Rect::new(1880, 1040, 1915, 1080);
        let p = popup_rect(near_edge, Size::new(260, 200), Edge::Bottom, work, 8);
        assert_eq!(p.right, 1920);
        // Top taskbar: below it.
        let p = popup_rect(Rect::new(1495, 0, 1615, 40), Size::new(260, 200), Edge::Top, Rect::new(0, 40, 1920, 1080), 8);
        assert_eq!(p.top, 48);
        // Left taskbar: to the right of it.
        let p = popup_rect(Rect::new(0, 658, 62, 698), Size::new(260, 200), Edge::Left, Rect::new(62, 0, 1920, 1080), 8);
        assert_eq!(p.left, 70);
        // Right taskbar: to the left of it.
        let p = popup_rect(Rect::new(1858, 658, 1920, 698), Size::new(260, 200), Edge::Right, Rect::new(0, 0, 1858, 1080), 8);
        assert_eq!(p.right, 1850);
    }
}
