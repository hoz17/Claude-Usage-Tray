//! All user-visible text, computed from `UsageState`. Pure and unit tested;
//! the Win32 code only paints what this module returns.

use crate::models::{Freshness, Severity, Thresholds, UsageState, UsageWindow};
use chrono::{DateTime, Datelike, TimeDelta, TimeZone, Utc};
use std::fmt::Display;
use std::time::Duration;

/// Everything the formatters need.
#[derive(Debug, Clone, Copy)]
pub struct ViewContext<'a> {
    pub state: &'a UsageState,
    pub show_five_hour: bool,
    pub show_weekly: bool,
    pub thresholds: Thresholds,
    pub refresh_interval: Duration,
    pub now: DateTime<Utc>,
}

impl ViewContext<'_> {
    pub fn freshness(&self) -> Freshness {
        self.state.freshness(self.now, self.refresh_interval)
    }
}

// ---------------------------------------------------------------------------
// Widget
// ---------------------------------------------------------------------------

/// Semantic role of a text run; the renderer maps it to a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunRole {
    Label,
    Value(Severity),
    Separator,
    Placeholder,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TextRun {
    pub text: String,
    pub role: RunRole,
}

fn run(text: impl Into<String>, role: RunRole) -> TextRun {
    TextRun {
        text: text.into(),
        role,
    }
}

/// What the taskbar widget shows: one or two lines of coloured runs.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct WidgetModel {
    pub lines: Vec<Vec<TextRun>>,
    /// Cached or stale data: rendered with reduced opacity.
    pub dimmed: bool,
}

