//! Parsing of Claude Code's stream-json control protocol output.
//!
//! The CLI is started with `--input-format stream-json --output-format
//! stream-json`; we send one `get_usage` control request and the CLI prints
//! NDJSON lines on stdout. One of them is the `control_response` for our
//! request id. Everything here is pure and unit tested.

use crate::models::{ScopedWindow, UsageSnapshot, UsageWindow};
use crate::usage::provider::UsageError;
use chrono::{DateTime, Utc};
use serde_json::Value;

/// Source tag stored in snapshots produced by this parser.
pub const SOURCE_TAG: &str = "claude-code get_usage";

/// Builds the request line (without trailing newline).
pub fn build_get_usage_request(request_id: &str) -> String {
    serde_json::json!({
        "type": "control_request",
        "request_id": request_id,
        "request": { "subtype": "get_usage", "skip_behaviors": true }
    })
    .to_string()
}

/// A `control_response` addressed to our request.
#[derive(Debug, Clone, PartialEq)]
pub enum ControlReply {
    Success(Value),
    Error {
        message: String,
        code: Option<String>,
    },
}

/// Returns the control reply contained in `line` if it is a
/// `control_response` for `request_id`; `None` for every other line
/// (other message types, other request ids, non-JSON noise).
pub fn match_control_response(line: &str, request_id: &str) -> Option<ControlReply> {
    let line = line.trim();
    if !line.starts_with('{') {
        return None;
    }
    let v: Value = serde_json::from_str(line).ok()?;
    if v.get("type").and_then(Value::as_str) != Some("control_response") {
        return None;
    }
    let resp = v.get("response")?;
    if resp.get("request_id").and_then(Value::as_str) != Some(request_id) {
        return None;
    }
    match resp.get("subtype").and_then(Value::as_str) {
        Some("success") => Some(ControlReply::Success(
            resp.get("response").cloned().unwrap_or(Value::Null),
        )),
        Some("error") => Some(ControlReply::Error {
            message: resp
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("unknown error")
                .to_string(),
            code: resp
                .get("error_code")
                .and_then(Value::as_str)
                .map(str::to_string),
        }),
        other => Some(ControlReply::Error {
            message: format!("unexpected control_response subtype {other:?}"),
            code: None,
        }),
    }
}

/// Parses an ISO-8601 string or a Unix timestamp (seconds or milliseconds).
pub fn parse_timestamp(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::String(s) => DateTime::parse_from_rfc3339(s.trim())
            .ok()
            .map(|d| d.with_timezone(&Utc)),
        Value::Number(n) => {
            let f = n.as_f64()?;
            if !f.is_finite() || f <= 0.0 {
                return None;
            }
            // Heuristic: values above 1e12 are milliseconds.
            let secs = if f > 1e12 { f / 1000.0 } else { f };
            let whole = secs.trunc() as i64;
            let nanos = ((secs - secs.trunc()) * 1e9) as u32;
            DateTime::from_timestamp(whole, nanos)
        }
        _ => None,
    }
}

fn number(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_f64)
}

/// Parses one window object: `{"utilization": 12, "resets_at": "..."}`.
/// Also accepts `used_percentage` (status line shape) and `percent`
/// (`limits[]` shape). Returns `None` when no percentage is present.
pub fn parse_window(v: &Value) -> Option<UsageWindow> {
    if !v.is_object() {
        return None;
    }
    let used = number(v.get("utilization"))
        .or_else(|| number(v.get("used_percentage")))
        .or_else(|| number(v.get("percent")))?;
    let reset = v.get("resets_at").and_then(parse_timestamp);
    UsageWindow::from_used(used, reset)
}

fn window_from_limits(limits: Option<&Value>, kind: &str) -> Option<UsageWindow> {
    limits?
        .as_array()?
        .iter()
        .find(|l| l.get("kind").and_then(Value::as_str) == Some(kind))
        .and_then(parse_window)
}

