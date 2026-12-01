# Claude Code usage research

This document records how Claude Usage Tray obtains the Claude Code plan usage
(5-hour and weekly limits), what was tested on the development machine, and what
the limitations are. Nothing in here is guessed: every output below was observed
on the machine on **2026-12-01**.

## Environment

| Item | Value |
|---|---|
| OS | Windows 10 Pro 10.0.19045 |
| Claude Code | `2.1.333 (Claude Code)` (native build) |
| Executable | `%USERPROFILE%\.local\bin\claude.exe` (416 MB, Bun single-file executable) |
| Auth | `claude.ai` OAuth login, `subscriptionType: "team"` |

## Commands tested

### `claude --version`

```
2.1.333 (Claude Code)
```

Used by the app once at startup for diagnostics (logged, shown in *About*).

### `claude --help`

Top-level commands: `agents, attach, auth, auto-mode, doctor, gateway, import,
install, logs, mcp, plugin, purge, respawn, rm, setup-token, stop, ultrareview,
update`. **There is no `usage`, `limits`, `quota`, `status` or `stats`
subcommand.** Relevant options found: `-p/--print`, `--input-format stream-json`,
`--output-format stream-json`, `--verbose`, `--no-session-persistence`,
`--strict-mcp-config`, `--tools`, `--safe-mode`, `--disable-slash-commands`,
`--bare`.

### `claude auth status --json`

Returns login state only (fields: `loggedIn`, `authMethod`, `apiProvider`,
`subscriptionType`, `planTier`, `loginExpiresAt`, `email`, `orgId`, `orgName`, …).
**No usage numbers.** The app does not call it: usage data is enough, and it would
pull personal identifiers (email, org id) into the process for no benefit.

### `claude agents --help`, `claude doctor --help`, `claude auth --help`

Nothing usage related.

### Interactive `/usage`

Interactive TUI screen ("Current session", "Current week (all models)",
"Current week (Sonnet only)", "% used"). It is designed for humans in the
terminal, so it was not used as a data source. Sending `/usage` as a `-p` prompt
was deliberately **not** tested because an unrecognised slash command could be
forwarded to the model and spend tokens.

## Mechanisms discovered in the shipped CLI

The strings of the installed binary were inspected (read-only) to find how
Claude Code itself obtains its usage data.

1. **HTTP endpoint `GET /api/oauth/usage`** (variants with `?skip_spend=1` etc.)
   called with the OAuth bearer token. This is what `/usage` uses internally.
   *Rejected*: undocumented, and it would require the app to read
   `~/.claude/.credentials.json` (an OAuth token) – the requirements forbid
   reading credentials when a legitimate mechanism exists.

2. **Status line input field `rate_limits`** – documented in the embedded
   status line reference:
   `rate_limits.five_hour.used_percentage`, `rate_limits.five_hour.resets_at`
   (Unix epoch seconds), same for `seven_day`. Only delivered to a status line
   command *while an interactive session is running*, and only after the first
   API response. *Rejected as primary source*: it requires modifying the user's
   `settings.json` and produces no data while Claude Code is idle. Kept as a
   possible future fallback provider.

3. **SDK control request `get_usage`** over the stream-json control protocol –
   described in the binary as *"Requests the structured /usage data: session
   cost/usage totals plus claude.ai plan rate-limit utilization. Experimental —
   the shape may change."* **Chosen.** The CLI uses its own authentication
   (including its own token refresh); the app never sees a credential.

## Chosen mechanism: `get_usage` control request

### Command line

```
claude -p --input-format stream-json --output-format stream-json --verbose
       --no-session-persistence --strict-mcp-config --tools ""
       --safe-mode --disable-slash-commands
```

Environment: `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` (no auto-update check
or telemetry in the short-lived helper process). Working directory: the app's
data directory. Process is started with `CREATE_NO_WINDOW`, inside a Job Object
with `KILL_ON_JOB_CLOSE`.

Flag rationale:

