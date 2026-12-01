//! Application core: owns all state on the UI thread and dispatches window
//! messages.
//!
//! Re-entrancy rules (see docs/architecture.md):
//! * `App` lives in a thread-local `RefCell`; window procedures use
//!   `try_borrow_mut`. Messages sent synchronously while a handler runs get
//!   default handling (important ones are re-posted).
//! * Modal loops (`TrackPopupMenu`, `MessageBoxW`) run as `Effect`s after
//!   the borrow is released.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::Utc;

use crate::localtime::local_offset;
use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_HOVER, TME_LEAVE, TRACKMOUSEEVENT};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetForegroundWindow, GetMessageW, IsDialogMessageW, KillTimer,
    PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
    SetTimer, SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, MSG, MSGFLT_ALLOW,
    MSLLHOOKSTRUCT, WH_MOUSE_LL, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};

use crate::cache;
use crate::config::{self, Config};
use crate::logging;
use crate::models::UsageState;
use crate::paths::AppPaths;
use crate::startup::{StartupRegistry, StartupState};
use crate::taskbar::discovery::{self, TaskbarInfo};
use crate::taskbar::events::WinEventHooks;
use crate::taskbar::geometry::{self, scale, Edge, Rect};
use crate::taskbar::monitor;
use crate::taskbar::positioning::{self, Anchor, PlacementInput};
use crate::taskbar::window::{self as widget_window, WidgetWindow};
use crate::tray::icon::IconKey;
use crate::tray::menu::{self, MenuModel};
use crate::tray::TrayIcon;
use crate::ui::format::{self, ViewContext};
use crate::ui::popup::{self, DetailPopup, PopupMode};
use crate::ui::settings::{self, SettingsValues, SettingsWindow};
use crate::usage::claude_code::ClaudeCodeProvider;
use crate::usage::locate::{self, LocateEnv};
use crate::usage::service::{backoff_delay, FetchReason, UsageService, WorkerEvent};
use crate::usage::ProviderInfo;
use crate::win::msg::*;
use crate::win::theme::Theme;
use crate::win::{self, dpi, shell, wide};
use crate::{log_debug, log_error, log_info, log_warn};

pub const MAIN_CLASS: &str = "ClaudeUsageTray.Main";

const TIMER_REFRESH: usize = 1;
const TIMER_REPOSITION: usize = 2;
const TIMER_WATCHDOG: usize = 3;
const TIMER_UI_TICK: usize = 4;
const TIMER_POPUP_HIDE: usize = 5;
const TIMER_TRAY_RETRY: usize = 6;

const WATCHDOG_MS: u32 = 2_000;
const UI_TICK_MS: u32 = 30_000;
const TRAY_RETRY_MS: u32 = 3_000;
const HOVER_MS: u32 = 400;
const POPUP_HOVER_GRACE_MS: u32 = 350;
const POPUP_PINNED_TIMEOUT_MS: u32 = 20_000;
const AUTOSTART_DELAY_MS: u32 = 8_000;
const WIDGET_GAP_DIP: i32 = 2;
/// A click refreshes the data if it is older than this.
const CLICK_REFRESH_AGE_S: i64 = 60;
/// Minimum gap between manual refreshes. Claude's usage endpoint rate limits
/// aggressive polling, and the limit is shared with Claude Code itself.
const MANUAL_REFRESH_GAP: Duration = Duration::from_secs(20);
/// Minimum gap between manual refreshes while the usage service is throttling.
const THROTTLED_MANUAL_GAP: Duration = Duration::from_secs(120);
/// Back-off floor when Claude reports the usage service as unavailable.
const THROTTLED_MIN_DELAY: Duration = Duration::from_secs(5 * 60);

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static MAIN_HWND: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    static DIALOG_HWND: Cell<HWND> = const { Cell::new(std::ptr::null_mut()) };
    static TASKBAR_CREATED: Cell<u32> = const { Cell::new(0) };
}