/// Converts the `response` object of a successful `get_usage` reply into a
/// snapshot.
pub fn parse_get_usage_response(
    resp: &Value,
    fetched_at: DateTime<Utc>,
) -> Result<UsageSnapshot, UsageError> {
    if !resp.is_object() {
        return Err(UsageError::Protocol(
            "get_usage response is not a JSON object".into(),
        ));
    }
    let subscription_type = resp
        .get("subscription_type")
        .and_then(Value::as_str)
        .map(str::to_string);
    let available = resp.get("rate_limits_available").and_then(Value::as_bool);
    let rate_limits = resp.get("rate_limits").filter(|v| v.is_object());

    if available == Some(false) {
        return Err(UsageError::RateLimitsUnavailable { subscription_type });
    }
    let Some(rl) = rate_limits else {
        // `rate_limits_available: true` with `rate_limits: null` is how
        // Claude Code reports that its usage request failed (e.g. HTTP 429
        // with a retry hold, offline, or refused locally because the CLI runs
        // in essential-traffic mode – see `claude_code::CHILD_ENV`). Older
        // CLIs without the flag: protocol.
        return Err(if available == Some(true) {
            UsageError::TemporarilyUnavailable
        } else {
            UsageError::Protocol("get_usage response has no rate_limits object".into())
        });
    };

    let limits = rl.get("limits");
    let five_hour = rl
        .get("five_hour")
        .and_then(parse_window)
        .or_else(|| window_from_limits(limits, "session"));
    let weekly = rl
        .get("seven_day")
        .and_then(parse_window)
        .or_else(|| window_from_limits(limits, "weekly_all"));

    let mut scoped: Vec<ScopedWindow> = Vec::new();
    let mut push = |label: String, window: UsageWindow| {
        if !scoped.iter().any(|s| s.label.eq_ignore_ascii_case(&label)) {
            scoped.push(ScopedWindow { label, window });
        }
    };
    for (key, label) in [("seven_day_opus", "Opus"), ("seven_day_sonnet", "Sonnet")] {
        if let Some(w) = rl.get(key).and_then(parse_window) {
            push(format!("{label} (weekly)"), w);
        }
    }
    if let Some(items) = rl.get("model_scoped").and_then(Value::as_array) {
        for item in items {
            let name = item
                .get("display_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Model");
            if let Some(w) = parse_window(item) {
                push(format!("{name} (weekly)"), w);
            }
        }
    }

    if five_hour.is_none() && weekly.is_none() {
        return Err(UsageError::NoUsageData);
    }
    Ok(UsageSnapshot {
        five_hour,
        weekly,
        scoped,
        subscription_type,
        fetched_at,
        source: SOURCE_TAG.to_string(),
    })
}

fn looks_like_auth_error(lower: &str) -> bool {
    const PATTERNS: &[&str] = &[
        "not logged in",
        "please run /login",
        "run `claude login`",
        "login required",
        "log in again",
        "invalid api key",
        "authentication failed",
        "authentication_error",
        "unauthorized",
        "oauth token has expired",
        "token expired",
    ];
    PATTERNS.iter().any(|p| lower.contains(p))
}

/// Maps an `error` control reply to a `UsageError`.
pub fn classify_control_error(message: &str, code: Option<&str>) -> UsageError {
    let lower = message.to_ascii_lowercase();
    if code == Some("unsupported_request")
        || lower.contains("unsupported control request")
        || lower.contains("is not supported in this context")
    {
        UsageError::Unsupported(truncate(message, 200))
    } else if looks_like_auth_error(&lower) {
        UsageError::NotLoggedIn(truncate(message, 200))
    } else {
        UsageError::Protocol(format!("control error: {}", truncate(message, 200)))
    }
}

/// Extracts the option from `error: unknown option '--foo'`.
pub fn extract_unknown_option(stderr: &str) -> Option<String> {
    let lower = stderr.to_ascii_lowercase();
    let idx = lower.find("unknown option")?;
    // `to_ascii_lowercase` keeps byte offsets identical.
    let rest = &stderr[idx + "unknown option".len()..];
    let rest = rest.trim_start();
    let quote = rest.chars().next()?;
    if matches!(quote, '\'' | '"' | '`') {
        let inner = &rest[quote.len_utf8()..];
        let end = inner.find(quote)?;
        Some(inner[..end].to_string())
    } else {
        rest.split_whitespace().next().map(str::to_string)
    }
}

/// Classifies a process that ended without a usable control reply.
pub fn classify_failure(exit_code: Option<i32>, stderr: &str) -> UsageError {
    if let Some(opt) = extract_unknown_option(stderr) {
        return UsageError::UnknownOption(opt);
    }
    let lower = stderr.to_ascii_lowercase();
    if looks_like_auth_error(&lower) {
        return UsageError::NotLoggedIn(truncate(first_line(stderr), 200));
    }
    UsageError::ProcessFailed {
        code: exit_code,
        stderr: truncate(stderr.trim(), 300),
    }
}

/// Scans the complete stdout of the CLI for the reply to `request_id`.
/// `None` means the reply was not found at all.
pub fn scan_output(
    stdout: &str,
    request_id: &str,
    fetched_at: DateTime<Utc>,
) -> Option<Result<UsageSnapshot, UsageError>> {
    for line in stdout.lines() {
        match match_control_response(line, request_id) {
            Some(ControlReply::Success(v)) => return Some(parse_get_usage_response(&v, fetched_at)),
            Some(ControlReply::Error { message, code }) => {
                return Some(Err(classify_control_error(&message, code.as_deref())))
            }
            None => continue,
        }
    }
    None
}

/// Extracts the version line from `claude --version` output,
/// e.g. `2.1.333 (Claude Code)`.
pub fn parse_version(stdout: &str) -> Option<String> {
    let line = stdout.lines().map(str::trim).find(|l| !l.is_empty())?;
    if !line.chars().next()?.is_ascii_digit() {
        return None;
    }
    Some(truncate(line, 80))
}

fn first_line(s: &str) -> &str {
    s.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")
}