| Flag | Why |
|---|---|
| `-p --input-format stream-json --output-format stream-json` | enables the SDK control protocol on stdin/stdout |
| `--verbose` | **required**: without it the CLI exits with `Error: When using --print, --output-format=stream-json requires --verbose` (exit 1) |
| `--no-session-persistence` | no transcript written (verified: file count under `~/.claude/projects` unchanged) |
| `--strict-mcp-config` | do not spawn the user's MCP servers on every poll |
| `--tools ""` | no tools needed |
| `--safe-mode` | do not run user hooks, plugins, CLAUDE.md loading – auth still works |
| `--disable-slash-commands` | skip skill/command discovery |
| `--bare` | **not used**: it disables OAuth ("OAuth and keychain are never read"), so plan limits would be unavailable |

### Request (one line on stdin, then stdin is closed)

```json
{"type":"control_request","request_id":"cut-1","request":{"subtype":"get_usage","skip_behaviors":true}}
```

No `initialize` request is needed and no user message is sent, so **no model
call happens and no tokens are spent**.

### Response (stdout, NDJSON)

Other lines may precede it (observed: a `{"type":"system","subtype":"ui_invalidate",…}`
line), so the parser scans for the `control_response` whose `request_id` matches.
Observed response (trimmed; zero/null-only fields removed):

```json
{"type":"control_response","response":{"subtype":"success","request_id":"u1","response":{
  "session":{"total_cost_usd":0,"total_api_duration_ms":0,"total_duration_ms":570, "...": "..."},
  "subscription_type":"team",
  "rate_limits_available":true,
  "rate_limits":{
    "five_hour":{"utilization":12,"resets_at":"2026-12-01T06:09:59.531055+00:00", "...": null},
    "seven_day":{"utilization":34,"resets_at":"2026-12-04T12:59:59.531071+00:00", "...": null},
    "seven_day_opus":null,"seven_day_sonnet":null,
    "limits":[
      {"kind":"session","group":"session","percent":12,"resets_at":"2026-12-01T06:09:59.531055+00:00","severity":"normal","is_active":false,"scope":null},
      {"kind":"weekly_all","group":"weekly","percent":34,"resets_at":"2026-12-04T12:59:59.531071+00:00","severity":"normal","is_active":true,"scope":null},
      {"kind":"weekly_scoped","group":"weekly","percent":0,"resets_at":"2026-12-04T13:00:00+00:00","severity":"normal","scope":{"model":{"display_name":"Fable"}}}
    ],
    "model_scoped":[{"display_name":"Fable","utilization":0,"resets_at":"2026-12-04T13:00:00+00:00"}]
  },
  "behaviors":null}}}
```

### Field mapping

| App field | Source (primary) | Fallback |
|---|---|---|
| 5-hour used % | `rate_limits.five_hour.utilization` (0–100) | `rate_limits.limits[kind="session"].percent` |
| 5-hour remaining % | `100 − used`, floored at 0 | – |
| 5-hour reset | `rate_limits.five_hour.resets_at` (ISO-8601) | `limits[kind="session"].resets_at` |
| weekly used % | `rate_limits.seven_day.utilization` | `limits[kind="weekly_all"].percent` |
| weekly reset | `rate_limits.seven_day.resets_at` | `limits[kind="weekly_all"].resets_at` |
| per-model weekly windows (detail popup only) | `rate_limits.model_scoped[]`, `seven_day_opus`, `seven_day_sonnet` | – |

`used`/`limit` absolute numbers are **not** provided by the source
(`limit_dollars`/`used_dollars` are `null` for subscription plans), so the app
only shows percentages.

### Timing and side effects (measured)

| Measurement | Value |
|---|---|
| Round trip (spawn → response) | 0.44–1.1 s |
| Exit code after stdin EOF | 0 |
| Transcripts written | none |
| `~/.claude.json` project entries added | none |
| Model calls / tokens | none |

### Error behaviour (tested)

