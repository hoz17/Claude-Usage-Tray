//! Pure geometry helpers (physical pixels).

/// Axis-aligned rectangle, `right`/`bottom` exclusive (Win32 convention).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub const fn new(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub const fn from_xywh(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self::new(x, y, x + w, y + h)
    }

    pub fn width(&self) -> i32 {
        self.right - self.left
    }

    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }

    pub fn is_empty(&self) -> bool {
        self.width() <= 0 || self.height() <= 0
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        let r = Rect::new(
            self.left.max(o.left),
            self.top.max(o.top),
            self.right.min(o.right),
            self.bottom.min(o.bottom),
        );
        if r.is_empty() {
            Rect::default()
        } else {
            r
        }
    }

    pub fn contains_rect(&self, o: &Rect) -> bool {
        o.left >= self.left && o.top >= self.top && o.right <= self.right && o.bottom <= self.bottom
    }

    pub fn contains_point(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }

    pub fn center(&self) -> (i32, i32) {
        (
            self.left + self.width() / 2,
            self.top + self.height() / 2,
        )
    }

    /// Moves the rect (keeping its size) so that it lies inside `bounds` as
    /// far as possible.
    pub fn clamped_into(&self, bounds: &Rect) -> Rect {
        let w = self.width().min(bounds.width());
        let h = self.height().min(bounds.height());
        let left = self.left.clamp(bounds.left, bounds.right - w);
        let top = self.top.clamp(bounds.top, bounds.bottom - h);
        Rect::from_xywh(left, top, w, h)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Size {
    pub width: i32,
    pub height: i32,
}

impl Size {
    pub const fn new(width: i32, height: i32) -> Self {
        Self { width, height }
    }
}

/// Screen edge the taskbar is docked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Edge {
    Left,
    Top,
    Right,
    Bottom,
}

impl Edge {
    /// True for top/bottom taskbars (laid out horizontally).
    pub fn is_horizontal(self) -> bool {
        matches!(self, Edge::Top | Edge::Bottom)
    }

    /// From `APPBARDATA::uEdge` (`ABE_LEFT`=0, `ABE_TOP`=1, `ABE_RIGHT`=2, `ABE_BOTTOM`=3).
    pub fn from_abe(v: u32) -> Option<Edge> {
        match v {
            0 => Some(Edge::Left),
            1 => Some(Edge::Top),
            2 => Some(Edge::Right),
            3 => Some(Edge::Bottom),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Edge::Left => "left",
            Edge::Top => "top",
            Edge::Right => "right",
            Edge::Bottom => "bottom",
        }
    }
}

/// Infers the docking edge from the taskbar and monitor rectangles. Works
/// even when the taskbar is auto-hidden (mostly off-screen): the edge is the
/// monitor side the taskbar's centre is closest to, along the taskbar's short
/// axis.
pub fn detect_edge(taskbar: Rect, monitor: Rect) -> Edge {
    let (cx, cy) = taskbar.center();
    if taskbar.width() >= taskbar.height() {
        let (_, mcy) = monitor.center();
        if cy < mcy {
            Edge::Top
        } else {
            Edge::Bottom
        }
    } else {
        let (mcx, _) = monitor.center();
        if cx < mcx {
            Edge::Left
        } else {
            Edge::Right
        }
    }
}

/// Thickness of the taskbar (height for horizontal, width for vertical).
pub fn thickness(taskbar: Rect, edge: Edge) -> i32 {
    if edge.is_horizontal() {
        taskbar.height()
    } else {
        taskbar.width()
    }
}

/// The part of the taskbar visible on its monitor.
pub fn visible_band(taskbar: Rect, monitor: Rect) -> Rect {
    taskbar.intersect(&monitor)
}

/// True when less than half of the taskbar thickness is on screen (an
/// auto-hide taskbar that slid away).
pub fn is_slid_out(taskbar: Rect, monitor: Rect, edge: Edge) -> bool {
    let band = visible_band(taskbar, monitor);
    if band.is_empty() {
        return true;
    }
    let full = thickness(taskbar, edge).max(1);
    let visible = thickness(band, edge);
    visible * 2 < full
}

/// Validates the notification-area rectangle: it must be non-empty, lie
/// inside the taskbar (1 px tolerance) and not cover (nearly) the whole
/// taskbar length. Returns the rect clipped to the taskbar.
pub fn sanitize_notify_rect(notify: Rect, taskbar: Rect, edge: Edge) -> Option<Rect> {
    if notify.is_empty() || taskbar.is_empty() {
        return None;
    }
    let tolerant = Rect::new(taskbar.left - 1, taskbar.top - 1, taskbar.right + 1, taskbar.bottom + 1);
    if !tolerant.contains_rect(&notify) {
        return None;
    }
    let clipped = notify.intersect(&taskbar);
    let (len, total) = if edge.is_horizontal() {
        (clipped.width(), taskbar.width())
    } else {
        (clipped.height(), taskbar.height())
    };
    if len <= 0 || len * 10 >= total * 9 {
        return None;
    }
    Some(clipped)
}