#[derive(Debug, Clone, Copy)]
pub struct LaunchOptions {
    pub autostart: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowKind {
    Main,
    Widget,
    Popup,
    Settings,
}

/// Work that must run after the `App` borrow is released.
enum Effect {
    ContextMenu { x: i32, y: i32 },
    About,
    ErrorBox { title: String, text: String },
    Exit,
}

enum Handled {
    No,
    Yes(LRESULT),
    WithEffect(LRESULT, Effect),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PopupAnchor {
    Widget,
    Cursor,
}

pub struct App {
    hinst: HINSTANCE,
    main_hwnd: HWND,
    paths: AppPaths,
    config: Config,
    startup: StartupRegistry,
    exe_path: PathBuf,
    opts: LaunchOptions,
    tray: TrayIcon,
    widget: WidgetWindow,
    popup: DetailPopup,
    settings: Option<SettingsWindow>,
    hooks: WinEventHooks,
    taskbar: Option<TaskbarInfo>,
    taskbar_log: Option<String>,
    hidden_reason: Option<&'static str>,
    theme: Theme,
    usage: UsageService,
    state: UsageState,
    provider_info: Option<ProviderInfo>,
    last_manual_refresh: Option<Instant>,
    last_error_kind: Option<&'static str>,
    tray_retry_active: bool,
    /// `WH_MOUSE_LL` hook while the popup is pinned (null otherwise).
    mouse_hook: HHOOK,
}

// ---------------------------------------------------------------------------
// Entry point and message loop
// ---------------------------------------------------------------------------

/// Runs the application until Exit. Returns the process exit code.
pub fn run(paths: AppPaths, opts: LaunchOptions) -> i32 {
    let hinst = win::hinstance();
    if !register_classes(hinst) {
        log_error!("RegisterClassExW failed");
        return 1;
    }
    let main_hwnd = create_main_window(hinst);
    if main_hwnd.is_null() {
        log_error!("Could not create the main window");
        return 1;
    }
    MAIN_HWND.with(|c| c.set(main_hwnd));

    let app = match App::new(hinst, main_hwnd, paths, opts) {
        Ok(app) => app,
        Err(e) => {
            log_error!("Initialisation failed: {e}");
            shell::error_box(std::ptr::null_mut(), crate::APP_DISPLAY_NAME, &format!("Initialisation failed:\n{e}"));
            // SAFETY: our window.
            unsafe {
                DestroyWindow(main_hwnd);
            }
            return 1;
        }
    };
    APP.with(|cell| *cell.borrow_mut() = Some(app));
    post(main_hwnd, WM_APP_START, 0, 0);

    let code = message_loop();

    let app = APP.with(|cell| cell.borrow_mut().take());
    if let Some(mut app) = app {
        app.shutdown();
    }
    // SAFETY: our window (App is gone, so its messages get default handling).
    unsafe {
        DestroyWindow(main_hwnd);
    }
    code
}

fn message_loop() -> i32 {
    // SAFETY: standard Win32 message loop with a zeroed MSG.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        loop {
            let r = GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0);
            if r == 0 {
                return msg.wParam as i32;
            }
            if r == -1 {
                log_error!("GetMessageW failed");
                return 1;
            }
            let dialog = DIALOG_HWND.with(|c| c.get());
            if !dialog.is_null() && IsDialogMessageW(dialog, &msg) != 0 {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn register_classes(hinst: HINSTANCE) -> bool {
    let class = wide(MAIN_CLASS);
    // SAFETY: zeroed POD with required fields set.
    let main_ok = unsafe {
        let mut wc: WNDCLASSEXW = std::mem::zeroed();
        wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
        wc.lpfnWndProc = Some(main_proc);
        wc.hInstance = hinst;
        wc.lpszClassName = class.as_ptr();
        RegisterClassExW(&wc) != 0
    };
    main_ok
        && widget_window::register_class(hinst, Some(widget_proc))
        && popup::register_class(hinst, Some(popup_proc))
        && settings::register_class(hinst, Some(settings_proc))
}

fn create_main_window(hinst: HINSTANCE) -> HWND {
    let class = wide(MAIN_CLASS);
    let title = wide(crate::APP_DISPLAY_NAME);
    // SAFETY: registered class. A hidden *top-level* window (not message-only)
    // so that it receives the TaskbarCreated / WM_SETTINGCHANGE broadcasts.
    unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
    }
}

fn post(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool {
    // SAFETY: PostMessageW accepts any window handle.
    unsafe { PostMessageW(hwnd, msg, wp, lp) != 0 }
}

fn set_timer(hwnd: HWND, id: usize, ms: u32) {
    // SAFETY: timer on our own window.
    unsafe {
        SetTimer(hwnd, id, ms.max(10), None);
    }
}

fn kill_timer(hwnd: HWND, id: usize) {
    // SAFETY: timer on our own window.
    unsafe {
        KillTimer(hwnd, id);
    }
}

fn cursor_pos() -> (i32, i32) {
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: valid out-pointer.
    unsafe {
        GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

fn track_mouse(hwnd: HWND, flags: u32, hover_ms: u32) {
    let mut tme = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: flags,
        hwndTrack: hwnd,
        dwHoverTime: hover_ms,
    };
    // SAFETY: valid struct.
    unsafe {
        TrackMouseEvent(&mut tme);
    }
}

/// Low-level mouse hook, installed only while the detail popup is pinned, so
/// that a click anywhere else closes it (like a native flyout) without the
/// popup ever taking the focus. Runs on our thread; it only posts a message.
unsafe extern "system" fn outside_click_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    const WM_LBUTTONDOWN_: usize = 0x0201;
    const WM_RBUTTONDOWN_: usize = 0x0204;
    const WM_MBUTTONDOWN_: usize = 0x0207;
    if code >= 0 && matches!(wp, WM_LBUTTONDOWN_ | WM_RBUTTONDOWN_ | WM_MBUTTONDOWN_) && lp != 0 {
        let info = &*(lp as *const MSLLHOOKSTRUCT);
        let main = MAIN_HWND.with(|c| c.get());
        PostMessageW(
            main,
            WM_APP_OUTSIDE_CLICK,
            info.pt.x as isize as usize,
            info.pt.y as isize,
        );
    }
    CallNextHookEx(std::ptr::null_mut(), code, wp, lp)
}

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    dispatch(WindowKind::Main, hwnd, msg, wp, lp)
}

unsafe extern "system" fn widget_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATE;
    }
    dispatch(WindowKind::Widget, hwnd, msg, wp, lp)
}

unsafe extern "system" fn popup_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE,
        WM_ERASEBKGND => 1,
        _ => dispatch(WindowKind::Popup, hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    dispatch(WindowKind::Settings, hwnd, msg, wp, lp)
}

fn dispatch(kind: WindowKind, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let outcome = APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(|app| app.handle(kind, hwnd, msg, wp, lp)),
        Err(_) => {
            on_busy(hwnd, msg, wp, lp);
            None
        }
    });
    match outcome {
        Some(Handled::Yes(r)) => r,
        Some(Handled::WithEffect(r, effect)) => {
            run_effect(effect);
            r
        }
        // SAFETY: default processing for everything we did not handle.
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// A message arrived while the app was already inside a handler.
fn on_busy(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) {
    let main = MAIN_HWND.with(|c| c.get());
    let taskbar_created = TASKBAR_CREATED.with(|c| c.get());
    match msg {
        // Payload still owned by the message: retry later.
        WM_APP_USAGE => {
            post(hwnd, msg, wp, lp);
        }
        WM_SETTINGCHANGE | WM_DISPLAYCHANGE | WM_DPICHANGED => {
            post(main, WM_APP_REFRESH_ENV, 0, 0);
        }
        m if m != 0 && m == taskbar_created => {
            post(main, m, 0, 0);
        }
        _ => {}
    }
}

fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| cell.try_borrow_mut().ok().and_then(|mut g| g.as_mut().map(f)))
}

fn run_effect(effect: Effect) {
    let main = MAIN_HWND.with(|c| c.get());
    match effect {
        Effect::ContextMenu { x, y } => show_context_menu(x, y),
        Effect::About => {
            if let Some(text) = with_app(|a| a.about_text()) {
                shell::info_box(main, "About Claude Usage Tray", &text);
            }
        }
        Effect::ErrorBox { title, text } => shell::error_box(main, &title, &text),
        // SAFETY: plain call; the loop exits and `run` cleans up.
        Effect::Exit => unsafe { PostQuitMessage(0) },
    }
}

fn show_context_menu(x: i32, y: i32) {
    let Some(model) = with_app(|a| {
        if a.popup.is_visible() && a.popup.mode() == PopupMode::Hover {
            a.hide_popup();
        }
        a.menu_model()
    }) else {
        return;
    };
    let main = MAIN_HWND.with(|c| c.get());
    // The menu needs our window in the foreground (otherwise it does not
    // close when the user clicks elsewhere). Remember who had the focus so
    // it can be given back afterwards.
    // SAFETY: plain calls.
    let previous = unsafe { GetForegroundWindow() };
    let fg_ok = unsafe { SetForegroundWindow(main) } != 0;
    log_debug!("Context menu at ({x}, {y}); SetForegroundWindow={fg_ok}");
    let cmd = menu::track(main, &model, x, y);
    log_debug!("Context menu closed: command={cmd:?}");
    post(main, WM_NULL, 0, 0);
    // Commands that open a window keep the foreground; everything else hands
    // the focus back to the app the user was working in.
    let opens_window = matches!(
        cmd,
        Some(menu::ID_SETTINGS | menu::ID_ABOUT | menu::ID_OPEN_CLAUDE | menu::ID_OPEN_CONFIG | menu::ID_OPEN_LOGS)
    );
    if !opens_window && !previous.is_null() && previous != main && win::is_window(previous) {
        // SAFETY: we are the foreground process right now, so this is allowed.
        unsafe {
            SetForegroundWindow(previous);
        }
    }
    if let Some(cmd) = cmd {
        if let Some(Some(effect)) = with_app(|a| a.on_menu_command(cmd)) {
            run_effect(effect);
        }
    }
}