| Case | Observed |
|---|---|
| stdin closed right after the request | response still delivered, exit 0 |
| unknown control subtype | `{"type":"control_response","response":{"subtype":"error","request_id":"b1","error":"Unsupported control request subtype: …","error_code":"unsupported_request"}}`, exit 0 |
| missing `--verbose` | stderr `Error: When using --print, --output-format=stream-json requires --verbose`, exit 1 |
| unknown CLI option (older CLI without e.g. `--safe-mode`) | stderr `error: unknown option '--x'`, exit 1 → app retries once with the minimal flag set |

From the response schema embedded in the CLI: `rate_limits_available` is
*"False when plan rate limits do not apply (API key, Bedrock, Vertex, or missing
profile scope) — rate_limits will be null."*

## Verified in the running app

* Startup fetch, scheduled 60 s refreshes and manual refreshes all returned the
  same values as the probe (5-hour 12 %, weekly 34 %) in 420–590 ms.
* `claude --version` detection: `2.1.333 (Claude Code)`.
* With `claude_path` pointing at a fake CLI that prints `Not logged in · Please
  run /login` and exits 1, the app classified it as `not_logged_in`, kept the
  cached values (dimmed, with the reason in the popup) and backed off to 120 s.
* With a fake CLI that never answers and `cli_timeout_seconds = 5`, the
  process tree (`cmd.exe` → `ping.exe`) was killed after 5 s by the job object.

## Server-side throttling (observed)

After a deliberate test burst (≈25 `get_usage` calls in 15 minutes from app
restarts, manual refreshes and probes, on top of the interactive Claude Code
session) the CLI started answering:

```json
{"subscription_type":"team","rate_limits_available":true,"rate_limits":null,"behaviors":null}
```

The CLI's own code (`get_usage` handler) shows why: when its
`GET /api/oauth/usage` call fails, e.g. with HTTP 429, it records a retry hold
(`heldUntilMs`) and reports `status: "unavailable"`, which `get_usage` turns into
`rate_limits: null`. While the hold lasts the CLI answers in ~30 ms without
contacting the server. The debug log (`--debug-file`) only shows
`fetchUtilization: GET /api/oauth/usage (attempt 1)`, no status code.

Consequences for the app:

* `rate_limits_available: true` + `rate_limits: null` → `TemporarilyUnavailable`
  (not a protocol error); next attempt after at least **5 minutes**, growing
  exponentially to 15 minutes.
* Manual refreshes are limited to one per 20 s, and a click only refreshes
  data older than 60 s.
* The limit appears to be per account and shared with Claude Code itself, so
  very short refresh intervals (15/30 s) can make *Claude Code's own* `/usage`
  temporarily unavailable too. The default stays at 60 s, which ran without
  throttling during normal operation.

## Limitations

* `get_usage` is labelled **experimental** by Claude Code; the shape may change.
  All parsing lives in `src/usage/parser.rs`, with the `limits[]` array as a
  fallback, so a change only affects the provider.
* Only meaningful for **claude.ai subscription** logins (Pro/Max/Team/Enterprise).
  API-key, Bedrock and Vertex users get `rate_limits_available: false`; the app
  then shows *Usage unavailable – plan limits do not apply to this login*.
* Values are account-wide server values (they include usage from other machines
  and from claude.ai), which is what the user wants to see.
* Each refresh starts a short-lived Claude Code process (~0.5 s, transient RAM of
  the Bun runtime). The default interval is 60 s and errors back off
  exponentially up to 15 minutes.
* If Claude Code is logged out, its login expired, or the network is down, the
  CLI returns an error and the app keeps showing the last value **marked as
  cached** with its age.

## Fallback behaviour

* CLI not found → widget shows `Claude --`, tooltip *Claude Code CLI not found*;
  retried with back-off; `claude_path` can be set in `config.toml`.
* Unknown option → one retry with minimal flags; the choice is remembered.
* Unsupported request (CLI too old) → *Update Claude Code*.
* Any failure → last good snapshot (from memory or `cache.json`) shown dimmed,
  with "cached – updated N min ago".
* No data at all → `Claude --` / *Usage unavailable*. No value is ever invented.
