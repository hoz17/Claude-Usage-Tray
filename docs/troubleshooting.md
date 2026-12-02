# Troubleshooting

Log file: `%APPDATA%\ClaudeUsageTray\logs\app.log` (tray menu → *Open Logs
Folder*). Set `debug_logging = true` in `config.toml` for more detail. The log
never contains tokens, API keys or e-mail addresses.

## The widget shows `Claude --`

The app has no usage data. Hover the widget to see why, or check the log for
`Usage refresh failed`:

| Message | Fix |
|---|---|
| Claude Code CLI not found | Install Claude Code, or set `claude_path` in `config.toml` to the full path of `claude.exe` / `claude.cmd`. |
| Claude Code is not logged in | Run `claude` in a terminal and use `/login`. |
| Plan limits are not available for this login | You are using an API key / Bedrock / Vertex. Plan limits only exist for claude.ai subscriptions. |
| This Claude Code version cannot report usage | Update Claude Code (`claude update`). |
| did not answer within N s | Slow machine or network: raise `cli_timeout_seconds`. |
| usage service is temporarily unavailable | Claude Code could not read the usage endpoint: rate limiting, offline, or Claude Code runs in essential-traffic mode. **Permanently** unavailable on version 0.1.0 and earlier: update the app (those builds set `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC`, which blocks the request). If `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` is set in the `env` block of `~/.claude/settings.json` (or managed settings), Claude Code applies it itself and the app cannot undo that. The app waits at least 5 minutes before retrying. |

## Values are dimmed

The numbers are cached: the last refresh failed (see above) or the app just
started. The detail card shows "Showing data from HH:MM (N min ago)".

## `5H --` but weekly shows a number

The 5-hour window has reset since the last refresh; the old number is no longer
valid, so it is not shown. It updates on the next refresh.

## The widget is not visible

Check the log for `Taskbar widget hidden:`:

| Reason | Meaning |
|---|---|
| disabled in settings | Tray menu → *Show Taskbar Widget*. |
| taskbar auto-hidden | The auto-hide taskbar is slid away; it reappears with the taskbar. |
| full-screen application … | A full-screen app is active on the taskbar's monitor. |
| notification area not found | `TrayNotifyWnd` could not be located (possible on some Windows 11 builds or shell replacements). Set `notification_area_fallback_dip` (e.g. `320`) to anchor the widget that many DIPs from the taskbar's end. |
| not enough room on the taskbar | The taskbar is too short; use `widget_layout = "two_lines"` or show only one window. |

## The widget covers my last taskbar button

The public Win32 API offers no way to reserve taskbar space without modifying
Explorer's own windows, which this app deliberately does not do. Enable
"Combine taskbar buttons", show only one usage value, or use small taskbar
buttons.

## The widget briefly disappears after clicking the taskbar

Explorer raises the taskbar above other topmost windows when it is clicked. The
app re-raises the widget on the next foreground change or within 2 seconds.

## The tray icon is not next to the clock

Windows 10/11 move new notification icons into the overflow flyout (`^`).
Open the flyout and drag the Claude Usage icon onto the taskbar; Windows
remembers the choice. (Apps cannot do this themselves.)

## After restarting Explorer the tray icon is missing

The app re-adds it when Explorer broadcasts `TaskbarCreated` and retries every
3 seconds otherwise. If it stays missing, check the log for `Tray icon could not
be added`.

## A second copy does not start

By design: only one instance runs. Starting it again refreshes the running copy
and shows its detail card.

## Startup entry does not work

Tray menu → *Run at Windows startup* writes
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ClaudeUsageTray`. If you
moved the executable, toggle the option off and on (the app also re-points the
entry automatically on its next start). If Task Manager shows the entry as
"Disabled", enabling it from the app clears that flag.