impl WidgetModel {
    /// Plain text (for logs and tests).
    pub fn plain_text(&self) -> String {
        self.lines
            .iter()
            .map(|l| l.iter().map(|r| r.text.as_str()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub const SEPARATOR: &str = "  |  ";

/// Rounded percentage, e.g. `72%`; values above 999 are shown as `>999%`.
pub fn format_percent(v: f32) -> String {
    if !v.is_finite() {
        return "--".into();
    }
    if v >= 999.5 {
        return ">999%".into();
    }
    format!("{}%", v.max(0.0).round() as i64)
}

/// Value text and severity of a window, or `None` if it should show `--`
/// (missing, or its reset time has passed so the number is outdated).
fn window_value(w: Option<&UsageWindow>, ctx: &ViewContext<'_>) -> Option<(String, Severity)> {
    let w = w?;
    if w.has_reset(ctx.now) {
        return None;
    }
    Some((format_percent(w.used_percent), ctx.thresholds.classify(w.used_percent)))
}

fn widget_item(label: &str, w: Option<&UsageWindow>, ctx: &ViewContext<'_>) -> Vec<TextRun> {
    match window_value(w, ctx) {
        Some((text, sev)) => vec![run(format!("{label} "), RunRole::Label), run(text, RunRole::Value(sev))],
        None => vec![run(format!("{label} "), RunRole::Label), run("--", RunRole::Placeholder)],
    }
}

/// Builds the widget text.
///
/// * data: `5H 72%  |  W 58%` (or two lines `5H 72%` / `W 58%`)
/// * no data yet, fetching: `Claude …`
/// * no data, error: `Claude --`
pub fn widget_model(ctx: &ViewContext<'_>, two_lines: bool) -> WidgetModel {
    let Some(snap) = &ctx.state.snapshot else {
        let placeholder = if ctx.state.last_error.is_none() { "…" } else { "--" };
        return WidgetModel {
            lines: vec![vec![run("Claude ", RunRole::Label), run(placeholder, RunRole::Placeholder)]],
            dimmed: false,
        };
    };

    let mut items = Vec::new();
    if ctx.show_five_hour {
        items.push(widget_item("5H", snap.five_hour.as_ref(), ctx));
    }
    if ctx.show_weekly {
        items.push(widget_item("W", snap.weekly.as_ref(), ctx));
    }
    if items.is_empty() {
        items.push(widget_item("5H", snap.five_hour.as_ref(), ctx));
    }

    let lines = if two_lines {
        items
    } else {
        let mut line = Vec::new();
        for (i, item) in items.into_iter().enumerate() {
            if i > 0 {
                line.push(run(SEPARATOR, RunRole::Separator));
            }
            line.extend(item);
        }
        vec![line]
    };
    WidgetModel {
        lines,
        dimmed: matches!(ctx.freshness(), Freshness::Stale | Freshness::Cached),
    }
}

// ---------------------------------------------------------------------------
// Times
// ---------------------------------------------------------------------------

/// `<1m`, `45m`, `2h 18m`, `3d 4h`.
pub fn format_duration_short(d: TimeDelta) -> String {
    let secs = d.num_seconds().max(0);
    if secs < 60 {
        "<1m".into()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        let (h, m) = (secs / 3600, (secs % 3600) / 60);
        if m == 0 {
            format!("{h}h")
        } else {
            format!("{h}h {m}m")
        }
    } else {
        let (days, h) = (secs / 86_400, (secs % 86_400) / 3600);
        if h == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {h}h")
        }
    }
}

/// `just now`, `1 min ago`, `4 min ago`, `2 h ago`, `3 d ago`.
pub fn format_age(d: TimeDelta) -> String {
    let secs = d.num_seconds().max(0);
    if secs < 45 {
        "just now".into()
    } else if secs < 3600 {
        format!("{} min ago", ((secs + 30) / 60).max(1))
    } else if secs < 86_400 {
        format!("{} h ago", secs / 3600)
    } else {
        format!("{} d ago", secs / 86_400)
    }
}

/// Local clock text for a reset time: `14:30` today, `Mon 09:00` within a
/// week, otherwise `12 Dec 09:00`.
pub fn format_local_time<Tz>(at: DateTime<Utc>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let local = at.with_timezone(tz);
    let today = now.with_timezone(tz);
    let days_ahead = local.date_naive().num_days_from_ce() - today.date_naive().num_days_from_ce();
    if days_ahead == 0 {
        local.format("%H:%M").to_string()
    } else if (0..7).contains(&days_ahead) {
        local.format("%a %H:%M").to_string()
    } else {
        local.format("%d %b %H:%M").to_string()
    }
}

/// `in 2h 18m (14:30)`; `now` if the reset time has passed.
pub fn format_reset<Tz>(reset: DateTime<Utc>, now: DateTime<Utc>, tz: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    if reset <= now {
        return "now".into();
    }
    format!(
        "in {} ({})",
        format_duration_short(reset - now),
        format_local_time(reset, now, tz)
    )
}

// ---------------------------------------------------------------------------
// Detail popup
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum DetailRow {
    Title(String),
    /// A usage window: label left, value right, optional bar.
    Metric {
        label: String,
        value: String,
        severity: Severity,
        bar: Option<f32>,
    },
    /// Secondary text.
    Note(String),
    /// Something the user should notice (errors, stale data).
    Alert(String),
    Spacer,
}

fn push_window_rows<Tz>(
    rows: &mut Vec<DetailRow>,
    label: &str,
    w: Option<&UsageWindow>,
    ctx: &ViewContext<'_>,
    tz: &Tz,
    with_bar: bool,
) where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    match w {
        None => {
            rows.push(DetailRow::Metric {
                label: label.into(),
                value: "--".into(),
                severity: Severity::Normal,
                bar: None,
            });
            rows.push(DetailRow::Note("Not reported by Claude Code".into()));
        }
        Some(w) if w.has_reset(ctx.now) => {
            rows.push(DetailRow::Metric {
                label: label.into(),
                value: "--".into(),
                severity: Severity::Normal,
                bar: None,
            });
            let at = w
                .reset_at
                .map(|r| format_local_time(r, ctx.now, tz))
                .unwrap_or_default();
            rows.push(DetailRow::Note(format!("Window reset at {at} – waiting for refresh")));
        }
        Some(w) => {
            let severity = ctx.thresholds.classify(w.used_percent);
            rows.push(DetailRow::Metric {
                label: label.into(),
                value: format!("{} used", format_percent(w.used_percent)),
                severity,
                bar: with_bar.then_some(w.used_percent),
            });
            let reset = match w.reset_at {
                Some(r) => format!("resets {}", format_reset(r, ctx.now, tz)),
                None => "reset time unknown".into(),
            };
            rows.push(DetailRow::Note(format!(
                "{} remaining · {}",
                format_percent(w.remaining_percent),
                reset
            )));
        }
    }
}

/// Rows of the detail popup.
pub fn detail_rows<Tz>(ctx: &ViewContext<'_>, tz: &Tz) -> Vec<DetailRow>
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let st = ctx.state;
    let mut rows = vec![DetailRow::Title("Claude Code Usage".into())];

    let Some(snap) = &st.snapshot else {
        if let Some(err) = &st.last_error {
            rows.push(DetailRow::Alert("Usage unavailable".into()));
            rows.push(DetailRow::Note(err.message.clone()));
            rows.push(DetailRow::Note(format!(
                "Last attempt {}",
                format_age(ctx.now - err.at)
            )));
        } else {
            rows.push(DetailRow::Note("Fetching usage from Claude Code…".into()));
        }
        rows.push(DetailRow::Spacer);
        rows.push(DetailRow::Note("Click to refresh · right-click for menu".into()));
        return rows;
    };

    push_window_rows(&mut rows, "5-hour limit", snap.five_hour.as_ref(), ctx, tz, true);
    rows.push(DetailRow::Spacer);
    push_window_rows(&mut rows, "Weekly limit", snap.weekly.as_ref(), ctx, tz, true);

    for scoped in &snap.scoped {
        rows.push(DetailRow::Spacer);
        push_window_rows(&mut rows, &scoped.label, Some(&scoped.window), ctx, tz, false);
    }

    rows.push(DetailRow::Spacer);
    let fetched = snap.fetched_at;
    let age = format_age(ctx.now - fetched);
    let clock = fetched.with_timezone(tz).format("%H:%M:%S").to_string();
    match ctx.freshness() {
        Freshness::Live => rows.push(DetailRow::Note(format!("Updated {clock}"))),
        Freshness::Cached => {
            if let Some(err) = &st.last_error {
                rows.push(DetailRow::Alert(format!("Last update failed: {}", err.message)));
            }
            rows.push(DetailRow::Alert(format!("Cached data from {clock} ({age})")));
        }
        Freshness::Stale => {
            if let Some(err) = &st.last_error {
                rows.push(DetailRow::Alert(format!("Last update failed: {}", err.message)));
            }
            rows.push(DetailRow::Alert(format!("Showing data from {clock} ({age})")));
        }
        Freshness::Unavailable => {}
    }
    if st.in_flight {
        rows.push(DetailRow::Note("Refreshing…".into()));
    }
    if let Some(plan) = &snap.subscription_type {
        rows.push(DetailRow::Note(format!("Plan: {plan}")));
    }
    rows.push(DetailRow::Note("Click to refresh · right-click for menu".into()));
    rows
}

// ---------------------------------------------------------------------------
// Tray tooltip and menu header
// ---------------------------------------------------------------------------

/// Maximum tooltip length in UTF-16 units (`NOTIFYICONDATAW::szTip` is 128
/// including the terminator).
pub const TOOLTIP_MAX: usize = 127;

fn tooltip_window<Tz>(label: &str, w: Option<&UsageWindow>, ctx: &ViewContext<'_>, tz: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    match w {
        Some(w) if !w.has_reset(ctx.now) => match w.reset_at {
            Some(r) => format!(
                "{label}: {} (resets {})",
                format_percent(w.used_percent),
                if (r - ctx.now).num_hours() < 24 {
                    format_duration_short(r - ctx.now)
                } else {
                    format_local_time(r, ctx.now, tz)
                }
            ),
            None => format!("{label}: {}", format_percent(w.used_percent)),
        },
        _ => format!("{label}: --"),
    }
}

/// Multi-line tray tooltip, at most `TOOLTIP_MAX` UTF-16 units.
pub fn tray_tooltip<Tz>(ctx: &ViewContext<'_>, tz: &Tz) -> String
where
    Tz: TimeZone,
    Tz::Offset: Display,
{
    let st = ctx.state;
    let mut lines = vec![crate::APP_DISPLAY_NAME.to_string()];
    match &st.snapshot {
        None => {
            lines.push(match &st.last_error {
                Some(e) => format!("Unavailable: {}", e.message),
                None => "Fetching usage…".into(),
            });
        }
        Some(s) => {
            if ctx.show_five_hour || !ctx.show_weekly {
                lines.push(tooltip_window("5-hour", s.five_hour.as_ref(), ctx, tz));
            }
            if ctx.show_weekly {
                lines.push(tooltip_window("Weekly", s.weekly.as_ref(), ctx, tz));
            }
            match ctx.freshness() {
                Freshness::Cached | Freshness::Stale => {
                    lines.push(format!("Cached · {}", format_age(ctx.now - s.fetched_at)));
                }
                _ => {}
            }
        }
    }
    truncate_utf16(&lines.join("\n"), TOOLTIP_MAX)
}

/// Header lines of the context menu, e.g. `5-Hour: 72%`, `Weekly: 58%`.
pub fn menu_header(ctx: &ViewContext<'_>) -> Vec<String> {
    let st = ctx.state;
    let Some(s) = &st.snapshot else {
        return vec![if st.last_error.is_some() {
            "Usage unavailable".into()
        } else {
            "Fetching usage…".into()
        }];
    };
    let suffix = match ctx.freshness() {
        Freshness::Cached | Freshness::Stale => " (cached)",
        _ => "",
    };
    let fmt = |w: Option<&UsageWindow>| match window_value(w, ctx) {
        Some((v, _)) => v,
        None => "--".into(),
    };
    vec![
        format!("5-Hour: {}{suffix}", fmt(s.five_hour.as_ref())),
        format!("Weekly: {}{suffix}", fmt(s.weekly.as_ref())),
    ]
}

/// Truncates to `max` UTF-16 code units without splitting a surrogate pair.
pub fn truncate_utf16(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let n = c.len_utf16();
        if used + n > max {
            break;
        }
        used += n;
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ScopedWindow, UsageSnapshot};
    use chrono::FixedOffset;

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn tz() -> FixedOffset {
        FixedOffset::east_opt(7 * 3600).unwrap()
    }

    fn state_with(five: Option<f64>, weekly: Option<f64>, fetched: &str) -> UsageState {
        let mut st = UsageState::default();
        let snap = UsageSnapshot {
            five_hour: five.and_then(|v| UsageWindow::from_used(v, Some(t("2026-12-01T06:30:00Z")))),
            weekly: weekly.and_then(|v| UsageWindow::from_used(v, Some(t("2026-12-07T02:00:00Z")))),
            scoped: vec![ScopedWindow {
                label: "Fable (weekly)".into(),
                window: UsageWindow::from_used(3.0, None).unwrap(),
            }],
            subscription_type: Some("team".into()),
            fetched_at: t(fetched),
            source: "test".into(),
        };
        st.apply_success(snap, t(fetched));
        st
    }

    fn ctx<'a>(st: &'a UsageState, now: &str) -> ViewContext<'a> {
        ViewContext {
            state: st,
            show_five_hour: true,
            show_weekly: true,
            thresholds: Thresholds::default(),
            refresh_interval: Duration::from_secs(60),
            now: t(now),
        }
    }

    #[test]
    fn percent_formatting() {
        assert_eq!(format_percent(0.0), "0%");
        assert_eq!(format_percent(1.0), "1%");
        assert_eq!(format_percent(49.5), "50%");
        assert_eq!(format_percent(50.0), "50%");
        assert_eq!(format_percent(99.4), "99%");
        assert_eq!(format_percent(100.0), "100%");
        assert_eq!(format_percent(104.2), "104%");
        assert_eq!(format_percent(5000.0), ">999%");
        assert_eq!(format_percent(f32::NAN), "--");
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration_short(TimeDelta::seconds(5)), "<1m");
        assert_eq!(format_duration_short(TimeDelta::seconds(45 * 60)), "45m");
        assert_eq!(format_duration_short(TimeDelta::seconds(2 * 3600 + 18 * 60)), "2h 18m");
        assert_eq!(format_duration_short(TimeDelta::seconds(3 * 3600)), "3h");
        assert_eq!(format_duration_short(TimeDelta::seconds(3 * 86_400 + 4 * 3600)), "3d 4h");
        assert_eq!(format_duration_short(TimeDelta::seconds(-10)), "<1m");
        assert_eq!(format_age(TimeDelta::seconds(10)), "just now");
        assert_eq!(format_age(TimeDelta::seconds(4 * 60)), "4 min ago");
        assert_eq!(format_age(TimeDelta::seconds(2 * 3600 + 5)), "2 h ago");
    }

    #[test]
    fn local_times() {
        let now = t("2026-12-01T02:00:00Z"); // 09:00 local (+07)
        assert_eq!(format_local_time(t("2026-12-01T07:30:00Z"), now, &tz()), "14:30");
        // 2026-12-07 is a Monday; 02:00Z = 09:00 local.
        assert_eq!(format_local_time(t("2026-12-07T02:00:00Z"), now, &tz()), "Mon 09:00");
        assert_eq!(format_local_time(t("2026-12-20T02:00:00Z"), now, &tz()), "20 Dec 09:00");
        assert_eq!(
            format_reset(t("2026-12-01T04:18:00Z"), now, &tz()),
            "in 2h 18m (11:18)"
        );
        assert_eq!(format_reset(t("2026-12-01T01:00:00Z"), now, &tz()), "now");
    }

    #[test]
    fn widget_single_and_two_lines() {
        let st = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T02:00:30Z");
        let m = widget_model(&c, false);
        assert_eq!(m.plain_text(), "5H 72%  |  W 58%");
        assert!(!m.dimmed);
        let m2 = widget_model(&c, true);
        assert_eq!(m2.plain_text(), "5H 72%\nW 58%");
    }

    #[test]
    fn widget_severity_roles() {
        let st = state_with(Some(80.0), Some(95.0), "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T02:00:30Z");
        let m = widget_model(&c, true);
        assert_eq!(m.lines[0][1].role, RunRole::Value(Severity::Warning));
        assert_eq!(m.lines[1][1].role, RunRole::Value(Severity::Critical));
    }

    #[test]
    fn widget_missing_windows_and_reset() {
        let st = state_with(Some(10.0), None, "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T02:00:30Z");
        assert_eq!(widget_model(&c, false).plain_text(), "5H 10%  |  W --");

        let st = state_with(None, Some(20.0), "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T02:00:30Z");
        assert_eq!(widget_model(&c, false).plain_text(), "5H --  |  W 20%");

        // 5-hour window reset at 06:30Z has passed: value is outdated.
        let st = state_with(Some(90.0), Some(20.0), "2026-12-01T06:29:00Z");
        let c = ctx(&st, "2026-12-01T06:31:00Z");
        assert_eq!(widget_model(&c, false).plain_text(), "5H --  |  W 20%");
    }

    #[test]
    fn widget_respects_visibility_flags() {
        let st = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        let mut c = ctx(&st, "2026-12-01T02:00:30Z");
        c.show_weekly = false;
        assert_eq!(widget_model(&c, false).plain_text(), "5H 72%");
        c.show_weekly = true;
        c.show_five_hour = false;
        assert_eq!(widget_model(&c, false).plain_text(), "W 58%");
        c.show_weekly = false;
        assert_eq!(widget_model(&c, false).plain_text(), "5H 72%");
    }

    #[test]
    fn widget_without_data() {
        let st = UsageState::default();
        let c = ctx(&st, "2026-12-01T02:00:00Z");
        assert_eq!(widget_model(&c, false).plain_text(), "Claude …");
        let mut st = UsageState::default();
        st.apply_error("cli_not_found", "Claude Code CLI not found".into(), t("2026-12-01T02:00:00Z"));
        let c = ctx(&st, "2026-12-01T02:00:00Z");
        assert_eq!(widget_model(&c, false).plain_text(), "Claude --");
    }

    #[test]
    fn widget_dims_stale_and_cached() {
        let mut st = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        st.apply_error("timeout", "Timed out".into(), t("2026-12-01T02:01:00Z"));
        let c = ctx(&st, "2026-12-01T02:01:00Z");
        let m = widget_model(&c, false);
        assert!(m.dimmed);
        assert_eq!(m.plain_text(), "5H 72%  |  W 58%");

        let cached = UsageState::with_cached(st.snapshot.clone());
        let c = ctx(&cached, "2026-12-01T02:01:00Z");
        assert!(widget_model(&c, false).dimmed);
    }

    #[test]
    fn detail_rows_content() {
        let st = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T04:12:00Z"); // 2h 18m before the 5h reset
        let rows = detail_rows(&c, &tz());
        assert_eq!(rows[0], DetailRow::Title("Claude Code Usage".into()));
        assert!(rows.contains(&DetailRow::Metric {
            label: "5-hour limit".into(),
            value: "72% used".into(),
            severity: Severity::Normal,
            bar: Some(72.0),
        }));
        assert!(rows.contains(&DetailRow::Note("28% remaining · resets in 2h 18m (13:30)".into())));
        assert!(rows.iter().any(|r| matches!(r, DetailRow::Note(n) if n.starts_with("42% remaining · resets in 5d"))));
        assert!(rows.iter().any(|r| matches!(r, DetailRow::Metric { label, .. } if label == "Fable (weekly)")));
        assert!(rows.contains(&DetailRow::Note("Plan: team".into())));
        // Data is 2h old with a 60 s interval -> stale -> explicit notice.
        assert!(rows.iter().any(|r| matches!(r, DetailRow::Alert(a) if a.starts_with("Showing data from 09:00:00"))));
    }

    #[test]
    fn detail_rows_cached_with_error_explain_why() {
        let fresh = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        let mut st = UsageState::with_cached(fresh.snapshot.clone());
        st.apply_error("not_logged_in", "Claude Code is not logged in".into(), t("2026-12-01T02:05:00Z"));
        let c = ctx(&st, "2026-12-01T02:05:00Z");
        let rows = detail_rows(&c, &tz());
        assert!(rows.contains(&DetailRow::Alert("Last update failed: Claude Code is not logged in".into())));
        assert!(rows.iter().any(|r| matches!(r, DetailRow::Alert(a) if a.starts_with("Cached data from 09:00:00"))));
    }

    #[test]
    fn detail_rows_without_data() {
        let mut st = UsageState::default();
        st.apply_error("cli_not_found", "Claude Code CLI not found".into(), t("2026-12-01T02:00:00Z"));
        let c = ctx(&st, "2026-12-01T02:05:00Z");
        let rows = detail_rows(&c, &tz());
        assert!(rows.contains(&DetailRow::Alert("Usage unavailable".into())));
        assert!(rows.contains(&DetailRow::Note("Claude Code CLI not found".into())));
    }

    #[test]
    fn tooltip_and_menu() {
        let st = state_with(Some(72.0), Some(58.0), "2026-12-01T02:00:00Z");
        let c = ctx(&st, "2026-12-01T04:12:00Z");
        let tip = tray_tooltip(&c, &tz());
        assert!(tip.starts_with("Claude Usage Tray\n5-hour: 72% (resets 2h 18m)\nWeekly: 58% (resets Mon 09:00)"), "{tip}");
        assert!(tip.encode_utf16().count() <= TOOLTIP_MAX);
        let header = menu_header(&c);
        assert_eq!(header, vec!["5-Hour: 72% (cached)".to_string(), "Weekly: 58% (cached)".to_string()]);

        let fresh = ctx(&st, "2026-12-01T02:00:20Z");
        assert_eq!(menu_header(&fresh), vec!["5-Hour: 72%".to_string(), "Weekly: 58%".to_string()]);
    }

    #[test]
    fn utf16_truncation() {
        assert_eq!(truncate_utf16("abc", 2), "ab");
        assert_eq!(truncate_utf16("a😀b", 2), "a");
        assert_eq!(truncate_utf16("a😀b", 3), "a😀");
    }
}