/// Truncates to at most `max` characters (not bytes), appending `…`.
pub fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T02:15:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    #[test]
    fn request_is_single_line_json() {
        let r = build_get_usage_request("cut-7");
        assert!(!r.contains('\n'));
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["type"], "control_request");
        assert_eq!(v["request_id"], "cut-7");
        assert_eq!(v["request"]["subtype"], "get_usage");
        assert_eq!(v["request"]["skip_behaviors"], true);
    }

    #[test]
    fn ignores_other_lines() {
        assert!(match_control_response("", "a").is_none());
        assert!(match_control_response("not json", "a").is_none());
        assert!(match_control_response(r#"{"type":"system","subtype":"ui_invalidate"}"#, "a").is_none());
        let other_id = r#"{"type":"control_response","response":{"subtype":"success","request_id":"b","response":{}}}"#;
        assert!(match_control_response(other_id, "a").is_none());
    }

    #[test]
    fn timestamps() {
        let iso = parse_timestamp(&Value::String("2026-12-01T06:09:59.531055+00:00".into())).unwrap();
        assert_eq!(iso.timestamp(), 1_796_105_399);
        let secs = parse_timestamp(&serde_json::json!(1_796_105_399)).unwrap();
        assert_eq!(secs.timestamp(), 1_796_105_399);
        let millis = parse_timestamp(&serde_json::json!(1_796_105_399_000u64)).unwrap();
        assert_eq!(millis.timestamp(), 1_796_105_399);
        assert!(parse_timestamp(&Value::String("tomorrow".into())).is_none());
        assert!(parse_timestamp(&Value::Null).is_none());
        assert!(parse_timestamp(&serde_json::json!(-5)).is_none());
    }

    #[test]
    fn window_shapes() {
        let w = parse_window(&serde_json::json!({"utilization": 12.5, "resets_at": null})).unwrap();
        assert_eq!(w.used_percent, 12.5);
        assert_eq!(w.remaining_percent, 87.5);
        assert!(w.reset_at.is_none());
        let w = parse_window(&serde_json::json!({"used_percentage": 40, "resets_at": 1_796_105_399})).unwrap();
        assert_eq!(w.used_percent, 40.0);
        assert!(w.reset_at.is_some());
        assert!(parse_window(&serde_json::json!({"utilization": null})).is_none());
        assert!(parse_window(&serde_json::json!(null)).is_none());
        assert!(parse_window(&serde_json::json!("72%")).is_none());
    }

    #[test]
    fn unknown_option_extraction() {
        assert_eq!(
            extract_unknown_option("error: unknown option '--safe-mode'\n").as_deref(),
            Some("--safe-mode")
        );
        assert_eq!(
            extract_unknown_option("Error: Unknown option \"--x\"").as_deref(),
            Some("--x")
        );
        assert_eq!(extract_unknown_option("error: unknown option --y now").as_deref(), Some("--y"));
        assert!(extract_unknown_option("all good").is_none());
    }

    #[test]
    fn failure_classification() {
        assert_eq!(
            classify_failure(Some(1), "error: unknown option '--safe-mode'"),
            UsageError::UnknownOption("--safe-mode".into())
        );
        assert!(matches!(
            classify_failure(Some(1), "Not logged in · Please run /login"),
            UsageError::NotLoggedIn(_)
        ));
        assert!(matches!(
            classify_failure(Some(3), "segfault"),
            UsageError::ProcessFailed { code: Some(3), .. }
        ));
        assert!(matches!(
            classify_control_error("Unsupported control request subtype: get_usage", Some("unsupported_request")),
            UsageError::Unsupported(_)
        ));
        assert!(matches!(
            classify_control_error("OAuth token has expired", None),
            UsageError::NotLoggedIn(_)
        ));
        assert!(matches!(classify_control_error("boom", None), UsageError::Protocol(_)));
    }

    #[test]
    fn versions() {
        assert_eq!(parse_version("2.1.333 (Claude Code)\n").as_deref(), Some("2.1.333 (Claude Code)"));
        assert_eq!(parse_version("\n  1.0.0\n").as_deref(), Some("1.0.0"));
        assert!(parse_version("").is_none());
        assert!(parse_version("error: something").is_none());
    }

    #[test]
    fn scan_finds_reply_after_noise() {
        let out = concat!(
            "{\"type\":\"system\",\"subtype\":\"ui_invalidate\"}\n",
            "garbage line\n",
            "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"r1\",",
            "\"response\":{\"subscription_type\":\"pro\",\"rate_limits_available\":true,",
            "\"rate_limits\":{\"five_hour\":{\"utilization\":72,\"resets_at\":\"2026-12-01T06:09:59Z\"},",
            "\"seven_day\":{\"utilization\":58,\"resets_at\":\"2026-12-04T12:59:59Z\"}}}}}\n"
        );
        let snap = scan_output(out, "r1", now()).unwrap().unwrap();
        assert_eq!(snap.five_hour.unwrap().used_percent, 72.0);
        assert_eq!(snap.weekly.unwrap().used_percent, 58.0);
        assert_eq!(snap.subscription_type.as_deref(), Some("pro"));
        assert!(scan_output(out, "other", now()).is_none());
    }

    #[test]
    fn truncate_counts_chars() {
        assert_eq!(truncate("abc", 5), "abc");
        assert_eq!(truncate("ábcdef", 3), "ábc…");
    }
}
