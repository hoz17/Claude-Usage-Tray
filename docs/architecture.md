# Architecture

```
main.rs ──► single instance (named mutex) ──► logging ──► app::run
                                                           │
             ┌─────────────────────────────────────────────┤ UI thread (Win32 message loop)
             │                                             │
             ├── tray/          TrayIcon (Shell_NotifyIconW), generated icon, context menu
             ├── taskbar/       TaskbarWidget
             │     ├── discovery.rs    find Shell_TrayWnd / TrayNotifyWnd / monitor / DPI
             │     ├── geometry.rs     Rect, Edge, edge detection, auto-hide test      (pure)
             │     ├── positioning.rs  widget & popup rectangles                       (pure)
             │     ├── monitor.rs      monitor info / DPI
             │     ├── events.rs       out-of-context WinEvent hooks
             │     └── window.rs       layered overlay window + GDI alpha rendering
             ├── ui/            format.rs (all text, pure) · popup.rs (detail popup) · settings.rs
             ├── config/        config.toml load/save/defaults/normalisation
             ├── cache/         cache.json (last good snapshot)
             ├── startup/       HKCU\...\Run entry
             └── usage/service.rs ──channel──► worker thread
                                                  │
                                                  ▼
                                          usage/provider.rs  trait UsageProvider
                                                  │
                                                  └── usage/claude_code.rs  ClaudeCodeProvider
                                                         ├── locate.rs   find claude.exe / claude.cmd
                                                         ├── process.rs  hidden process, timeout, job object
                                                         └── parser.rs   control_response JSON → UsageSnapshot
```

## Threads

| Thread | Work |
|---|---|
| UI thread | all windows, tray, timers, WinEvent callbacks, rendering, config/cache I/O (tiny files) |
| usage worker | runs the provider (spawns `claude`, waits up to the timeout); posts the result back with `PostMessageW(WM_APP_USAGE, Box<WorkerEvent>)` |
| 2 short-lived pipe readers per fetch | drain the child's stdout/stderr so the child can never block on a full pipe |

The UI never blocks on Claude Code. There is no async runtime: the provider is
synchronous and runs on its own thread, which keeps the binary small and RAM low.

> **Deviation from the requested `async fn fetch_usage`**: an async trait would
> force an executor (tokio/smol) into a process that does one blocking job per
> minute. A plain `fn fetch_usage(&self) -> Result<UsageSnapshot, UsageError>`
> executed on a dedicated worker thread gives the same non-blocking UI with
> fewer dependencies. Swapping in an async provider later only touches
> `usage/service.rs`.

## Data flow

```
SetTimer(refresh) ─► App::request_fetch ─► UsageService::fetch ─► worker
                                                                     │ provider.fetch_usage()
WM_APP_USAGE ◄──────────────────────────────────────────────────────┘
   │
   ├─ Ok(snapshot)  → UsageState.apply_success → cache.json → schedule(interval)
   └─ Err(error)    → UsageState.apply_error   → schedule(backoff(interval, failures))
   │
   └─ refresh_views(): ui::format builds WidgetModel / tooltip / popup rows
                       → TrayIcon::update, WidgetWindow::show (re-render only if changed)
```

`UsageState` (in `models/usage.rs`) holds the last good snapshot, whether it came
from the disk cache, the last error and timestamps. `UsageState::freshness`
decides between *live*, *stale* (last attempt failed or data too old) and
*cached* (loaded from disk, nothing fetched yet). Formatting dims stale/cached
values and the tooltip/popup say so explicitly.

## Models

```rust
pub struct UsageWindow   { used_percent: f32, remaining_percent: f32, reset_at: Option<DateTime<Utc>> }
pub struct UsageSnapshot { five_hour: Option<UsageWindow>, weekly: Option<UsageWindow>,
                           scoped: Vec<ScopedWindow>, subscription_type: Option<String>,
                           fetched_at: DateTime<Utc>, source: String }
```

`five_hour`/`weekly` are `Option` because the source may legitimately omit
either window; the UI then shows `--` for that window instead of a number.

## Win32 re-entrancy rules

All mutable state lives in one `App` inside a `thread_local! RefCell`. Window
procedures call `app::dispatch`, which uses `try_borrow_mut`:

