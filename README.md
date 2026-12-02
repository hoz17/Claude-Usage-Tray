# Claude Usage Tray

A tiny native Windows background app (Rust + Win32) that shows your **Claude Code
plan usage** – the 5-hour and weekly limits – directly on the taskbar, right next
to the system tray.

```
 Taskbar
 ... ────────────── [ 5H 72%  |  W 58% ][ ^  45  WiFi  🔊  🔋  12:30 ]
                      └─ Claude Usage ─┘ └──────── System Tray ───────┘
```

```
System Tray / notification area
      ↑
Claude Usage Widget   (immediately to its left; above it on vertical taskbars)
```

No main window, no Electron, no browser engine, no Explorer injection. One small
executable, near-zero idle CPU.

## Requirements

* Windows 10 or Windows 11 (x64)
* [Claude Code](https://claude.com/claude-code) installed and **logged in with a
  claude.ai subscription** (Pro, Max, Team or Enterprise). Plan limits do not
  exist for API-key / Bedrock / Vertex logins; the widget then says so.

## Installation

A release consists of two files:

| File | Purpose |
|---|---|
| `ClaudeUsageTray.exe` | the app, with the installer built in |
| `ClaudeUsageTray-Uninstall.exe` | the uninstaller |

**Double-click `ClaudeUsageTray.exe`.** When it is not running from its install
folder it asks:

* **Yes**: install for your Windows account and start it
* **No**: just run this copy (portable)
* **Cancel**: exit

Installing copies both files to `%LOCALAPPDATA%\Programs\ClaudeUsageTray`,
creates `%APPDATA%\ClaudeUsageTray`, adds Start Menu shortcuts ("Claude Usage
Tray", "Uninstall Claude Usage Tray") and an entry in **Settings → Apps**. No
administrator rights are needed, and "Run at Windows startup" stays **off**.
If a different version is already installed, the same double-click offers to
update it (the running copy is closed cleanly and replaced).

Command line (for scripts):

```text
ClaudeUsageTray.exe --install [--quiet] [--no-start]   install / update without asking
ClaudeUsageTray.exe --portable                         run without the install offer
ClaudeUsageTray.exe --exit                             ask a running instance to quit
```

Developer builds in `target\debug` / `target\release` never show the install offer.

## Usage

| Where | Action | Result |
|---|---|---|
| Widget | hover | detail card (usage, remaining, reset times, last update) |
| Widget | left click | pin the detail card (and refresh if data is older than 60 s) |
| Widget | right click | context menu |
| Detail card | click | refresh now |
| Tray icon | left click | detail card |
| Tray icon | double click | refresh now |
| Tray icon | right click | context menu |

Context menu:

```
Claude Usage Tray
5-Hour: 72%
Weekly: 58%
─────────────
Refresh
Settings…
Run at Windows startup ✓
Show Taskbar Widget ✓
─────────────
Open Claude Code
Open Config Folder
Open Logs Folder
About
─────────────
Exit
```

Colours: normal values use the taskbar text colour, ≥ 75 % turns amber, ≥ 90 %
red (configurable). Dimmed values mean the data is **cached** (startup, or the
last refresh failed); the detail card says how old it is. Values are never
invented: missing data is shown as `--`.

The tray icon shows two tiny meters (5-hour left, weekly right). Windows may
put it in the overflow flyout (`^`); drag it onto the taskbar to keep it visible.

`ClaudeUsageTray.exe --exit` asks a running instance to quit cleanly.

## Configuration

`%APPDATA%\ClaudeUsageTray\config.toml` (created on first run; also editable via
**Settings…**):

```toml
run_at_startup = false
show_taskbar_widget = true
refresh_interval_seconds = 60      # 15, 30, 60, 300, 600 in Settings (15..3600 allowed)
show_five_hour = true
show_weekly = true
widget_layout = "auto"             # "auto" | "single_line" | "two_lines"
warning_percent = 75.0
critical_percent = 90.0
cli_timeout_seconds = 30
debug_logging = false
# claude_path = 'C:\Users\you\.local\bin\claude.exe'   # optional
# notification_area_fallback_dip = 320                  # only if the tray area cannot be detected
```

Edit the file while the app is closed (or use Settings while it runs).

## Claude Code requirement – how the data is obtained

The app asks the Claude Code CLI itself, using the CLI's stream-json control
protocol (`get_usage` request – the same data `/usage` shows):

```
claude -p --input-format stream-json --output-format stream-json --verbose
       --no-session-persistence --strict-mcp-config --tools "" --safe-mode
       --disable-slash-commands
```

* hidden process (no console window), killed after `cli_timeout_seconds`
* no prompt is sent → **no model call, no tokens used**
* Claude Code uses its own login; **this app never reads or stores credentials**
* failures back off exponentially (up to 15 minutes); Refresh retries at once
  (at most once per 20 s)
* the helper runs with `DISABLE_TELEMETRY=1` and `DISABLE_AUTOUPDATER=1`; an
  inherited `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` is removed for it,
  because that mode makes Claude Code skip the usage request entirely
* if Claude's usage endpoint is rate limiting or unreachable, the app keeps
  showing the last values as cached and retries after at least 5 minutes.
  60 s is a safe interval.

Details and measurements: [docs/claude-code-usage-research.md](docs/claude-code-usage-research.md).

## Taskbar widget

The widget is a borderless, transparent, non-activating, topmost tool window
placed over the taskbar immediately before the notification area (`TrayNotifyWnd`).
It has no taskbar button, is not in Alt+Tab, never takes focus, follows the
taskbar on any edge, DPI, monitor or Explorer restart, and hides itself while a
full-screen app is active or an auto-hide taskbar is slid away.
See [docs/taskbar-integration.md](docs/taskbar-integration.md).

## Startup

"Run at Windows startup" (tray menu or Settings) writes
`HKCU\Software\Microsoft\Windows\CurrentVersion\Run\ClaudeUsageTray`. Off by
default. Disabling removes the value. If you disable the entry in Task Manager,
the app shows it as off.

## Troubleshooting

See [docs/troubleshooting.md](docs/troubleshooting.md). Logs:
`%APPDATA%\ClaudeUsageTray\logs\app.log` (tray menu → *Open Logs Folder*).

## Build from source

Requires Rust stable, MSVC or GNU toolchain. The GNU toolchain needs nothing
else (no Visual Studio Build Tools):

```powershell
rustup-init.exe -y --default-host x86_64-pc-windows-gnu --profile minimal -c clippy
```

```powershell
.\scripts\build-release.ps1          # check, test, clippy, release build, pack dist\
# or manually
cargo test
cargo build --release                # target\release\ClaudeUsageTray.exe
                                     # target\release\ClaudeUsageTray-Uninstall.exe
```

Every release build produces both executables; `build-release.ps1` copies them
(plus this README) to `dist\`, first closing a copy that is running from `dist\`.

Architecture: [docs/architecture.md](docs/architecture.md). Test results:
[docs/validation.md](docs/validation.md).

## Uninstall

Any of:

* **Settings → Apps → Claude Usage Tray → Uninstall**
* Start Menu → **Uninstall Claude Usage Tray**
* `ClaudeUsageTray-Uninstall.exe` (or `ClaudeUsageTray.exe --uninstall`)

It asks for confirmation, then whether to also delete your settings, cache and
logs (default: keep them). It stops the app, removes the startup entry, the
Start Menu shortcuts, the Settings → Apps entry and the program folder.

```text
ClaudeUsageTray-Uninstall.exe --quiet                 no dialogs, keep settings
ClaudeUsageTray-Uninstall.exe --quiet --remove-data   no dialogs, delete everything
```

## License

[MIT](LICENSE)