// ---------------------------------------------------------------------------
// App
// ---------------------------------------------------------------------------

impl App {
    fn new(hinst: HINSTANCE, main_hwnd: HWND, paths: AppPaths, opts: LaunchOptions) -> Result<App, String> {
        let loaded = config::load(&paths.config_file);
        if let Some(e) = &loaded.error {
            log_warn!("config.toml could not be read ({e}); using defaults (copy kept as config.toml.bad)");
        }
        let mut config = loaded.config;
        logging::set_debug(config.debug_logging);

        let exe_path = std::env::current_exe().unwrap_or_default();
        let startup = StartupRegistry::current_user();
        let mut config_dirty = loaded.created;
        match startup.state(&exe_path) {
            Ok(state) => {
                if state == (StartupState::Enabled { matches_exe: false }) {
                    match startup.enable(&exe_path) {
                        Ok(()) => log_info!("Startup entry re-pointed to {}", exe_path.display()),
                        Err(e) => log_warn!("Could not update the startup entry: {e}"),
                    }
                }
                if state == StartupState::DisabledByUser {
                    log_info!("Startup entry exists but is disabled in Task Manager");
                }
                let enabled = state.is_enabled();
                if config.run_at_startup != enabled {
                    log_info!(
                        "run_at_startup in config ({}) differs from the registry ({enabled}); using the registry",
                        config.run_at_startup
                    );
                    config.run_at_startup = enabled;
                    config_dirty = true;
                }
            }
            Err(e) => log_warn!("Could not read the startup registry entry: {e}"),
        }
        if config_dirty {
            if let Err(e) = config::save(&paths.config_file, &config) {
                log_warn!("Could not write config.toml: {e}");
            }
        }

        let cached = match cache::load(&paths.cache_file) {
            Ok(s) => s,
            Err(e) => {
                log_warn!("cache.json ignored: {e}");
                None
            }
        };
        if let Some(s) = &cached {
            log_info!("Loaded cached usage from {}", s.fetched_at.with_timezone(&local_offset()).format("%Y-%m-%d %H:%M:%S"));
        }

        let widget = WidgetWindow::create(hinst).ok_or("could not create the taskbar widget window")?;
        let popup = DetailPopup::create(hinst).ok_or("could not create the detail popup window")?;
        let tray = TrayIcon::new(main_hwnd);
        let hooks = WinEventHooks::new(main_hwnd);
        if !hooks.foreground_installed() {
            log_warn!("SetWinEventHook(EVENT_SYSTEM_FOREGROUND) failed; relying on the watchdog");
        }

        let provider = ClaudeCodeProvider::new(config.claude_path(), config.cli_timeout(), paths.root.clone());
        let main_addr = main_hwnd as isize;
        let usage = UsageService::start(
            Box::new(provider),
            Box::new(move |event: WorkerEvent| {
                let raw = Box::into_raw(Box::new(event));
                // SAFETY: the UI thread takes ownership of the box when it
                // handles WM_APP_USAGE; if posting fails we free it here.
                unsafe {
                    if PostMessageW(main_addr as HWND, WM_APP_USAGE, 0, raw as isize) == 0 {
                        drop(Box::from_raw(raw));
                    }
                }
            }),
        )
        .map_err(|e| format!("could not start the usage worker: {e}"))?;

        let tc_name = wide("TaskbarCreated");
        // SAFETY: NUL-terminated name; the filter call only affects our window.
        let taskbar_created = unsafe {
            let id = RegisterWindowMessageW(tc_name.as_ptr());
            ChangeWindowMessageFilterEx(main_hwnd, id, MSGFLT_ALLOW, std::ptr::null_mut());
            id
        };
        TASKBAR_CREATED.with(|c| c.set(taskbar_created));

        Ok(App {
            hinst,
            main_hwnd,
            paths,
            config,
            startup,
            exe_path,
            opts,
            tray,
            widget,
            popup,
            settings: None,
            hooks,
            taskbar: None,
            taskbar_log: None,
            hidden_reason: None,
            theme: Theme::current(),
            usage,
            state: UsageState::with_cached(cached),
            provider_info: None,
            last_manual_refresh: None,
            last_error_kind: None,
            tray_retry_active: false,
            mouse_hook: std::ptr::null_mut(),
        })
    }

    fn start(&mut self) {
        log_info!(
            "Config: widget={} interval={}s 5h={} weekly={} layout={:?} startup={} | data dir {}",
            self.config.show_taskbar_widget,
            self.config.refresh_interval_seconds,
            self.config.show_five_hour,
            self.config.show_weekly,
            self.config.widget_layout,
            self.config.run_at_startup,
            self.paths.root.display()
        );
        let monitors = monitor::enumerate();
        for m in &monitors {
            log_info!(
                "Monitor {:?}: rect={:?} work={:?} dpi={} primary={}",
                m.handle,
                (m.rect.left, m.rect.top, m.rect.right, m.rect.bottom),
                (m.work.left, m.work.top, m.work.right, m.work.bottom),
                m.dpi,
                m.primary
            );
        }
        log_info!("Taskbar theme: {}", if self.theme.light_taskbar { "light" } else { "dark" });

        // Locate the taskbar first: the tray icon size depends on its DPI.
        self.reposition("startup");
        self.refresh_views();
        set_timer(self.main_hwnd, TIMER_WATCHDOG, WATCHDOG_MS);
        set_timer(self.main_hwnd, TIMER_UI_TICK, UI_TICK_MS);
        if self.opts.autostart {
            log_info!("Started from the Run key; first refresh in {} s", AUTOSTART_DELAY_MS / 1000);
            set_timer(self.main_hwnd, TIMER_REFRESH, AUTOSTART_DELAY_MS);
        } else {
            self.request_fetch(FetchReason::Startup);
        }
        // Version detection is diagnostics only: queue it after the first
        // fetch so a slow CLI never delays the first usage value.
        self.usage.detect();
    }

