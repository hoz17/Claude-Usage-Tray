# Validation report

Run on the development machine on **2026-12-01**: Windows 10 Pro 22H2 (19045),
1920×1080 primary at 100 % + 1200×1920 portrait secondary (no taskbar there),
taskbar at the bottom, dark theme, Claude Code 2.1.333 logged in (Team plan).
Build: Rust 1.100.1, `stable-x86_64-pc-windows-gnu`.

Simulated input was used for clicks/keys (`SendInput`), window state was read
with `EnumWindows`/`GetWindowLongW`, and screenshots were taken of the taskbar.

## Build

| Step | Result |
|---|---|
| `cargo check --all-targets` | ok, 0 warnings |
| `cargo test` | **96 passed** (80 unit, 4 positioning matrix, 12 parser) |
| `cargo clippy --all-targets -- -D warnings` | ok |
| `cargo build --release` | ok, `ClaudeUsageTray.exe` 908 KB |
| `scripts\build-release.ps1` | ok, `dist\` produced |
| Install prompt (double-click `dist\ClaudeUsageTray.exe`) → Yes | ok: both exes in `%LOCALAPPDATA%\Programs\ClaudeUsageTray`, 2 Start Menu shortcuts, Settings → Apps entry, **no** Run entry, installed copy started |
| Same build started again from `dist\` | ok: no prompt, pings the running instance, exits in ~40 ms |
| Different build started from `dist\` | ok: "update" prompt; running copy closed, replaced, restarted |
| Interactive uninstall (installed uninstaller), keep data | ok: everything removed incl. its own folder (0.3 s after exit, also when the last message stays open), data kept |
| `--install --quiet` with only the main exe present | ok: registers `ClaudeUsageTray.exe --uninstall` |
| `--uninstall --quiet --remove-data` while the app runs | ok: app stopped, everything incl. data removed |

## Checklist

| Item | Result | Evidence |
|---|---|---|
| No console window | ✅ | GUI subsystem; process owns only `ClaudeUsageTray.*` windows + IME |
| System Tray icon | ✅ | icon added; `Shell_NotifyIconGetRect` finds it (in overflow after Windows hides new icons, standard Win10 behaviour) |
| Right click tray / widget | ✅ | menu opens in ~70 ms with the specified items; Esc closes it |
| Taskbar widget appears | ✅ | screenshot: `5H 12% \| W 34%` |
| Immediately left of System Tray | ✅ | widget `right = TrayNotifyWnd.left − 2 px` (1615 vs 1617), follows the tray when it grows/shrinks |
| Does not cover System Tray | ✅ | rectangles never intersect (also unit-tested for all edges/DPIs) |
| Not in Alt+Tab, no taskbar button | ✅ | `WS_EX_TOOLWINDOW` + no owner; full-taskbar screenshot shows no button |
| No focus stealing | ✅ | foreground window unchanged after clicking the widget; after the context menu the previous window gets focus back |
| Transparent / blends into taskbar | ✅ | per-pixel alpha, taskbar acrylic visible through it; subtle hover highlight |
| Accurate usage | ✅ | values identical to the CLI `get_usage` reply (12 % / 34 %) |
| 5-hour / weekly / reset times | ✅ | popup: "resets in 3h 8m (13:09)" = `2026-12-01T06:09:59Z` in UTC+7 |
| Refresh | ✅ | scheduled every 60 s, manual via menu/click/second instance, ~420–590 ms each |
| Settings | ✅ | dialog opens, Save writes `config.toml` and applies immediately |
| Startup option | ✅ | enable → HKCU Run value `"…\ClaudeUsageTray.exe" --autostart`; disable → value removed |
| Single instance | ✅ | second launch exits with code 0 and makes the first one refresh |
| Explorer restart recovery | ✅ | `explorer.exe` killed: same app PID survives, new `Shell_TrayWnd` found, `TaskbarCreated` → tray icon re-added, widget re-anchored |
| Full-screen apps | ✅ | borderless full-screen window → widget hidden ("taskbar not topmost"), restored after closing |
| Error handling | ✅ | fake CLI "not logged in" → cached values dimmed + reason in popup, back-off 120 s; hanging CLI → killed after 5 s including child processes |
| Idle cost | ✅ | 16 ms CPU per 60 s (0.026 % of one core), 9 MB working set, 1.7 MB private, 2 threads, no handle growth |
| DPI scaling | ⚠️ unit-tested only | 100/125/150/175/200 % placement matrix passes; changing the system scale was not done on this machine |
| Multi-monitor | ⚠️ partial | 2 monitors present; widget only on the taskbar monitor; 3-monitor and negative-coordinate layouts unit-tested |
| Taskbar top/left/right | ⚠️ unit-tested only | the user's taskbar was not moved |
| Windows 11 | ❌ not tested | no Windows 11 machine available (see taskbar-integration.md) |
| Live theme switch | ⚠️ not live-tested | dark palette verified; light palette code path not switched live to avoid changing system settings |
| `rate_limits: null` | ✅ handled | classified as `temporarily_unavailable`, cached values dimmed with the reason, retry after ≥ 5 min. Note: the original "test burst throttling" was really the helper's `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` blocking the request (fixed 2026-12-02, see claude-code-usage-research.md) |
