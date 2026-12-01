# Taskbar integration

How the widget is placed immediately to the left of (or above, for vertical
taskbars) the Windows notification area, using only public Win32 APIs and no
code inside `explorer.exe`.

## Observed taskbar hierarchy (Windows 10 22H2, this machine)

Captured with a per-monitor-DPI-aware probe (`EnumChildWindows` +
`GetWindowRect`), taskbar at the bottom, 100 % scaling:

```
Shell_TrayWnd                      (0,1040)-(1920,1080) 1920x40  topmost
  Start                            (0,1040)-(48,1080)
  TrayDummySearchControl           hidden
  ReBarWindow32                    (46,1040)-(1617,1080)
    MSTaskSwWClass                 (48,1040)-(1617,1080)
      MSTaskListWClass             (48,1040)-(1617,1080)
  TrayNotifyWnd                    (1617,1040)-(1920,1080) 303x40   <- notification area
    Button                         (1617,1040)-(1641,1080)  "^" chevron
    SysPager/ToolbarWindow32       (1641,1040)-(1761,1080)  notification icons
    TrayInputIndicatorWClass       (1761,1040)-(1797,1080)
    TrayClockWClass                (1797,1040)-(1867,1080)
    TrayButton                     (1867,1040)-(1915,1080)  action center
    TrayShowDesktopButtonWClass    (1915,1040)-(1920,1080)
ABM_GETTASKBARPOS edge=3 (ABE_BOTTOM) rc=(0,1040)-(1920,1080)
Monitor 1 (0,0)-(1920,1080) work (0,0)-(1920,1040) primary dpi=96
Monitor 2 (-1200,-634)-(0,1286) portrait, no taskbar (Shell_SecondaryTrayWnd absent)
```

`TrayNotifyWnd`'s left edge is exactly the left edge of the `^` chevron, i.e.
the start of the system tray. This is the anchor.

## Finding the taskbar and the notification area

| Step | API | Notes |
|---|---|---|
| primary taskbar | `FindWindowW("Shell_TrayWnd")` | only the primary taskbar hosts the notification area |
| notification area | `FindWindowExW(taskbar, "TrayNotifyWnd")` + `GetWindowRect` | validated: visible, non-empty, inside the taskbar rect, not covering the whole taskbar |
| secondary taskbars | `FindWindowExW(NULL, prev, "Shell_SecondaryTrayWnd")` | enumerated for logging / future use; no tray icons live there |
| monitor | `MonitorFromWindow(taskbar)` + `GetMonitorInfoW` | monitor and work area |
| DPI | `GetDpiForMonitor(MDT_EFFECTIVE_DPI)` | per monitor |
| edge | taskbar rect vs monitor rect (pure function `detect_edge`), cross-checked once per taskbar instance with `SHAppBarMessage(ABM_GETTASKBARPOS)` | rect math does not send messages to Explorer, so a hung Explorer cannot hang the app |
| topmost / visible | `GetWindowLongW(GWL_EXSTYLE) & WS_EX_TOPMOST`, `IsWindowVisible` | Explorer drops the taskbar's topmost bit while a full-screen app owns its monitor |

All of these read window-manager state; none of them inject code or send
messages into Explorer, except the single `ABM_GETTASKBARPOS` cross-check.

## Computing the widget rectangle

Pure function `taskbar::positioning::widget_rect` (unit tested):

* **Bottom/Top taskbar:** `right = notify.left − gap`, `left = right − width`,
  `top/bottom = visible taskbar band` (the widget has the full taskbar height,
  like a taskbar button, so its hover highlight looks native and the text is
  vertically centred on the tray icons). If `left` would cross the taskbar's
  start, the widget is hidden instead of overlapping the Start button.
* **Left/Right taskbar:** `bottom = notify.top − gap`, `top = bottom − height`,
  full taskbar width, text stacked on two lines.
* `gap` is 2 DIP scaled by the monitor DPI. Width comes from measuring the text
  with the system message font (`SystemParametersInfoForDpi(SPI_GETNONCLIENTMETRICS)`)
  at the monitor DPI. Nothing is hard-coded in pixels.

If `TrayNotifyWnd` cannot be found or fails validation, the widget is hidden
(and the reason logged) unless the user sets `notification_area_fallback_dip`
in `config.toml`, which anchors the widget that many DIPs from the trailing
edge of the taskbar.

## Window type

`CreateWindowExW` with:

| Style | Purpose |
|---|---|
| `WS_POPUP` | no caption, no border, no system menu |
| `WS_EX_TOOLWINDOW` | no taskbar button, not in Alt+Tab |
| `WS_EX_NOACTIVATE` + `WM_MOUSEACTIVATE → MA_NOACTIVATE` | clicking never takes focus from the user's app |
| `WS_EX_LAYERED` + `UpdateLayeredWindow(ULW_ALPHA)` | per-pixel alpha: transparent background, anti-aliased text, no window chrome or shadow |
| `WS_EX_TOPMOST` | the taskbar itself is topmost; the widget must be in the same band |

The background pixels have alpha 1/255 – visually transparent, but still
hit-testable (pixels with alpha 0 are click-through in layered windows), so
hover and clicks work over the whole widget.

Rendering is plain GDI: text is drawn white-on-black into a 32-bit DIB with
grayscale anti-aliasing, converted to coverage, and composited in the wanted
colour with premultiplied alpha. ClearType is not used because it cannot be
blended onto an unknown (translucent) taskbar background.

## Z-order