* Messages that Windows sends synchronously while the app is already inside a
  handler (`WM_WINDOWPOSCHANGING`, `WM_NCCREATE`, `WM_DPICHANGED` during a
  `SetWindowPos`, broadcast `WM_SETTINGCHANGE` during a cross-process call …) find
  the cell busy. They get default handling, and the important ones are
  re-posted as `WM_APP_REFRESH_ENV` so nothing is lost.
* Anything that runs a modal message loop (`TrackPopupMenu`, `MessageBoxW`) is
  returned from the handler as an `Effect` and executed **after** the borrow is
  released.
* WinEvent callbacks never touch `App`; they only `PostMessageW` to the main
  window.

## Windows

| Window | Class | Visible | Purpose |
|---|---|---|---|
| main | `ClaudeUsageTray.Main` | never | tray callbacks, timers, `TaskbarCreated`, display/setting broadcasts, worker results, single-instance pings |
| widget | `ClaudeUsageTray.Widget` | on taskbar | layered, tool, no-activate, topmost overlay |
| popup | `ClaudeUsageTray.Popup` | on hover / click | small detail card, no-activate |
| settings | `ClaudeUsageTray.Settings` | on demand | small dialog built from standard controls |

## Executables and installer

| Binary | Source | Role |
|---|---|---|
| `ClaudeUsageTray.exe` | `src/main.rs` | the app; outside its install folder it offers to install/update itself (`installer::offer_install_if_needed`), `--install`, `--uninstall`, `--portable`, `--exit` |
| `ClaudeUsageTray-Uninstall.exe` | `src/uninstall_main.rs` | thin wrapper around `installer::run_uninstaller` |

`src/installer.rs` (pure layout/decision logic is unit tested) installs per
user: files in `%LOCALAPPDATA%\Programs\ClaudeUsageTray`, `.lnk` shortcuts via
the shell's `IShellLinkW` COM object (`src/win/shortcut.rs`, hand-declared
vtables because windows-sys has no COM wrappers), and an "Apps & features"
entry under `HKCU\...\Uninstall\ClaudeUsageTray`. A running instance is closed
with the `--exit` message before files are replaced. When the uninstaller runs
from inside the install folder it deletes everything it can, then, as its very
last step, starts a hidden `cmd.exe` loop that removes the folder as soon as
the uninstaller has exited.

## Other mechanisms

| Mechanism | Where | Why |
|---|---|---|
| `WH_MOUSE_LL` hook, only while the popup is pinned | `app.rs` (`sync_mouse_hook`) | close the pinned popup on any outside click without ever activating it |
| Focus hand-back after the context menu | `app.rs` (`show_context_menu`) | `TrackPopupMenu` needs our window in the foreground; the user's window gets it back |
| `ClaudeUsageTray.exe --exit` | `main.rs`, `single_instance.rs` | install/uninstall stop the app cleanly (no stale tray icon) |
| `localtime.rs` | local UTC offset via `GetTimeZoneInformation` | avoids chrono's `clock` feature, whose `windows-link`/raw-dylib dependency needs `dlltool` on the GNU toolchain |

## Timers (main window)

| Timer | Period | Purpose |
|---|---|---|
| refresh | config interval / back-off | next usage fetch (one-shot, re-armed) |
| reposition | 60–400 ms one-shot | debounce taskbar/display events |
| watchdog | 2 s | taskbar alive? geometry changed? z-order still above taskbar? |
| ui tick | 30 s | relative times ("updated 3 min ago", "resets in 2h") and staleness dimming |
| popup hide | 350 ms one-shot | hover popup grace period |
| tray retry | 3 s while failing | re-add tray icon when Explorer is not ready |

No timer redraws anything unless the computed model, geometry, theme or DPI
actually changed.

## Files

```
%APPDATA%\ClaudeUsageTray\config.toml
%APPDATA%\ClaudeUsageTray\cache.json
%APPDATA%\ClaudeUsageTray\logs\app.log   (rotated to app.log.1 at 1 MiB)
```

## Extending

* **Another usage source** (e.g. a status-line bridge): implement
  `UsageProvider` and pass it to `UsageService::start`. The UI is unchanged.
* **Per-monitor widgets**: `taskbar::discovery::discover_secondary_taskbars()` already
  enumerates `Shell_SecondaryTrayWnd`; create one `WidgetWindow` per entry.