    fn shutdown(&mut self) {
        log_info!("Shutting down");
        for t in [TIMER_REFRESH, TIMER_REPOSITION, TIMER_WATCHDOG, TIMER_UI_TICK, TIMER_POPUP_HIDE, TIMER_TRAY_RETRY] {
            kill_timer(self.main_hwnd, t);
        }
        self.usage.stop();
        self.tray.remove();
        self.hooks.uninstall();
        self.popup.hide();
        self.sync_mouse_hook();
        if let Some(mut s) = self.settings.take() {
            DIALOG_HWND.with(|c| c.set(std::ptr::null_mut()));
            s.destroy();
        }
        self.popup.destroy();
        self.widget.destroy();
    }

    fn view_context(&self, now: chrono::DateTime<Utc>) -> ViewContext<'_> {
        ViewContext {
            state: &self.state,
            show_five_hour: self.config.show_five_hour,
            show_weekly: self.config.show_weekly,
            thresholds: self.config.thresholds(),
            refresh_interval: self.config.refresh_interval(),
            now,
        }
    }

    // -- message handling ---------------------------------------------------

    fn handle(&mut self, kind: WindowKind, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Handled {
        match kind {
            WindowKind::Main => self.handle_main(msg, wp, lp),
            WindowKind::Widget => self.handle_widget(hwnd, msg, wp, lp),
            WindowKind::Popup => self.handle_popup(hwnd, msg),
            WindowKind::Settings => self.handle_settings(msg, wp, lp),
        }
    }

    fn handle_main(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Handled {
        let taskbar_created = TASKBAR_CREATED.with(|c| c.get());
        match msg {
            WM_APP_START => {
                self.start();
                Handled::Yes(0)
            }
            WM_APP_TRAY => self.on_tray(lp),
            WM_APP_USAGE => {
                // SAFETY: the pointer was produced by Box::into_raw in the
                // worker sink and is consumed exactly once here.
                let event = unsafe { Box::from_raw(lp as *mut WorkerEvent) };
                self.on_worker_event(*event);
                Handled::Yes(0)
            }
            WM_APP_TASKBAR_EVENT => {
                self.on_taskbar_event(wp as u32, lp as HWND);
                Handled::Yes(0)
            }
            WM_APP_SECOND_INSTANCE => {
                log_info!("A second instance was started; refreshing");
                self.request_fetch(FetchReason::Manual);
                self.show_popup(PopupMode::Pinned, PopupAnchor::Widget);
                Handled::Yes(0)
            }
            WM_APP_REPOSITION => {
                self.reposition("request");
                Handled::Yes(0)
            }
            WM_APP_EXIT => {
                log_info!("Exit requested by another process (--exit)");
                Handled::WithEffect(0, Effect::Exit)
            }
            WM_APP_OUTSIDE_CLICK => {
                self.on_outside_click(wp as isize as i32, lp as i32);
                Handled::Yes(0)
            }
            WM_APP_REFRESH_ENV => {
                self.refresh_theme();
                self.schedule_reposition(100);
                Handled::Yes(0)
            }
            WM_TIMER => {
                self.on_timer(wp);
                Handled::Yes(0)
            }
            WM_DISPLAYCHANGE => {
                log_info!(
                    "Display configuration changed ({}x{} @ {} bpp)",
                    win::loword(lp as usize),
                    win::hiword(lp as usize),
                    wp
                );
                self.schedule_reposition(400);
                Handled::Yes(0)
            }
            WM_SETTINGCHANGE => {
                // SAFETY: lParam is NULL or a NUL-terminated string for the
                // duration of this (sent) message.
                let area = unsafe { win::from_wide_ptr(lp as *const u16, 256) };
                if area == "ImmersiveColorSet" {
                    self.refresh_theme();
                }
                self.schedule_reposition(150);
                Handled::Yes(0)
            }
            WM_QUERYENDSESSION => Handled::Yes(1),
            WM_ENDSESSION => {
                if wp != 0 {
                    log_info!("Windows session is ending");
                    self.tray.remove();
                }
                Handled::Yes(0)
            }
            WM_CLOSE => Handled::Yes(0),
            m if m != 0 && m == taskbar_created => {
                log_info!("Explorer (re)started: TaskbarCreated received; re-adding tray icon and re-locating the taskbar");
                self.taskbar = None;
                self.taskbar_log = None;
                if !self.tray.readd() {
                    self.start_tray_retry();
                }
                self.reposition("explorer restart");
                // Explorer keeps laying out the taskbar for a moment.
                self.schedule_reposition(1500);
                Handled::Yes(0)
            }
            _ => Handled::No,
        }
    }

    fn handle_widget(&mut self, hwnd: HWND, msg: u32, wp: WPARAM, _lp: LPARAM) -> Handled {
        match msg {
            WM_MOUSEMOVE => {
                if !self.widget.tracking {
                    track_mouse(hwnd, TME_LEAVE | TME_HOVER, HOVER_MS);
                    self.widget.tracking = true;
                }
                self.widget.set_hovered(true);
                if self.popup.is_visible() && self.popup.mode() == PopupMode::Hover {
                    kill_timer(self.main_hwnd, TIMER_POPUP_HIDE);
                }
                Handled::Yes(0)
            }
            WM_MOUSEHOVER => {
                if !self.popup.is_visible() {
                    self.show_popup(PopupMode::Hover, PopupAnchor::Widget);
                }
                Handled::Yes(0)
            }
            WM_MOUSELEAVE => {
                self.widget.tracking = false;
                self.widget.set_hovered(false);
                if self.popup.is_visible() && self.popup.mode() == PopupMode::Hover {
                    set_timer(self.main_hwnd, TIMER_POPUP_HIDE, POPUP_HOVER_GRACE_MS);
                }
                Handled::Yes(0)
            }
            WM_LBUTTONUP => {
                self.on_click(PopupAnchor::Widget);
                Handled::Yes(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = cursor_pos();
                log_debug!("Widget right-click at ({x}, {y})");
                Handled::WithEffect(0, Effect::ContextMenu { x, y })
            }
            WM_DPICHANGED => {
                // We position the widget ourselves; ignore the suggested rect.
                let _ = wp;
                post(self.main_hwnd, WM_APP_REPOSITION, 0, 0);
                Handled::Yes(0)
            }
            _ => Handled::No,
        }
    }

    fn handle_popup(&mut self, hwnd: HWND, msg: u32) -> Handled {
        match msg {
            WM_PAINT => {
                self.popup.paint();
                Handled::Yes(0)
            }
            WM_MOUSEMOVE => {
                if !self.popup.tracking {
                    track_mouse(hwnd, TME_LEAVE, 0);
                    self.popup.tracking = true;
                }
                self.popup.hovered = true;
                kill_timer(self.main_hwnd, TIMER_POPUP_HIDE);
                Handled::Yes(0)
            }
            WM_MOUSELEAVE => {
                self.popup.tracking = false;
                self.popup.hovered = false;
                let ms = if self.popup.mode() == PopupMode::Hover {
                    POPUP_HOVER_GRACE_MS
                } else {
                    POPUP_PINNED_TIMEOUT_MS
                };
                set_timer(self.main_hwnd, TIMER_POPUP_HIDE, ms);
                Handled::Yes(0)
            }
            WM_LBUTTONUP => {
                self.popup.set_mode(PopupMode::Pinned);
                self.sync_mouse_hook();
                self.request_fetch(FetchReason::Manual);
                self.refresh_views();
                Handled::Yes(0)
            }
            WM_RBUTTONUP => {
                let (x, y) = cursor_pos();
                Handled::WithEffect(0, Effect::ContextMenu { x, y })
            }
            WM_DPICHANGED => Handled::Yes(0),
            _ => Handled::No,
        }
    }

    fn handle_settings(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Handled {
        match msg {
            WM_COMMAND => match win::loword(wp) {
                IDOK => match self.close_settings(true) {
                    Some(effect) => Handled::WithEffect(0, effect),
                    None => Handled::Yes(0),
                },
                IDCANCEL => {
                    self.close_settings(false);
                    Handled::Yes(0)
                }
                _ => Handled::No,
            },
            WM_CLOSE => {
                self.close_settings(false);
                Handled::Yes(0)
            }
            WM_DPICHANGED => {
                let suggested = if lp != 0 {
                    // SAFETY: WM_DPICHANGED passes a pointer to a RECT.
                    Some(unsafe { *(lp as *const RECT) })
                } else {
                    None
                };
                if let Some(s) = self.settings.as_mut() {
                    s.on_dpi_changed(win::hiword(wp) as u32, suggested);
                }
                Handled::Yes(0)
            }
            _ => Handled::No,
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            TIMER_REFRESH => {
                kill_timer(self.main_hwnd, TIMER_REFRESH);
                let reason = if self.state.consecutive_failures > 0 {
                    FetchReason::Retry
                } else {
                    FetchReason::Scheduled
                };
                self.request_fetch(reason);
            }
            TIMER_REPOSITION => {
                kill_timer(self.main_hwnd, TIMER_REPOSITION);
                self.reposition("event");
            }
            TIMER_WATCHDOG => {
                if !self.tray.is_added() && !self.tray_retry_active {
                    self.start_tray_retry();
                }
                self.reposition("watchdog");
            }
            TIMER_UI_TICK => self.refresh_views(),
            TIMER_POPUP_HIDE => {
                kill_timer(self.main_hwnd, TIMER_POPUP_HIDE);
                self.maybe_hide_popup();
            }
            TIMER_TRAY_RETRY => {
                self.refresh_views();
                if self.tray.is_added() {
                    log_info!("Tray icon added");
                    kill_timer(self.main_hwnd, TIMER_TRAY_RETRY);
                    self.tray_retry_active = false;
                }
            }
            _ => {}
        }
    }

    fn on_tray(&mut self, lp: LPARAM) -> Handled {
        match (lp as u32) & 0xFFFF {
            WM_LBUTTONUP => {
                self.on_click(PopupAnchor::Cursor);
                Handled::Yes(0)
            }
            WM_LBUTTONDBLCLK => {
                self.request_fetch(FetchReason::Manual);
                Handled::Yes(0)
            }
            WM_RBUTTONUP | WM_CONTEXTMENU => {
                let (x, y) = cursor_pos();
                Handled::WithEffect(0, Effect::ContextMenu { x, y })
            }
            _ => Handled::Yes(0),
        }
    }

    fn on_click(&mut self, anchor: PopupAnchor) {
        if self.popup.is_visible() && self.popup.mode() == PopupMode::Pinned {
            self.hide_popup();
            return;
        }
        let stale = self
            .state
            .data_age(Utc::now())
            .map(|age| age.num_seconds() > CLICK_REFRESH_AGE_S)
            .unwrap_or(true);
        if stale {
            self.request_fetch(FetchReason::Manual);
        }
        self.show_popup(PopupMode::Pinned, anchor);
    }

    fn on_taskbar_event(&mut self, event: u32, hwnd: HWND) {
        match event {
            EVENT_SYSTEM_FOREGROUND => {
                if self.popup.is_visible()
                    && self.popup.mode() == PopupMode::Pinned
                    && hwnd != self.popup.hwnd()
                    && hwnd != self.widget.hwnd()
                    && hwnd != self.main_hwnd
                {
                    self.hide_popup();
                }
                // Full-screen check and z-order repair.
                self.schedule_reposition(50);
            }
            EVENT_OBJECT_LOCATIONCHANGE => self.schedule_reposition(60),
            _ => {}
        }
    }

    fn schedule_reposition(&self, ms: u32) {
        set_timer(self.main_hwnd, TIMER_REPOSITION, ms);
    }

    fn start_tray_retry(&mut self) {
        log_warn!("Tray icon could not be added (Explorer not ready?); retrying every {} s", TRAY_RETRY_MS / 1000);
        self.tray_retry_active = true;
        set_timer(self.main_hwnd, TIMER_TRAY_RETRY, TRAY_RETRY_MS);
    }

    fn refresh_theme(&mut self) {
        let theme = Theme::current();
        if theme != self.theme {
            log_info!("Taskbar theme changed to {}", if theme.light_taskbar { "light" } else { "dark" });
            self.theme = theme;
            self.refresh_views();
        }
    }

    // -- usage --------------------------------------------------------------

    fn request_fetch(&mut self, reason: FetchReason) {
        if self.state.in_flight {
            return;
        }
        if reason == FetchReason::Manual {
            // While Claude's usage service is throttling, every extra request
            // can extend the hold, so manual refreshes are spaced further apart.
            let gap = if self.last_error_kind == Some("temporarily_unavailable") {
                THROTTLED_MANUAL_GAP
            } else {
                MANUAL_REFRESH_GAP
            };
            if let Some(t) = self.last_manual_refresh {
                if t.elapsed() < gap {
                    log_debug!("Manual refresh ignored (last one {} s ago)", t.elapsed().as_secs());
                    return;
                }
            }
            self.last_manual_refresh = Some(Instant::now());
        }
        kill_timer(self.main_hwnd, TIMER_REFRESH);
        if self.usage.fetch(reason) {
            self.state.in_flight = true;
            log_debug!("Usage refresh started ({reason:?})");
        } else {
            log_error!("The usage worker is not running");
            self.schedule_refresh(self.config.refresh_interval());
        }
        self.update_popup();
    }

    fn schedule_refresh(&self, delay: Duration) {
        let ms = delay.as_millis().min(u128::from(u32::MAX)) as u32;
        set_timer(self.main_hwnd, TIMER_REFRESH, ms);
    }

    fn on_worker_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Fetched { result, reason, elapsed } => {
                let now = Utc::now();
                let mut long_backoff = false;
                match result {
                    Ok(snapshot) => {
                        let pct = |w: Option<&crate::models::UsageWindow>| {
                            w.map(|w| format!("{:.1}%", w.used_percent)).unwrap_or_else(|| "--".into())
                        };
                        log_info!(
                            "Usage updated ({reason:?}, {} ms): 5h={} weekly={} plan={}",
                            elapsed.as_millis(),
                            pct(snapshot.five_hour.as_ref()),
                            pct(snapshot.weekly.as_ref()),
                            snapshot.subscription_type.as_deref().unwrap_or("?")
                        );
                        if let Err(e) = cache::save(&self.paths.cache_file, &snapshot) {
                            log_warn!("Could not write cache.json: {e}");
                        }
                        if self.last_error_kind.take().is_some() {
                            log_info!("Usage source recovered");
                        }
                        self.state.apply_success(snapshot, now);
                    }
                    Err(e) => {
                        log_warn!("Usage refresh failed ({reason:?}, {} ms): {e}", elapsed.as_millis());
                        self.last_error_kind = Some(e.kind());
                        long_backoff = e.wants_long_backoff();
                        self.state.apply_error(e.kind(), e.user_message(), now);
                    }
                }
                let interval = self.config.refresh_interval();
                let mut delay = backoff_delay(interval, self.state.consecutive_failures);
                if long_backoff {
                    delay = delay.max(THROTTLED_MIN_DELAY);
                }
                if self.state.consecutive_failures > 0 {
                    log_info!("Next attempt in {} s", delay.as_secs());
                }
                self.schedule_refresh(delay);
                self.refresh_views();
            }
            WorkerEvent::Detected(Ok(info)) => {
                log_info!("Claude Code detected: {} at {}", info.version, info.executable.display());
                self.provider_info = Some(info);
            }
            WorkerEvent::Detected(Err(e)) => log_warn!("Claude Code detection failed: {e}"),
        }
    }

    // -- views --------------------------------------------------------------

    fn dimmed(&self, now: chrono::DateTime<Utc>) -> bool {
        matches!(
            self.state.freshness(now, self.config.refresh_interval()),
            crate::models::Freshness::Stale | crate::models::Freshness::Cached
        )
    }

    /// Updates tray icon/tooltip, popup and widget from the current state.
    fn refresh_views(&mut self) {
        let now = Utc::now();
        let dpi = self.taskbar.as_ref().map(|t| t.monitor.dpi).unwrap_or(96);
        let (tip, key) = {
            let ctx = self.view_context(now);
            let tip = format::tray_tooltip(&ctx, &local_offset());
            let key = IconKey::from_snapshot(
                self.state.snapshot.as_ref(),
                &self.config.thresholds(),
                now,
                self.theme.light_taskbar,
                self.dimmed(now),
                dpi::small_icon_size(dpi),
            );
            (tip, key)
        };
        let was_added = self.tray.is_added();
        if !self.tray.update(key, &tip) {
            if !self.tray_retry_active {
                self.start_tray_retry();
            }
        } else if !was_added {
            log_info!("Tray icon shown");
        }
        self.update_popup();
        self.reposition("refresh");
    }

    fn update_popup(&mut self) {
        if !self.popup.is_visible() {
            return;
        }
        let rows = {
            let ctx = self.view_context(Utc::now());
            format::detail_rows(&ctx, &local_offset())
        };
        self.popup.update(rows, self.theme.popup_palette());
    }

    fn show_popup(&mut self, mode: PopupMode, anchor: PopupAnchor) {
        let (cx, cy) = cursor_pos();
        let use_widget = anchor == PopupAnchor::Widget && self.widget.is_visible();
        let anchor_rect = if use_widget {
            self.widget.rect()
        } else {
            Rect::from_xywh(cx, cy, 1, 1)
        };
        let (edge, work, dpi) = match (&self.taskbar, use_widget) {
            (Some(tb), true) => (tb.edge, tb.monitor.work, tb.monitor.dpi),
            _ => match monitor::for_point(cx, cy) {
                Some(m) => {
                    let edge = self
                        .taskbar
                        .as_ref()
                        .filter(|t| t.monitor.handle == m.handle)
                        .map(|t| t.edge)
                        .unwrap_or(Edge::Bottom);
                    (edge, m.work, m.dpi)
                }
                None => (Edge::Bottom, Rect::default(), 96),
            },
        };
        let rows = {
            let ctx = self.view_context(Utc::now());
            format::detail_rows(&ctx, &local_offset())
        };
        self.popup.show(anchor_rect, edge, work, rows, self.theme.popup_palette(), dpi, mode);
        if mode == PopupMode::Pinned {
            set_timer(self.main_hwnd, TIMER_POPUP_HIDE, POPUP_PINNED_TIMEOUT_MS);
        }
        self.sync_mouse_hook();
    }

    fn hide_popup(&mut self) {
        self.popup.hide();
        self.sync_mouse_hook();
    }

    /// Installs the outside-click hook while the popup is pinned, removes it
    /// otherwise.
    fn sync_mouse_hook(&mut self) {
        let want = self.popup.is_visible() && self.popup.mode() == PopupMode::Pinned;
        if want && self.mouse_hook.is_null() {
            // SAFETY: low-level hooks run in our own thread; no DLL injection.
            self.mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(outside_click_hook), self.hinst, 0) };
            if self.mouse_hook.is_null() {
                log_warn!("SetWindowsHookExW(WH_MOUSE_LL) failed; the pinned popup closes on timeout only");
            }
        } else if !want && !self.mouse_hook.is_null() {
            // SAFETY: hook handle we own.
            unsafe {
                UnhookWindowsHookEx(self.mouse_hook);
            }
            self.mouse_hook = std::ptr::null_mut();
        }
    }

    fn on_outside_click(&mut self, x: i32, y: i32) {
        if !self.popup.is_visible() || self.popup.mode() != PopupMode::Pinned {
            return;
        }
        let on_popup = self.popup.rect().contains_point(x, y);
        let on_widget = self.widget.is_visible() && self.widget.rect().contains_point(x, y);
        // Clicks on the widget toggle the popup themselves.
        if !on_popup && !on_widget {
            self.hide_popup();
        }
    }

    fn maybe_hide_popup(&mut self) {
        if !self.popup.is_visible() {
            return;
        }
        let (x, y) = cursor_pos();
        let over_popup = self.popup.rect().contains_point(x, y);
        let over_widget = self.widget.is_visible() && self.widget.rect().contains_point(x, y);
        match self.popup.mode() {
            PopupMode::Hover => {
                if !over_popup && !over_widget {
                    self.hide_popup();
                }
            }
            PopupMode::Pinned => {
                if over_popup || over_widget {
                    set_timer(self.main_hwnd, TIMER_POPUP_HIDE, POPUP_PINNED_TIMEOUT_MS);
                } else {
                    self.hide_popup();
                }
            }
        }
    }

    fn hide_widget(&mut self, reason: &'static str) {
        self.widget.hide();
        if self.popup.is_visible() && self.popup.mode() == PopupMode::Hover {
            self.hide_popup();
        }
        if self.hidden_reason != Some(reason) {
            log_info!("Taskbar widget hidden: {reason}");
            self.hidden_reason = Some(reason);
        }
    }

    fn track_taskbar(&mut self, info: Option<&TaskbarInfo>, reason: &str) {
        match info {
            Some(tb) => {
                let desc = tb.describe();
                let new_instance = self.taskbar.as_ref().map(|t| t.hwnd) != Some(tb.hwnd);
                if self.taskbar_log.as_deref() != Some(desc.as_str()) {
                    log_info!("Taskbar ({reason}): {desc}");
                    if tb.notify_rect.is_none() {
                        log_warn!("Notification area (TrayNotifyWnd) not usable: raw rect {:?}", tb.raw_notify_rect);
                    }
                    self.taskbar_log = Some(desc);
                }
                self.hooks.watch(tb.explorer_pid, tb.hwnd, tb.notify_hwnd);
                if new_instance {
                    match discovery::appbar_position() {
                        Some((edge, rc)) if edge != tb.edge => log_warn!(
                            "ABM_GETTASKBARPOS reports edge {} {:?}, geometry says {}",
                            edge.name(),
                            (rc.left, rc.top, rc.right, rc.bottom),
                            tb.edge.name()
                        ),
                        Some(_) => log_debug!("ABM_GETTASKBARPOS agrees with the geometry"),
                        None => log_debug!("ABM_GETTASKBARPOS returned nothing"),
                    }
                    let secondary = discovery::find_secondary();
                    if !secondary.is_empty() {
                        log_info!("{} secondary taskbar(s) present (no notification area there)", secondary.len());
                    }
                }
            }
            None => {
                if self.taskbar_log.take().is_some() {
                    log_warn!("Taskbar not found ({reason}); Explorer may be restarting");
                }
                self.hooks.clear_watch();
            }
        }
    }

    fn foreground_is_fullscreen(&self, tb: &TaskbarInfo) -> bool {
        // SAFETY: plain call.
        let fg = unsafe { GetForegroundWindow() };
        if fg.is_null() || fg == self.widget.hwnd() || fg == self.popup.hwnd() || fg == self.main_hwnd {
            return false;
        }
        let class = win::class_name(fg);
        const SHELL_CLASSES: &[&str] = &[
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "NotifyIconOverflowWindow",
            "Windows.UI.Core.CoreWindow",
        ];
        if SHELL_CLASSES.contains(&class.as_str()) {
            return false;
        }
        match win::window_rect(fg) {
            Some(r) => r.contains_rect(&tb.monitor.rect),
            None => false,
        }
    }

    /// Finds the taskbar, decides visibility, computes the rectangle and
    /// shows the widget. Cheap when nothing changed (no re-render).
    fn reposition(&mut self, reason: &str) {
        let info = discovery::find_primary();
        self.track_taskbar(info.as_ref(), reason);
        self.taskbar = info.clone();

        if !self.config.show_taskbar_widget {
            return self.hide_widget("disabled in settings");
        }
        let Some(tb) = info else {
            return self.hide_widget("taskbar not found");
        };
        if !tb.visible {
            return self.hide_widget("taskbar not visible");
        }
        if tb.slid_out() {
            return self.hide_widget("taskbar auto-hidden");
        }
        if !tb.topmost {
            return self.hide_widget("full-screen application (taskbar not topmost)");
        }
        if self.foreground_is_fullscreen(&tb) {
            return self.hide_widget("full-screen application in the foreground");
        }

        let dpi = tb.monitor.dpi;
        let band = tb.band();
        let thickness = geometry::thickness(band, tb.edge);
        let two_line_h = self.widget.two_line_height(dpi);
        let two_lines = positioning::use_two_lines(self.config.widget_layout, tb.edge, thickness, two_line_h);
        let model = {
            let ctx = self.view_context(Utc::now());
            format::widget_model(&ctx, two_lines)
        };
        let content = self.widget.measure(&model, dpi);
        let anchor = match tb.notify_rect {
            Some(r) => Anchor::NotifyArea(r),
            None => match self.config.notification_area_fallback_dip {
                Some(d) => Anchor::TrailingOffset(scale(d as i32, dpi)),
                None => return self.hide_widget("notification area not found"),
            },
        };
        let input = PlacementInput {
            taskbar: tb.rect,
            monitor: tb.monitor.rect,
            edge: tb.edge,
            anchor,
            content,
            gap: scale(WIDGET_GAP_DIP, dpi),
        };
        let Some(rect) = positioning::widget_rect(&input) else {
            return self.hide_widget("not enough room on the taskbar");
        };
        let text = model.plain_text();
        let moved = self.widget.show(rect, model, self.theme.widget_palette(), dpi);
        if moved || self.hidden_reason.is_some() {
            log_info!(
                "Taskbar widget at {:?} (edge {}, dpi {}, {}): \"{}\"",
                (rect.left, rect.top, rect.right, rect.bottom),
                tb.edge.name(),
                dpi,
                if two_lines { "two lines" } else { "one line" },
                text.replace('\n', " / ")
            );
        }
        self.hidden_reason = None;
        if self.widget.ensure_above(tb.hwnd) {
            log_debug!("Widget re-raised above the taskbar");
        }
    }

    // -- menu & settings ----------------------------------------------------

    fn menu_model(&self) -> MenuModel {
        let ctx = self.view_context(Utc::now());
        MenuModel {
            header: format::menu_header(&ctx),
            startup_checked: self.config.run_at_startup,
            widget_checked: self.config.show_taskbar_widget,
            refreshing: self.state.in_flight,
        }
    }

    fn on_menu_command(&mut self, id: usize) -> Option<Effect> {
        match id {
            menu::ID_DETAILS => {
                self.show_popup(PopupMode::Pinned, PopupAnchor::Widget);
                None
            }
            menu::ID_REFRESH => {
                self.request_fetch(FetchReason::Manual);
                None
            }
            menu::ID_SETTINGS => {
                self.open_settings();
                None
            }
            menu::ID_STARTUP => self.set_run_at_startup(!self.config.run_at_startup),
            menu::ID_SHOW_WIDGET => {
                self.config.show_taskbar_widget = !self.config.show_taskbar_widget;
                log_info!("Show taskbar widget: {}", self.config.show_taskbar_widget);
                self.save_config();
                self.reposition("menu");
                None
            }
            menu::ID_OPEN_CLAUDE => self.open_claude(),
            menu::ID_OPEN_CONFIG => {
                if !shell::open_folder(&self.paths.root) {
                    log_warn!("Could not open {}", self.paths.root.display());
                }
                None
            }
            menu::ID_OPEN_LOGS => {
                if !shell::open_folder(&self.paths.logs_dir) {
                    log_warn!("Could not open {}", self.paths.logs_dir.display());
                }
                None
            }
            menu::ID_ABOUT => Some(Effect::About),
            menu::ID_EXIT => {
                log_info!("Exit requested from the menu");
                Some(Effect::Exit)
            }
            _ => None,
        }
    }

    fn save_config(&mut self) {
        let (normalized, _) = self.config.clone().normalized();
        self.config = normalized;
        match config::save(&self.paths.config_file, &self.config) {
            Ok(()) => log_debug!("config.toml saved"),
            Err(e) => log_warn!("Could not write config.toml: {e}"),
        }
    }

    fn set_run_at_startup(&mut self, enabled: bool) -> Option<Effect> {
        let result = if enabled {
            self.startup.enable(&self.exe_path)
        } else {
            self.startup.disable()
        };
        match result {
            Ok(()) => {
                log_info!(
                    "Run at Windows startup {} (HKCU Run → {})",
                    if enabled { "enabled" } else { "disabled" },
                    self.exe_path.display()
                );
                self.config.run_at_startup = enabled;
                self.save_config();
                None
            }
            Err(e) => {
                log_error!("Changing the startup entry failed: {e}");
                Some(Effect::ErrorBox {
                    title: crate::APP_DISPLAY_NAME.into(),
                    text: format!("Could not change the Windows startup setting:\n{e}"),
                })
            }
        }
    }

    fn open_claude(&mut self) -> Option<Effect> {
        let path = self
            .provider_info
            .as_ref()
            .map(|i| i.executable.clone())
            .filter(|p| p.is_file())
            .or_else(|| locate::find_claude(self.config.claude_path().as_deref(), &LocateEnv::from_process()));
        let Some(path) = path else {
            log_warn!("Open Claude Code: CLI not found");
            return Some(Effect::ErrorBox {
                title: crate::APP_DISPLAY_NAME.into(),
                text: "Claude Code CLI was not found.\n\nInstall it (https://claude.com/claude-code) or set claude_path in config.toml.".into(),
            });
        };
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| self.paths.root.clone());
        match shell::open_claude_terminal(&path, &home) {
            Ok(()) => {
                log_info!("Opened Claude Code in a terminal ({})", path.display());
                None
            }
            Err(e) => {
                log_error!("Open Claude Code failed: {e}");
                Some(Effect::ErrorBox {
                    title: crate::APP_DISPLAY_NAME.into(),
                    text: format!("Could not open Claude Code:\n{e}"),
                })
            }
        }
    }

    fn open_settings(&mut self) {
        if let Some(s) = &self.settings {
            s.focus();
            return;
        }
        let values = SettingsValues {
            run_at_startup: self.config.run_at_startup,
            show_widget: self.config.show_taskbar_widget,
            show_five_hour: self.config.show_five_hour,
            show_weekly: self.config.show_weekly,
            refresh_seconds: self.config.refresh_interval_seconds,
            layout: self.config.widget_layout,
        };
        let work = self
            .taskbar
            .as_ref()
            .map(|t| t.monitor.work)
            .or_else(|| monitor::primary().map(|m| m.work))
            .unwrap_or(Rect::new(0, 0, 1024, 768));
        match SettingsWindow::open(self.hinst, self.main_hwnd, &values, work) {
            Some(w) => {
                DIALOG_HWND.with(|c| c.set(w.hwnd()));
                self.settings = Some(w);
            }
            None => log_error!("Could not create the settings window"),
        }
    }

    fn close_settings(&mut self, save: bool) -> Option<Effect> {
        let mut window = self.settings.take()?;
        let values = window.values();
        DIALOG_HWND.with(|c| c.set(std::ptr::null_mut()));
        window.destroy();
        if save {
            self.apply_settings(values)
        } else {
            None
        }
    }

    fn apply_settings(&mut self, v: SettingsValues) -> Option<Effect> {
        let mut effect = None;
        if v.run_at_startup != self.config.run_at_startup {
            effect = self.set_run_at_startup(v.run_at_startup);
        }
        let interval_changed = v.refresh_seconds != self.config.refresh_interval_seconds;
        self.config.show_taskbar_widget = v.show_widget;
        self.config.show_five_hour = v.show_five_hour;
        self.config.show_weekly = v.show_weekly;
        self.config.refresh_interval_seconds = v.refresh_seconds;
        self.config.widget_layout = v.layout;
        self.save_config();
        log_info!(
            "Settings saved: widget={} 5h={} weekly={} interval={}s layout={:?} startup={}",
            self.config.show_taskbar_widget,
            self.config.show_five_hour,
            self.config.show_weekly,
            self.config.refresh_interval_seconds,
            self.config.widget_layout,
            self.config.run_at_startup
        );
        if interval_changed && !self.state.in_flight && self.state.consecutive_failures == 0 {
            self.schedule_refresh(self.config.refresh_interval());
        }
        self.refresh_views();
        effect
    }

    fn about_text(&self) -> String {
        let claude = match &self.provider_info {
            Some(i) => format!("{} ({})", i.version, i.executable.display()),
            None => "not detected".into(),
        };
        format!(
            "{} {}\n\nShows your Claude Code plan usage (5-hour and weekly limits) next to the system tray.\n\n\
             Claude Code: {}\n\
             Data source: Claude Code \"get_usage\" control request. This app never reads or stores credentials.\n\n\
             Config: {}\nLogs: {}",
            crate::APP_DISPLAY_NAME,
            crate::APP_VERSION,
            claude,
            self.paths.config_file.display(),
            self.paths.log_file.display()
        )
    }
}