/// DIP → physical pixels for the given DPI (rounded).
pub fn scale(dip: i32, dpi: u32) -> i32 {
    let dpi = if dpi == 0 { 96 } else { dpi } as i64;
    ((dip as i64 * dpi + 48) / 96) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: Rect = Rect::new(0, 0, 1920, 1080);

    #[test]
    fn rect_basics() {
        let r = Rect::from_xywh(10, 20, 30, 40);
        assert_eq!((r.width(), r.height()), (30, 40));
        assert!(!r.is_empty());
        assert!(Rect::new(5, 5, 5, 10).is_empty());
        assert_eq!(r.intersect(&Rect::new(0, 0, 20, 30)), Rect::new(10, 20, 20, 30));
        assert_eq!(r.intersect(&Rect::new(100, 100, 200, 200)), Rect::default());
        assert!(r.contains_point(10, 20));
        assert!(!r.contains_point(40, 20));
        assert_eq!(Rect::new(-50, 10, 50, 30).clamped_into(&MON), Rect::new(0, 10, 100, 30));
        assert_eq!(Rect::new(1900, 1070, 2000, 1100).clamped_into(&MON), Rect::new(1820, 1050, 1920, 1080));
    }

    #[test]
    fn edges() {
        assert_eq!(detect_edge(Rect::new(0, 1040, 1920, 1080), MON), Edge::Bottom);
        assert_eq!(detect_edge(Rect::new(0, 0, 1920, 40), MON), Edge::Top);
        assert_eq!(detect_edge(Rect::new(0, 0, 62, 1080), MON), Edge::Left);
        assert_eq!(detect_edge(Rect::new(1858, 0, 1920, 1080), MON), Edge::Right);
        // Auto-hidden bottom taskbar (2 px visible).
        assert_eq!(detect_edge(Rect::new(0, 1078, 1920, 1118), MON), Edge::Bottom);
        // Secondary monitor with negative coordinates.
        let m2 = Rect::new(-1200, -634, 0, 1286);
        assert_eq!(detect_edge(Rect::new(-1200, 1246, 0, 1286), m2), Edge::Bottom);
        assert_eq!(Edge::from_abe(3), Some(Edge::Bottom));
        assert_eq!(Edge::from_abe(9), None);
    }

    #[test]
    fn slid_out_detection() {
        assert!(!is_slid_out(Rect::new(0, 1040, 1920, 1080), MON, Edge::Bottom));
        assert!(is_slid_out(Rect::new(0, 1078, 1920, 1118), MON, Edge::Bottom));
        assert!(is_slid_out(Rect::new(-60, 0, 2, 1080), MON, Edge::Left));
        assert!(is_slid_out(Rect::new(0, 2000, 1920, 2040), MON, Edge::Bottom));
    }

    #[test]
    fn notify_validation() {
        let tb = Rect::new(0, 1040, 1920, 1080);
        assert_eq!(
            sanitize_notify_rect(Rect::new(1617, 1040, 1920, 1080), tb, Edge::Bottom),
            Some(Rect::new(1617, 1040, 1920, 1080))
        );
        assert_eq!(sanitize_notify_rect(Rect::new(1617, 1040, 1617, 1080), tb, Edge::Bottom), None);
        assert_eq!(sanitize_notify_rect(Rect::new(1617, 900, 1920, 1080), tb, Edge::Bottom), None);
        assert_eq!(sanitize_notify_rect(Rect::new(10, 1040, 1920, 1080), tb, Edge::Bottom), None);
        let vtb = Rect::new(0, 0, 62, 1080);
        assert_eq!(
            sanitize_notify_rect(Rect::new(0, 760, 62, 1080), vtb, Edge::Left),
            Some(Rect::new(0, 760, 62, 1080))
        );
    }

    #[test]
    fn dpi_scaling() {
        assert_eq!(scale(10, 96), 10);
        assert_eq!(scale(10, 120), 13); // 12.5 rounds up
        assert_eq!(scale(10, 144), 15);
        assert_eq!(scale(10, 168), 18); // 17.5 rounds up
        assert_eq!(scale(10, 192), 20);
        assert_eq!(scale(10, 0), 10);
    }
}
