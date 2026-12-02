//! Parser tests against the response shape captured from Claude Code 2.1.333
//! plus synthetic edge cases.

use chrono::{DateTime, Utc};
use claude_usage_tray::usage::parser::{
    classify_failure, match_control_response, parse_get_usage_response, scan_output, ControlReply,
};
use claude_usage_tray::usage::UsageError;
use serde_json::{json, Value};

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-12-01T02:15:25Z").unwrap().with_timezone(&Utc)
}

fn fixture() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/get_usage_team.jsonl")).unwrap()
}

fn response(rate_limits: Value) -> Value {
    json!({
        "subscription_type": "max",
        "rate_limits_available": true,
        "rate_limits": rate_limits
    })
}

#[test]
fn real_cli_output() {
    let snap = scan_output(&fixture(), "cut-1", now()).expect("reply found").expect("parsed");
    let five = snap.five_hour.unwrap();
    let week = snap.weekly.unwrap();
    assert_eq!(five.used_percent, 12.0);
    assert_eq!(five.remaining_percent, 88.0);
    assert_eq!(five.reset_at.unwrap().to_rfc3339(), "2026-12-01T06:09:59.531055+00:00");
    assert_eq!(week.used_percent, 34.0);
    assert_eq!(week.remaining_percent, 66.0);
    assert_eq!(week.reset_at.unwrap().timestamp(), 1_796_389_199);
    assert_eq!(snap.subscription_type.as_deref(), Some("team"));
    assert_eq!(snap.scoped.len(), 1);
    assert_eq!(snap.scoped[0].label, "Fable (weekly)");
    assert_eq!(snap.fetched_at, now());
}

#[test]
fn other_request_id_is_ignored() {
    assert!(scan_output(&fixture(), "cut-2", now()).is_none());
}

#[test]
fn percent_edge_values() {
    for (v, remaining) in [(0.0, 100.0), (1.0, 99.0), (50.0, 50.0), (99.0, 1.0), (100.0, 0.0), (104.5, 0.0)] {
        let r = response(json!({"five_hour": {"utilization": v, "resets_at": null}, "seven_day": {"utilization": v}}));
        let s = parse_get_usage_response(&r, now()).unwrap();
        assert_eq!(s.five_hour.unwrap().used_percent, v as f32);
        assert_eq!(s.five_hour.unwrap().remaining_percent, remaining as f32);
        assert!(s.five_hour.unwrap().reset_at.is_none(), "missing reset stays None");
    }
}

#[test]
fn missing_weekly() {
    let r = response(json!({"five_hour": {"utilization": 72, "resets_at": "2026-12-01T06:00:00Z"}, "seven_day": null}));
    let s = parse_get_usage_response(&r, now()).unwrap();
    assert!(s.five_hour.is_some());
    assert!(s.weekly.is_none());
}

#[test]
fn missing_five_hour_falls_back_to_limits_array() {
    let r = response(json!({
        "five_hour": null,
        "seven_day": {"utilization": 58},
        "limits": [{"kind": "session", "percent": 41, "resets_at": "2026-12-01T06:00:00Z"}]
    }));
    let s = parse_get_usage_response(&r, now()).unwrap();
    assert_eq!(s.five_hour.unwrap().used_percent, 41.0);
    assert_eq!(s.weekly.unwrap().used_percent, 58.0);
}

#[test]
fn missing_both_windows() {
    let r = response(json!({"five_hour": null, "seven_day": null}));
    assert_eq!(parse_get_usage_response(&r, now()), Err(UsageError::NoUsageData));
}

#[test]
fn rate_limits_not_applicable() {
    let r = json!({"subscription_type": null, "rate_limits_available": false, "rate_limits": null});
    assert_eq!(
        parse_get_usage_response(&r, now()),
        Err(UsageError::RateLimitsUnavailable { subscription_type: None })
    );
}

#[test]
fn rate_limits_null_while_available_is_temporary() {
    // Observed from Claude Code 2.1.333/2.1.334 whenever its usage request
    // fails (HTTP 429, offline, or refused in essential-traffic mode).
    let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"u1","response":{"session":{"total_cost_usd":0},"subscription_type":"team","rate_limits_available":true,"rate_limits":null,"behaviors":null}}}"#;
    let err = scan_output(line, "u1", now()).unwrap().unwrap_err();
    assert_eq!(err, UsageError::TemporarilyUnavailable);
    assert!(err.wants_long_backoff());
}

#[test]
fn rate_limits_missing_without_flag_is_protocol_error() {
    let r = json!({"rate_limits": null});
    assert!(matches!(parse_get_usage_response(&r, now()), Err(UsageError::Protocol(_))));
    assert!(matches!(parse_get_usage_response(&json!([1, 2]), now()), Err(UsageError::Protocol(_))));
}

#[test]
fn unsupported_request_reply() {
    let line = r#"{"type":"control_response","response":{"subtype":"error","request_id":"cut-9","error":"Unsupported control request subtype: get_usage","error_code":"unsupported_request"}}"#;
    match match_control_response(line, "cut-9") {
        Some(ControlReply::Error { code, .. }) => assert_eq!(code.as_deref(), Some("unsupported_request")),
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(scan_output(line, "cut-9", now()), Some(Err(UsageError::Unsupported(_)))));
}

#[test]
fn invalid_json_and_text() {
    assert!(scan_output("{\"type\":\"control_response\", broken", "cut-1", now()).is_none());
    assert!(scan_output("Welcome to Claude Code!\nsome text\n", "cut-1", now()).is_none());
    // A success reply with a non-object body.
    let line = r#"{"type":"control_response","response":{"subtype":"success","request_id":"x","response":"oops"}}"#;
    assert!(matches!(scan_output(line, "x", now()), Some(Err(UsageError::Protocol(_)))));
}

#[test]
fn cli_failures() {
    assert_eq!(
        classify_failure(Some(1), "error: unknown option '--safe-mode'\n"),
        UsageError::UnknownOption("--safe-mode".into())
    );
    assert!(matches!(
        classify_failure(Some(1), "Error: When using --print, --output-format=stream-json requires --verbose"),
        UsageError::ProcessFailed { code: Some(1), .. }
    ));
    assert!(matches!(classify_failure(None, "Invalid API key · Please run /login"), UsageError::NotLoggedIn(_)));
}