A topmost window can still end up below the taskbar when the user clicks the
taskbar (Explorer re-asserts its own topmost position). The app handles this
with an out-of-context WinEvent hook (`SetWinEventHook(EVENT_SYSTEM_FOREGROUND,
WINEVENT_OUTOFCONTEXT)`): no DLL is loaded into any other process; callbacks run
on the app's own thread. On each foreground change, and on a 2-second watchdog,
the app walks `GetWindow(GW_HWNDPREV)` from the widget and re-raises it
(`SetWindowPos(HWND_TOPMOST, SWP_NOACTIVATE|SWP_NOMOVE|SWP_NOSIZE)`) only if the
taskbar is above it.

## Full-screen apps and auto-hide

* If the taskbar loses `WS_EX_TOPMOST` (Explorer's full-screen detection) or the
  foreground window covers the whole taskbar monitor, the widget hides, so it
  never floats over games or videos. Verified: with a borderless full-screen
  window in the foreground Explorer removed the taskbar's topmost bit and the
  widget hid; it came back when the window closed.
* With auto-hide, Explorer slides the taskbar off-screen. When less than half of
  the taskbar thickness is visible on its monitor, the widget hides; it comes
  back when the taskbar slides in (location-change events).

## Change detection

| Change | Signal |
|---|---|
| taskbar moved/resized, tray width changed (icons added/removed, clock format) | `EVENT_OBJECT_LOCATIONCHANGE` hook filtered to Explorer's PID and the two watched HWNDs, debounced 60 ms |
| resolution / monitor connect / disconnect | `WM_DISPLAYCHANGE` (debounced 400 ms; Explorer re-lays out afterwards) |
| work area / taskbar settings / theme | `WM_SETTINGCHANGE` (`ImmersiveColorSet` → theme refresh) |
| DPI / scaling change | `WM_DPICHANGED` on the widget (per-monitor-v2 manifest) → re-measure and re-render |
| Explorer restart | `RegisterWindowMessageW("TaskbarCreated")` broadcast → tray icon re-added, taskbar re-discovered, hooks re-installed |
| anything missed | 2 s watchdog: cheap geometry comparison; nothing is redrawn unless something changed |

While Explorer is gone (between crash and restart) the taskbar HWND is invalid:
the watchdog hides the widget and keeps looking; the tray icon is re-added when
`TaskbarCreated` arrives (and retried on a timer if `Shell_NotifyIconW` fails).

## DPI

The executable embeds an application manifest declaring
`PerMonitorV2` DPI awareness (via the `embed-manifest` build dependency), and
the process also calls `SetProcessDpiAwarenessContext` as a fallback. All
coordinates are physical pixels. Fonts, padding and the gap are scaled with the
DPI of the taskbar's monitor; a DPI change re-creates fonts and re-renders, so
text is never bitmap-stretched.

## Multi-monitor

Only the primary taskbar has a notification area, so exactly one widget exists,
on the monitor of `Shell_TrayWnd`. If the user moves the primary taskbar (by
changing the primary display), the next location/display event re-anchors the
widget there. `discover_secondary_taskbars()` already enumerates
`Shell_SecondaryTrayWnd` windows so per-monitor widgets could be added later
without touching the positioning code.

## Windows 10 vs Windows 11

* **Windows 10** (verified on this machine): hierarchy above; taskbar can be on
  any edge; `TrayNotifyWnd` is a real window with the exact tray bounds.
* **Windows 11**: the taskbar is XAML-rendered inside
  `Windows.UI.Composition.DesktopWindowContentBridge`, docked bottom only (top
  via unsupported tweaks). `Shell_TrayWnd` and `TrayNotifyWnd` still exist for
  compatibility. **This could not be verified here (no Windows 11 machine)**;
  the validation rules (visible, non-empty, inside the taskbar) protect against
  bogus rects, and `notification_area_fallback_dip` is the manual escape hatch.
  A UI Automation based locator would be the next step if needed; it was not
  added because the element names it relies on are undocumented.

## Interaction without taking focus

* Clicking the widget never activates it (`WS_EX_NOACTIVATE` + `MA_NOACTIVATE`).
* The detail popup is also non-activating. While it is *pinned* (opened by a
  click) a `WH_MOUSE_LL` low-level hook is installed so that a click anywhere
  else closes it, like a native flyout. Low-level hooks are public API, run on
  the app's own thread and inject nothing; the hook only posts a message and is
  removed as soon as the popup closes.
* The context menu needs our window in the foreground (Win32 requirement for
  `TrackPopupMenu`); the previously active window gets the focus back when the
  menu closes, unless the chosen command opens a window.

## Tray icon placement

Windows 10 moves newly added notification icons into the overflow flyout (`^`)
after a short while, and apps cannot force them onto the taskbar. Drag the
icon from the flyout onto the taskbar once; Windows remembers it. The widget
is unaffected either way.

## Limitations of the public Win32 approach

* **No space is reserved on the taskbar.** Reserving space would mean resizing
  Explorer's child windows (`ReBarWindow32`), i.e. modifying the taskbar, which is
  out of scope. If the taskbar is so full that task buttons reach the tray, the
  widget overlays the last task button.
* Individual tray icons are not windows on Windows 10/11 (`ToolbarWindow32`
  buttons / XAML), so the boundary used is the whole notification area, which
  is exactly what the widget needs.
* Z-order is restored reactively (events + watchdog), so after clicking the
  taskbar the widget can momentarily disappear behind it.
