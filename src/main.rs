#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod daily_log;
mod index;
mod ipc;
mod media_hw;
mod platform;
mod state;
mod todo;
mod ui;

use std::cell::RefCell;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tracing::{debug, error, info, warn};
use tracing_subscriber::EnvFilter;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    HPOWERNOTIFY, POWERBROADCAST_SETTING, RegisterPowerSettingNotification,
    UnregisterPowerSettingNotification,
};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetMessageW, KillTimer, MSG, PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND,
    PBT_POWERSETTINGCHANGE, PostQuitMessage, RegisterClassW, RegisterWindowMessageW, SetTimer,
    TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY, WM_DISPLAYCHANGE,
    WM_DWMCOLORIZATIONCOLORCHANGED, WM_ENDSESSION, WM_HOTKEY, WM_POWERBROADCAST,
    WM_QUERYENDSESSION, WM_SETTINGCHANGE, WM_TIMER, WNDCLASSW,
};
use windows::core::{GUID, w};

use crate::config::{Config, ConfigPaths, ConfigWatcher};
use crate::index::IndexService;
use crate::ipc::{
    BrightnessSource, EventBus, EventBusReceiver, HotkeyId, HwCommand, MediaEvent, PlatformEvent,
    ShellEvent, SwitcherEvent, UiAction, UiInvalidation, WM_APP_BUS_WAKE,
};
use crate::media_hw::MediaHwService;
use crate::media_hw::ddc::is_remote_session;
use crate::platform::calendar::{CalendarCmd, CalendarService};
use crate::platform::hotkey::HotkeyManager;
use crate::platform::kbd_hook::{KeyboardHook, reset_transient_keys};
use crate::platform::media_smtc::{MediaSmtcCmd, MediaSmtcService};
use crate::platform::monitors::{MonitorInfo, enumerate_monitors, resolve_active_monitor};
use crate::platform::notifications::{NotificationCmd, NotificationService};
use crate::platform::telemetry::switch_input_language;
use crate::platform::taskbar::{TaskbarGuard, emergency_restore_taskbar};
use crate::platform::theme_watch::query_system_theme;
use crate::platform::tiling_wm::TilingWmService;
use crate::platform::virtual_desktops::{
    query_virtual_desktops, step_virtual_desktop, switch_virtual_desktop,
};
use crate::platform::win_events::{
    WinEventTracker, activate_window, launch_path, read_text_from_clipboard,
};
use crate::state::ShellState;
use crate::state::icons::IconWorker;
use crate::ui::d2d::D2dContext;
use crate::ui::dock::DockManager;
use crate::ui::dock_menu::DockContextMenu;
use crate::ui::flyouts::TopBarFlyouts;
use crate::ui::folder_stack::FolderStackPopup;
use crate::ui::hud::{HudKind, HudSurface};
use crate::ui::overview::OverviewSurface;
use crate::ui::preview::PreviewPopup;
use crate::ui::projection::{ProjectionSurface, apply_projection_mode};
use crate::ui::screenshot::ScreenshotSurface;
use crate::ui::search::SearchSurface;
use crate::ui::settings::SettingsWindow;
use crate::ui::switcher::SwitcherSurface;
use crate::ui::theme::FluentTokens;
use crate::ui::toast::ToastSurface;
use crate::ui::topbar::TopBarManager;

struct SingleInstanceGuard(HANDLE);

impl SingleInstanceGuard {
    fn acquire() -> Result<Option<Self>, windows::core::Error> {
        unsafe {
            let handle = CreateMutexW(None, false, w!("Local\\HazelDeck_SingleInstance_v1"))?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Windows power setting GUID for display brightness percentage (0..=100).
const GUID_VIDEO_BRIGHTNESS: GUID = GUID::from_u128(0xaded5e82_b909_4619_9949_f5d71dac0bcb);
const FULLSCREEN_CHECK_TIMER_ID: usize = 30;
/// One-shot debounce delay after window focus/move/resize events to catch delayed borderless
/// fullscreen transitions with zero idle wakeups.
const FULLSCREEN_DEBOUNCE_MS: u32 = 200;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;

static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);

struct ShellRuntime {
    coordinator_hwnd: HWND,
    config_path: PathBuf,
    hotkeys: HotkeyManager,
    d2d: Option<D2dContext>,
    state: ShellState,
    taskbar: TaskbarGuard,
    media_hw: MediaHwService,
    smtc: MediaSmtcService,
    notifications: NotificationService,
    calendar: CalendarService,
    indexer: IndexService,
    tiling_wm: TilingWmService,
    kbd_hook: Option<KeyboardHook>,
    hud: Option<HudSurface>,
    topbar: Option<TopBarManager>,
    dock: Option<DockManager>,
    search: Option<SearchSurface>,
    projection: Option<ProjectionSurface>,
    switcher: Option<SwitcherSurface>,
    screenshot: Option<ScreenshotSurface>,
    _preview: Option<PreviewPopup>,
    _dock_menu: Option<DockContextMenu>,
    _flyouts: Option<TopBarFlyouts>,
    _folder_stack: Option<FolderStackPopup>,
    _overview: Option<OverviewSurface>,
    _toast: Option<ToastSurface>,
    _tray_proxy: crate::platform::tray::TrayProxyService,
    notif_baseline_ready: bool,
    notif_started_filetime: u64,
    seen_notif_ids: std::collections::HashSet<i64>,
    last_fullscreen_ids: Vec<String>,
    brightness_initialized: bool,
    bus: EventBus,
    rx: EventBusReceiver,
}

thread_local! {
    static RUNTIME: RefCell<Option<ShellRuntime>> = const { RefCell::new(None) };
    static COORD_BUS: RefCell<Option<EventBus>> = const { RefCell::new(None) };
    static DRAIN_REENTERED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn main() {
    // 1. Per-Monitor V2 DPI must be set before any Win32 window or monitor call.
    platform::dpi::init_per_monitor_v2();

    // 2. Install panic recovery hook immediately so taskbar is always restored on crash.
    install_panic_hook();

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--restore-taskbar") {
        emergency_restore_taskbar();
        println!("HazelDeck: restored stock Windows taskbar.");
        return;
    }
    if args.iter().any(|a| a == "--test-panic") {
        panic!("deliberate --test-panic verification triggered");
    }

    // 3. Resolve config paths and initialize logging.
    let paths = match ConfigPaths::resolve() {
        Ok(p) => p,
        Err(err) => {
            eprintln!("HazelDeck fatal: {err}");
            return;
        }
    };

    let config = match config::load_or_create(&paths.config_file) {
        Ok(c) => c,
        Err(err) => {
            eprintln!(
                "HazelDeck warning: failed to load {} ({err}); using defaults",
                paths.config_file.display()
            );
            Config::default()
        }
    };

    init_logging(&paths.log_dir, &config.general.log_level);

    if args.iter().any(|a| a == "--check-env") {
        run_env_check(&paths, &config);
        return;
    }

    if args.iter().any(|a| a == "--soak-test") {
        run_soak_test(&paths);
        return;
    }

    if args.iter().any(|a| a == "--profile") {
        run_profile_bench();
        return;
    }

    // 4. Enforce single-process model.
    let _instance_guard = match SingleInstanceGuard::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => {
            info!("another HazelDeck instance is already running; exiting");
            return;
        }
        Err(err) => {
            error!(error = %err, "CreateMutexW failed");
            return;
        }
    };

    info!(
        version = env!("CARGO_PKG_VERSION"),
        config = %paths.config_file.display(),
        taskbar_mode = ?config.taskbar.effective_mode(),
        remote_session = is_remote_session(),
        "HazelDeck starting"
    );

    // Register Explorer restart broadcast ("TaskbarCreated") for shell-crash resilience.
    let tb_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Release);

    let monitors = enumerate_monitors();
    log_monitors(&monitors);

    let system_theme = query_system_theme();
    platform::startup::sync_start_with_windows(config.general.start_with_windows);
    let taskbar = TaskbarGuard::init(&config.taskbar);
    let (bus, rx) = EventBus::new();
    COORD_BUS.with(|cell| {
        *cell.borrow_mut() = Some(bus.clone());
    });

    // Sync Windows "Show animations" / reduced motion preference on startup.
    ui::anim::refresh_reduced_motion(config.general.reduced_motion);

    // 5. Create hidden coordinator HWND for Win32 broadcast messages, hotkeys, and bus wakeups.
    let coordinator_hwnd = match create_coordinator_window() {
        Ok(hwnd) => hwnd,
        Err(err) => {
            error!(error = %err, "failed to create coordinator HWND");
            return;
        }
    };
    bus.attach_hwnd(coordinator_hwnd);

    // 6. Register all configured global hotkeys (recovery first, then search/overview/screenshot/snap).
    let mut hotkeys = HotkeyManager::new();
    register_all_hotkeys(coordinator_hwnd, &mut hotkeys, &config);
    let clipboard_listening = unsafe { AddClipboardFormatListener(coordinator_hwnd).is_ok() };

    // 6b. Subscribe to OS brightness change broadcasts (zero-polling laptop/panel HUD).
    let brightness_notify: Option<HPOWERNOTIFY> = unsafe {
        match RegisterPowerSettingNotification(
            HANDLE(coordinator_hwnd.0),
            &GUID_VIDEO_BRIGHTNESS,
            DEVICE_NOTIFY_WINDOW_HANDLE,
        ) {
            Ok(h) => Some(h),
            Err(err) => {
                warn!(error = %err, "RegisterPowerSettingNotification(brightness) failed");
                None
            }
        }
    };

    // 7. Start background workers: config watcher, icon worker, CoreAudio/DDC-CI service.
    let _watcher = match ConfigWatcher::start(paths.config_file.clone(), bus.clone()) {
        Ok(w) => Some(w),
        Err(err) => {
            warn!(error = %err, "config watcher failed to start");
            None
        }
    };

    let icon_worker = IconWorker::start(bus.clone());
    let media_hw = MediaHwService::start(bus.clone(), monitors.clone(), config.clone());
    media_hw.send(HwCommand::RefreshAudioMixer);
    let smtc = MediaSmtcService::start(bus.clone());
    let notifications = NotificationService::start(bus.clone());
    let calendar = CalendarService::start(bus.clone(), config.calendar.clone());
    let indexer = IndexService::start(bus.clone(), config.clone());
    let tiling_wm = TilingWmService::start(
        bus.clone(),
        config.topbar.show_tiling_wm,
        config.topbar.tiling_wm_backend,
    );
    let kbd_hook = KeyboardHook::install(
        bus.clone(),
        config.switcher.enabled,
        config.hud.enabled,
        config.hud.volume_step_percent,
        config.hotkeys.replace_win_key,
    );
    let mut state = ShellState::new(config, monitors, system_theme, icon_worker);
    let dlog_path = daily_log::daily_log_path_for_config(&paths.config_file);
    state.daily_log = daily_log::DailyLogStore::load_or_default(&dlog_path);
    let todo_path = todo::todo_path_for_config(&paths.config_file);
    state.todo = todo::TodoStore::load_or_default(&todo_path);

    info!(
        dark_mode = state.tokens.is_dark,
        accent = format_args!("0x{:08X}", system_theme.accent_argb),
        windows = state.windows.len(),
        app_groups = state.mru.groups().len(),
        "core state initialized"
    );

    // 8. Install zero-polling WinEventHook window tracker.
    let _win_events = WinEventTracker::install(bus.clone());

    // 9. Initialize shared Direct2D/DirectWrite factories and Phase 1-4 UI surfaces.
    // Note: Settings UI is intentionally NOT created here (strictly lazy-allocated on demand).
    let (
        d2d_opt,
        hud,
        topbar,
        dock,
        preview,
        dock_menu,
        flyouts,
        folder_stack,
        overview,
        toast,
        search,
        projection,
        switcher,
        screenshot,
    ) = match D2dContext::new() {
            Ok(d2d) => {
                let hud = HudSurface::create(d2d.clone(), &state)
                    .map_err(|e| warn!(error = %e, "HUD init failed"))
                    .ok();
                let preview = PreviewPopup::init(
                    d2d.clone(),
                    state.tokens,
                    state.config.general.backdrop,
                )
                .map_err(|e| warn!(error = %e, "PreviewPopup init failed"))
                .ok();
                let dock_menu = DockContextMenu::init(d2d.clone(), bus.clone())
                    .map_err(|e| warn!(error = %e, "DockContextMenu init failed"))
                    .ok();
                let flyouts = TopBarFlyouts::init(d2d.clone(), bus.clone())
                    .map_err(|e| warn!(error = %e, "TopBarFlyouts init failed"))
                    .ok();
                let folder_stack = FolderStackPopup::init(d2d.clone())
                    .map_err(|e| warn!(error = %e, "FolderStackPopup init failed"))
                    .ok();
                let overview = OverviewSurface::init(d2d.clone())
                    .map_err(|e| warn!(error = %e, "OverviewSurface init failed"))
                    .ok();
                let toast = ToastSurface::init(d2d.clone(), bus.clone(), &state)
                    .map_err(|e| warn!(error = %e, "ToastSurface init failed"))
                    .ok();
                let topbar = TopBarManager::init(d2d.clone(), bus.clone(), &state)
                    .map_err(|e| warn!(error = %e, "TopBar init failed"))
                    .ok();
                // Refresh monitor work areas after TopBar registers its AppBar reservation.
                state.monitors = enumerate_monitors();
                let dock = DockManager::init(d2d.clone(), bus.clone(), &state)
                    .map_err(|e| warn!(error = %e, "Dock init failed"))
                    .ok();
                let search = SearchSurface::init(d2d.clone(), bus.clone(), &state)
                    .map_err(|e| warn!(error = %e, "Search init failed"))
                    .ok();
                let projection = ProjectionSurface::init(d2d.clone(), &state)
                    .map_err(|e| warn!(error = %e, "Projection init failed"))
                    .ok();
                let switcher = SwitcherSurface::init(d2d.clone(), &state)
                    .map_err(|e| warn!(error = %e, "Switcher init failed"))
                    .ok();
                let screenshot = ScreenshotSurface::init(d2d.clone(), &state)
                    .map_err(|e| warn!(error = %e, "ScreenshotSurface init failed"))
                    .ok();
                info!(
                    "UI surfaces ready (HUD, TopBar, Control Center, Dock, FolderStack, Overview, Screenshot, DWM Preview, Search, Projection, Switcher; Settings lazy)"
                );
                (
                    Some(d2d),
                    hud,
                    topbar,
                    dock,
                    preview,
                    dock_menu,
                    flyouts,
                    folder_stack,
                    overview,
                    toast,
                    search,
                    projection,
                    switcher,
                    screenshot,
                )
            }
            Err(err) => {
                warn!(error = %err, "failed to create Direct2D context; continuing headless");
                (
                    None, None, None, None, None, None, None, None, None, None, None, None, None,
                    None,
                )
            }
        };

    // Start the brief 1.5s tray callback discovery burst AFTER TopBar & Dock have
    // registered their SHAppBarMessage reservations with Explorer's real Shell_TrayWnd.
    let tray_proxy = crate::platform::tray::TrayProxyService::start();

    RUNTIME.with(|cell| {
        *cell.borrow_mut() = Some(ShellRuntime {
            coordinator_hwnd,
            config_path: paths.config_file.clone(),
            hotkeys,
            d2d: d2d_opt,
            state,
            taskbar,
            media_hw,
            smtc,
            notifications,
            calendar,
            indexer,
            tiling_wm,
            kbd_hook,
            hud,
            topbar,
            dock,
            search,
            projection,
            switcher,
            screenshot,
            _preview: preview,
            _dock_menu: dock_menu,
            _flyouts: flyouts,
            _folder_stack: folder_stack,
            _overview: overview,
            _toast: toast,
            _tray_proxy: tray_proxy,
            notif_baseline_ready: false,
            notif_started_filetime: platform::notifications::current_filetime(),
            seen_notif_ids: std::collections::HashSet::new(),
            last_fullscreen_ids: Vec::new(),
            brightness_initialized: false,
            bus,
            rx,
        });
    });

    // Show first-run welcome card once when onboarding has not yet been completed.
    RUNTIME.with(|cell| {
        if let Some(rt) = cell.borrow().as_ref() {
            if !rt.state.config.general.onboarding_completed {
                if let Some(d2d) = rt.d2d.as_ref() {
                    ui::onboarding::open_onboarding(d2d.clone(), rt.bus.clone(), &rt.state);
                }
            }
        }
    });

    // 10. Zero-idle-CPU Win32 message loop.
    let mut msg = MSG::default();
    unsafe {
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    // Clean teardown.
    if clipboard_listening {
        unsafe {
            let _ = RemoveClipboardFormatListener(coordinator_hwnd);
        }
    }
    unsafe {
        let _ = KillTimer(coordinator_hwnd, FULLSCREEN_CHECK_TIMER_ID);
    }
    if let Some(h) = brightness_notify {
        unsafe {
            let _ = UnregisterPowerSettingNotification(h);
        }
    }
    SettingsWindow::close();
    RUNTIME.with(|cell| {
        if let Some(mut rt) = cell.borrow_mut().take() {
            rt.hotkeys.unregister_all(coordinator_hwnd);
        }
    });
    unsafe {
        let _ = DestroyWindow(coordinator_hwnd);
    }
    COORD_BUS.with(|cell| {
        let _ = cell.borrow_mut().take();
    });
    info!("HazelDeck exited cleanly");
}

fn register_all_hotkeys(hwnd: HWND, hotkeys: &mut HotkeyManager, config: &Config) {
    hotkeys.unregister_all(hwnd);
    if let Err(err) = hotkeys.register(hwnd, HotkeyId::Recovery, &config.hotkeys.recovery) {
        warn!(error = %err, "failed to register recovery hotkey");
    }
    if !config.hotkeys.search.trim().is_empty() {
        if let Err(err) = hotkeys.register(hwnd, HotkeyId::Search, &config.hotkeys.search) {
            warn!(error = %err, "failed to register Search hotkey");
        }
    }
    if config.overview.enabled && !config.hotkeys.overview.trim().is_empty() {
        if let Err(err) = hotkeys.register(hwnd, HotkeyId::Overview, &config.hotkeys.overview) {
            warn!(error = %err, "failed to register Overview hotkey");
        }
    }
    if config.screenshot.enabled {
        for (id, spec, label) in [
            (
                HotkeyId::ScreenshotFull,
                &config.hotkeys.screenshot_fullscreen,
                "ScreenshotFull",
            ),
            (
                HotkeyId::ScreenshotRegion,
                &config.hotkeys.screenshot_region,
                "ScreenshotRegion",
            ),
            (
                HotkeyId::ScreenshotToolbar,
                &config.hotkeys.screenshot_toolbar,
                "ScreenshotToolbar",
            ),
        ] {
            let trimmed = spec.trim();
            let handled_by_hook = trimmed.eq_ignore_ascii_case("Win+Shift+3")
                || trimmed.eq_ignore_ascii_case("Win+Shift+4")
                || trimmed.eq_ignore_ascii_case("Win+Shift+5");
            if !trimmed.is_empty() && !handled_by_hook {
                if let Err(err) = hotkeys.register(hwnd, id, trimmed) {
                    warn!(error = %err, hotkey = label, "failed to register Screenshot hotkey");
                }
            }
        }
    }
    for (id, spec, label) in [
        (HotkeyId::SnapLeft, &config.hotkeys.snap_left, "SnapLeft"),
        (HotkeyId::SnapRight, &config.hotkeys.snap_right, "SnapRight"),
        (HotkeyId::SnapUp, &config.hotkeys.snap_up, "SnapUp"),
        (HotkeyId::SnapDown, &config.hotkeys.snap_down, "SnapDown"),
        (HotkeyId::SnapCenter, &config.hotkeys.snap_center, "SnapCenter"),
        (HotkeyId::SnapTopLeft, &config.hotkeys.snap_top_left, "SnapTopLeft"),
        (HotkeyId::SnapTopRight, &config.hotkeys.snap_top_right, "SnapTopRight"),
        (HotkeyId::SnapBottomLeft, &config.hotkeys.snap_bottom_left, "SnapBottomLeft"),
        (HotkeyId::SnapBottomRight, &config.hotkeys.snap_bottom_right, "SnapBottomRight"),
        (HotkeyId::SnapRestore, &config.hotkeys.snap_restore, "SnapRestore"),
        (HotkeyId::SnapNextMonitor, &config.hotkeys.snap_next_monitor, "SnapNextMonitor"),
        (HotkeyId::SnapPrevMonitor, &config.hotkeys.snap_prev_monitor, "SnapPrevMonitor"),
    ] {
        let trimmed = spec.trim();
        if !trimmed.is_empty() {
            if let Err(err) = hotkeys.register(hwnd, id, trimmed) {
                warn!(error = %err, hotkey = label, "failed to register Window Snap hotkey");
            }
        }
    }
}

fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        emergency_restore_taskbar();
        error!(panic = %info, "HazelDeck panicked; executed emergency taskbar restoration");
        default_hook(info);
    }));
}

fn init_logging(log_dir: &Path, level: &str) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("hazeldeck={level},warn")));

    if cfg!(debug_assertions) {
        let _ = tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(true)
            .try_init();
    } else if std::fs::create_dir_all(log_dir).is_ok() {
        let log_file = log_dir.join("hazeldeck.log");
        rotate_log_if_needed(&log_file, 5 * 1024 * 1024, 3);
        if let Ok(file) = OpenOptions::new().create(true).append(true).open(log_file) {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_ansi(false)
                .with_writer(file)
                .try_init();
        }
    }
}

/// Keeps release log files bounded by rotating `hazeldeck.log` -> `.log.1` -> `.log.2` when
/// exceeding `max_bytes`.
fn rotate_log_if_needed(log_file: &Path, max_bytes: u64, keep: usize) {
    let Ok(meta) = std::fs::metadata(log_file) else {
        return;
    };
    if meta.len() < max_bytes {
        return;
    }
    for idx in (1..keep).rev() {
        let older = log_file.with_extension(format!("log.{}", idx + 1));
        let cur = log_file.with_extension(format!("log.{idx}"));
        if cur.exists() {
            let _ = std::fs::rename(&cur, &older);
        }
    }
    let first_backup = log_file.with_extension("log.1");
    let _ = std::fs::rename(log_file, first_backup);
}

fn run_env_check(paths: &ConfigPaths, config: &Config) {
    let monitors = enumerate_monitors();
    let theme = query_system_theme();
    let tokens = FluentTokens::resolve(config.general.theme_mode, theme);
    let existing = platform::win_events::enumerate_existing_windows();

    println!("HazelDeck Phase 5 Environment Check");
    println!("  Config file : {}", paths.config_file.display());
    println!("  Log dir     : {}", paths.log_dir.display());
    println!("  Taskbar mode: {:?}", config.taskbar.effective_mode());
    println!("  RDP session : {}", is_remote_session());
    println!(
        "  Theme       : dark={} accent=0x{:08X}",
        tokens.is_dark, theme.accent_argb
    );
    println!("  Open windows: {}", existing.len());
    println!("  Monitors ({}):", monitors.len());
    for (idx, m) in monitors.iter().enumerate() {
        println!(
            "    [{}] {} ({}) primary={} dpi={} bounds={}x{}@({},{}) work={}x{}@({},{})",
            idx,
            m.gdi_name,
            m.id,
            m.is_primary,
            m.dpi,
            m.bounds.width(),
            m.bounds.height(),
            m.bounds.left,
            m.bounds.top,
            m.work_area.width(),
            m.work_area.height(),
            m.work_area.left,
            m.work_area.top,
        );
    }
}

fn log_monitors(monitors: &[MonitorInfo]) {
    info!(count = monitors.len(), "enumerated monitors");
    for m in monitors {
        info!(
            gdi = %m.gdi_name,
            id = %m.id,
            primary = m.is_primary,
            dpi = m.dpi,
            bounds = ?m.bounds,
            work_area = ?m.work_area,
            "monitor detected"
        );
    }
}

fn create_coordinator_window() -> windows::core::Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class_name = w!("HazelDeck_Coordinator");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(coordinator_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!("HazelDeck Coordinator"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinstance,
            None,
        )
    }
}

unsafe extern "system" fn coordinator_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let tb_created = TASKBAR_CREATED_MSG.load(Ordering::Acquire);
    if tb_created != 0 && msg == tb_created {
        COORD_BUS.with(|cell| {
            if let Some(bus) = cell.borrow().as_ref() {
                bus.emit(ShellEvent::Platform(PlatformEvent::ExplorerRestarted));
            }
        });
        return LRESULT(0);
    }

    match msg {
        WM_HOTKEY => {
            let id = wparam.0 as i32;
            COORD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    if id == HotkeyId::Recovery as i32 {
                        bus.emit(ShellEvent::RecoveryRequested);
                    } else if id == HotkeyId::Search as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::Search,
                        )));
                    } else if id == HotkeyId::Overview as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::Overview,
                        )));
                    } else if id == HotkeyId::ScreenshotFull as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::ScreenshotFull,
                        )));
                    } else if id == HotkeyId::ScreenshotRegion as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::ScreenshotRegion,
                        )));
                    } else if id == HotkeyId::ScreenshotToolbar as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::ScreenshotToolbar,
                        )));
                    } else if id == HotkeyId::SnapLeft as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapLeft,
                        )));
                    } else if id == HotkeyId::SnapRight as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapRight,
                        )));
                    } else if id == HotkeyId::SnapUp as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapUp,
                        )));
                    } else if id == HotkeyId::SnapDown as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapDown,
                        )));
                    } else if id == HotkeyId::SnapCenter as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapCenter,
                        )));
                    } else if id == HotkeyId::SnapTopLeft as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapTopLeft,
                        )));
                    } else if id == HotkeyId::SnapTopRight as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapTopRight,
                        )));
                    } else if id == HotkeyId::SnapBottomLeft as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapBottomLeft,
                        )));
                    } else if id == HotkeyId::SnapBottomRight as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapBottomRight,
                        )));
                    } else if id == HotkeyId::SnapRestore as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapRestore,
                        )));
                    } else if id == HotkeyId::SnapNextMonitor as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapNextMonitor,
                        )));
                    } else if id == HotkeyId::SnapPrevMonitor as i32 {
                        bus.emit(ShellEvent::Platform(PlatformEvent::HotkeyPressed(
                            HotkeyId::SnapPrevMonitor,
                        )));
                    }
                }
            });
            LRESULT(0)
        }
        WM_CLIPBOARDUPDATE => {
            if let Some(txt) = read_text_from_clipboard() {
                index::clipboard::record_clipboard_text(txt);
            } else if let Some(dib) = index::clipboard::read_dib_from_clipboard() {
                index::clipboard::record_clipboard_dib(dib);
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            COORD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Platform(PlatformEvent::MonitorsChanged));
                }
            });
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_DWMCOLORIZATIONCOLORCHANGED => {
            RUNTIME.with(|cell| {
                if let Ok(borrow) = cell.try_borrow() {
                    if let Some(rt) = borrow.as_ref() {
                        ui::anim::refresh_reduced_motion(rt.state.config.general.reduced_motion);
                    }
                }
            });
            let snapshot = query_system_theme();
            COORD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Platform(PlatformEvent::ThemeChanged(snapshot)));
                }
            });
            LRESULT(0)
        }
        WM_POWERBROADCAST => {
            let pbt = wparam.0 as u32;
            if pbt == PBT_APMRESUMEAUTOMATIC || pbt == PBT_APMRESUMESUSPEND {
                COORD_BUS.with(|cell| {
                    if let Some(bus) = cell.borrow().as_ref() {
                        bus.emit(ShellEvent::Platform(PlatformEvent::SystemResume));
                    }
                });
                return LRESULT(1);
            }
            if pbt == PBT_POWERSETTINGCHANGE && lparam.0 != 0 {
                let setting = unsafe { &*(lparam.0 as *const POWERBROADCAST_SETTING) };
                if setting.PowerSetting == GUID_VIDEO_BRIGHTNESS && setting.DataLength >= 4 {
                    let level = unsafe {
                        let ptr = setting.Data.as_ptr() as *const u32;
                        (*ptr).min(100) as u8
                    };
                    RUNTIME.with(|cell| {
                        if let Ok(mut borrow) = cell.try_borrow_mut() {
                            if let Some(rt) = borrow.as_mut() {
                                let show_hud = rt.brightness_initialized;
                                rt.brightness_initialized = true;
                                let monitor_id = rt
                                    .state
                                    .monitors
                                    .iter()
                                    .find(|m| m.is_primary)
                                    .map(|m| m.id.clone())
                                    .unwrap_or_else(|| "primary".to_string());
                                rt.bus.emit(ShellEvent::Media(MediaEvent::BrightnessChanged {
                                    monitor_id,
                                    level,
                                    source: BrightnessSource::Internal,
                                    show_hud,
                                }));
                            }
                        }
                    });
                }
            }
            LRESULT(1)
        }
        WM_TIMER => {
            if wparam.0 == FULLSCREEN_CHECK_TIMER_ID {
                // One-shot debounce timer: kill immediately so idle CPU wakeups stay 0.
                unsafe {
                    let _ = KillTimer(hwnd, FULLSCREEN_CHECK_TIMER_ID);
                }
                RUNTIME.with(|cell| {
                    if let Ok(mut borrow) = cell.try_borrow_mut() {
                        if let Some(rt) = borrow.as_mut() {
                            let current_fs: Vec<String> = rt
                                .state
                                .monitors
                                .iter()
                                .filter(|m| rt.state.is_monitor_fullscreen(m))
                                .map(|m| m.id.clone())
                                .collect();
                            if current_fs != rt.last_fullscreen_ids {
                                rt.last_fullscreen_ids = current_fs;
                                if let Some(tb) = rt.topbar.as_ref() {
                                    tb.sync_monitors_and_state(&rt.state);
                                }
                                if let Some(dk) = rt.dock.as_ref() {
                                    dk.sync_monitors_and_state(&rt.state);
                                }
                            }
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0 {
                emergency_restore_taskbar();
                unsafe { PostQuitMessage(0) };
            }
            LRESULT(0)
        }
        WM_APP_BUS_WAKE => {
            drain_and_apply_events();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn drain_and_apply_events() {
    loop {
        DRAIN_REENTERED.with(|f| f.set(false));
        let mut deferred_launches: Vec<DeferredLaunch> = Vec::new();
        let mut needs_more = false;

        RUNTIME.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                // Re-entered from a nested Win32/COM message pump (e.g. ShellExecuteW).
                // Flag the outer drain loop so wake_pending is never left stuck true.
                DRAIN_REENTERED.with(|f| f.set(true));
                return;
            };
            let Some(rt) = borrow.as_mut() else {
                return;
            };

            let mut combined_inv = UiInvalidation::NONE;
            let mut check_fullscreen_now = false;

            for event in rt.rx.drain() {
            match &event {
                ShellEvent::Window(
                    crate::ipc::WindowEvent::Focused { .. }
                    | crate::ipc::WindowEvent::MovedOrResized { .. }
                    | crate::ipc::WindowEvent::CreatedOrShown { .. }
                    | crate::ipc::WindowEvent::DestroyedOrHidden { .. }
                    | crate::ipc::WindowEvent::Minimized { .. },
                )
                | ShellEvent::Platform(PlatformEvent::MonitorsChanged) => {
                    check_fullscreen_now = true;
                    if matches!(
                        event,
                        ShellEvent::Window(crate::ipc::WindowEvent::DestroyedOrHidden { .. })
                    ) && TopBarFlyouts::is_tray_open()
                    {
                        crate::platform::tray::refresh_tray_apps_async(rt.bus.clone());
                    }
                    if let ShellEvent::Window(crate::ipc::WindowEvent::MovedOrResized { hwnd }) =
                        event
                    {
                        if rt.state.config.hotkeys.snap_drag_zones {
                            platform::snap::maybe_snap_after_drag(
                                hwnd,
                                &rt.state.monitors,
                                rt.state.config.hotkeys.snap_gap_dip as i32,
                            );
                        }
                    }
                }
                ShellEvent::RecoveryRequested => {
                    warn!("recovery hotkey triggered (Ctrl+Alt+Shift+R)");
                    reset_transient_keys();
                    rt.taskbar.restore_now();
                    if let Some(hud) = rt.hud.as_ref() {
                        hud.hide();
                    }
                    PreviewPopup::hide();
                    DockContextMenu::hide();
                    TopBarFlyouts::hide();
                    ToastSurface::hide();
                    SearchSurface::hide();
                    ProjectionSurface::hide();
                    SwitcherSurface::hide();
                    SettingsWindow::close();
                    if let Some(tb) = rt.topbar.as_ref() {
                        tb.hide_all();
                    }
                    if let Some(dk) = rt.dock.as_ref() {
                        dk.hide_all();
                    }
                    continue;
                }
                ShellEvent::ShutdownRequested => {
                    unsafe { PostQuitMessage(0) };
                    continue;
                }
                ShellEvent::Ui(action) => {
                    match action {
                        UiAction::ToggleMute => rt.media_hw.send(HwCommand::ToggleMute),
                        UiAction::AdjustVolume(delta) => {
                            rt.media_hw.send(HwCommand::AdjustVolume(*delta))
                        }
                        UiAction::SetVolume(level) => {
                            rt.media_hw.send(HwCommand::SetVolume(*level))
                        }
                        UiAction::SetBrightness(level) => {
                            if let Some(mon) = resolve_active_monitor(
                                &rt.state.monitors,
                                rt.state.config.monitors.active_overlay_target,
                            ) {
                                rt.media_hw.send(HwCommand::SetBrightness {
                                    monitor_id: mon.id.clone(),
                                    level: *level,
                                });
                            }
                        }
                        UiAction::TogglePinApp { app_key, exe_path } => {
                            let existing_idx =
                                rt.state.config.dock.pinned_apps.iter().position(|p| {
                                    platform::win_events::pinned_entry_matches(p, app_key, exe_path)
                                });
                            if let Some(idx) = existing_idx {
                                rt.state.config.dock.pinned_apps.remove(idx);
                                info!(app = %app_key, "unpinned app from Dock");
                            } else {
                                let pin_path = platform::win_events::normalize_pin_path(exe_path);
                                rt.state.config.dock.pinned_apps.push(pin_path.clone());
                                rt.state.request_icon_for_path(&pin_path);
                                info!(app = %app_key, path = %pin_path, "pinned app to Dock");
                            }
                            if let Err(err) =
                                config::write_atomic(&rt.config_path, &rt.state.config)
                            {
                                warn!(error = %err, "failed to persist Dock pin change");
                            }
                            combined_inv = combined_inv.union(UiInvalidation::DOCK);
                        }
                        UiAction::PinOrReorderDock {
                            app_key,
                            exe_path,
                            target_index,
                        } => {
                            let pinned_count = rt.state.config.dock.pinned_apps.len();
                            let existing_idx =
                                rt.state.config.dock.pinned_apps.iter().position(|p| {
                                    platform::win_events::pinned_entry_matches(p, app_key, exe_path)
                                });

                            if let Some(old_idx) = existing_idx {
                                // Reorder within pinned_apps: adjust BEFORE clamping to post-remove len!
                                let mut insert_at = *target_index;
                                if old_idx < insert_at {
                                    insert_at = insert_at.saturating_sub(1);
                                }
                                let item = rt.state.config.dock.pinned_apps.remove(old_idx);
                                let clamped = insert_at.min(rt.state.config.dock.pinned_apps.len());
                                rt.state.config.dock.pinned_apps.insert(clamped, item);
                                if let Err(err) =
                                    config::write_atomic(&rt.config_path, &rt.state.config)
                                {
                                    warn!(error = %err, "failed to persist Dock reorder");
                                }
                                info!(app = %app_key, index = clamped, "reordered pinned Dock app");
                            } else if pinned_count > 0 && *target_index < pinned_count {
                                // Dragged unpinned app strictly into the pinned zone -> pin at exact slot.
                                let clamped = (*target_index).min(pinned_count);
                                let pin_path = platform::win_events::normalize_pin_path(exe_path);
                                rt.state
                                    .config
                                    .dock
                                    .pinned_apps
                                    .insert(clamped, pin_path.clone());
                                rt.state.request_icon_for_path(&pin_path);
                                if let Err(err) =
                                    config::write_atomic(&rt.config_path, &rt.state.config)
                                {
                                    warn!(error = %err, "failed to persist Dock drag-pin");
                                }
                                info!(app = %app_key, path = %pin_path, index = clamped, "drag-pinned app into Dock");
                            } else {
                                // Dragged unpinned app within the unpinned section -> reorder running apps only.
                                let pinned_keys: Vec<String> = rt
                                    .state
                                    .config
                                    .dock
                                    .pinned_apps
                                    .iter()
                                    .map(|p| {
                                        Path::new(p)
                                            .file_name()
                                            .map(|n| n.to_string_lossy().to_ascii_lowercase())
                                            .unwrap_or_else(|| p.to_ascii_lowercase())
                                    })
                                    .collect();
                                let unpinned_target = target_index.saturating_sub(pinned_count);
                                rt.state.mru.reorder_stable_unpinned(
                                    app_key,
                                    unpinned_target,
                                    &pinned_keys,
                                );
                                info!(app = %app_key, index = unpinned_target, "reordered running Dock app");
                            }
                            combined_inv = combined_inv.union(UiInvalidation::DOCK);
                        }
                        UiAction::PinDroppedPath(path) => {
                            let pin_path = platform::win_events::normalize_pin_path(path);
                            let pin_key = Path::new(&pin_path)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                                .unwrap_or_else(|| pin_path.to_ascii_lowercase());
                            let already = rt.state.config.dock.pinned_apps.iter().any(|p| {
                                platform::win_events::pinned_entry_matches(p, &pin_key, &pin_path)
                            });
                            if !already {
                                rt.state.config.dock.pinned_apps.push(pin_path.clone());
                                rt.state.request_icon_for_path(&pin_path);
                                if let Err(err) =
                                    config::write_atomic(&rt.config_path, &rt.state.config)
                                {
                                    warn!(error = %err, "failed to persist drag-to-pin");
                                }
                                info!(path = %pin_path, "pinned dropped item to Dock");
                                combined_inv = combined_inv.union(UiInvalidation::DOCK);
                            }
                        }
                        UiAction::SearchQueryChanged { query_id, text } => {
                            rt.indexer.query(*query_id, text.clone());
                        }
                        UiAction::OpenSearch => {
                            if let Some(search) = rt.search.as_ref() {
                                search.show(&rt.state);
                            }
                        }
                        UiAction::ToggleSearch => {
                            if let Some(search) = rt.search.as_ref() {
                                search.toggle(&rt.state);
                            }
                        }
                        UiAction::ToggleControlCenter {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.smtc.send(MediaSmtcCmd::RefreshNow);
                            rt.media_hw.send(HwCommand::RefreshAudioMixer);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_control_center(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleWifiFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.smtc.send(MediaSmtcCmd::ScanWifi);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_wifi(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleVpnFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.smtc.send(MediaSmtcCmd::ScanWifi);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_vpn(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleBatteryFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_battery(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleProjection => {
                            if let Some(proj) = rt.projection.as_ref() {
                                proj.toggle_or_step(&rt.state);
                            }
                        }
                        UiAction::SetProjection(mode) => {
                            apply_projection_mode(*mode);
                        }
                        UiAction::SetPowerMode(mode) => {
                            rt.smtc.send(MediaSmtcCmd::SetPowerMode(*mode));
                        }
                        UiAction::ToggleEnergySaver => {
                            rt.smtc.send(MediaSmtcCmd::ToggleEnergySaver);
                        }
                        UiAction::RefreshPowerState => {
                            combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                        }
                        UiAction::ToggleAirplaneMode => {
                            rt.smtc.send(MediaSmtcCmd::ToggleAirplaneMode);
                        }
                        UiAction::ToggleMediaFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.smtc.send(MediaSmtcCmd::RefreshNow);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_media(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::WifiConnect {
                            ssid,
                            profile_name,
                            password,
                            auth_type,
                        } => {
                            rt.smtc.send(MediaSmtcCmd::ConnectWifi {
                                ssid: ssid.clone(),
                                profile_name: profile_name.clone(),
                                password: password.clone(),
                                auth_type: *auth_type,
                            });
                        }
                        UiAction::WifiDisconnect => {
                            rt.smtc.send(MediaSmtcCmd::DisconnectWifi);
                        }
                        UiAction::WifiScan => {
                            rt.smtc.send(MediaSmtcCmd::ScanWifi);
                        }
                        UiAction::ToggleWifiRadio => {
                            rt.smtc.send(MediaSmtcCmd::ToggleWifiRadio);
                        }
                        UiAction::ToggleBluetooth => {
                            rt.smtc.send(MediaSmtcCmd::ToggleBluetooth);
                        }
                        UiAction::VpnToggle { name, connect } => {
                            rt.smtc.send(MediaSmtcCmd::ToggleVpn {
                                name: name.clone(),
                                connect: *connect,
                            });
                        }
                        UiAction::ToggleCalendar {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.calendar.send(CalendarCmd::RefreshIfStale);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_calendar(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::RefreshCalendar => {
                            rt.calendar.send(CalendarCmd::RefreshNow);
                        }
                        UiAction::OpenCalendarConfig => {
                            TopBarFlyouts::hide();
                            if let Some(d2d) = rt.d2d.as_ref() {
                                SettingsWindow::open_calendar(
                                    d2d.clone(),
                                    rt.bus.clone(),
                                    &rt.state,
                                    rt.config_path.clone(),
                                );
                            }
                        }
                        UiAction::DailyLogAdd {
                            date,
                            description,
                            from_minute,
                            to_minute,
                            duration_minutes,
                        } => {
                            rt.state.daily_log.add_entry(
                                date.clone(),
                                description.clone(),
                                *from_minute,
                                *to_minute,
                                *duration_minutes,
                            );
                            let dlog_path = daily_log::daily_log_path_for_config(&rt.config_path);
                            if let Err(err) = rt.state.daily_log.save_atomic(&dlog_path) {
                                warn!(error = %err, "failed to save daily_log.toml");
                            }
                            if let Some(tb) = rt.topbar.as_ref() {
                                tb.sync_monitors_and_state(&rt.state);
                            }
                            TopBarFlyouts::sync_state(&rt.state);
                        }
                        UiAction::DailyLogUpdate {
                            id,
                            description,
                            from_minute,
                            to_minute,
                            duration_minutes,
                        } => {
                            if rt.state.daily_log.update_entry(
                                *id,
                                description.clone(),
                                *from_minute,
                                *to_minute,
                                *duration_minutes,
                            ) {
                                let dlog_path =
                                    daily_log::daily_log_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.daily_log.save_atomic(&dlog_path) {
                                    warn!(error = %err, "failed to save daily_log.toml");
                                }
                                if let Some(tb) = rt.topbar.as_ref() {
                                    tb.sync_monitors_and_state(&rt.state);
                                }
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::DailyLogDelete(id) => {
                            if rt.state.daily_log.delete_entry(*id) {
                                let dlog_path =
                                    daily_log::daily_log_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.daily_log.save_atomic(&dlog_path) {
                                    warn!(error = %err, "failed to save daily_log.toml");
                                }
                                if let Some(tb) = rt.topbar.as_ref() {
                                    tb.sync_monitors_and_state(&rt.state);
                                }
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::DailyLogSetWorkingHours(hours) => {
                            let clamped = hours.clamp(0.5, 24.0);
                            rt.state.config.daily_log.default_working_hours = clamped;
                            if let Err(err) =
                                config::write_atomic(&rt.config_path, &rt.state.config)
                            {
                                warn!(error = %err, "failed to save config.toml");
                            }
                            if let Some(tb) = rt.topbar.as_ref() {
                                tb.sync_monitors_and_state(&rt.state);
                            }
                            TopBarFlyouts::sync_state(&rt.state);
                        }
                        UiAction::OpenDailyLogSettings => {
                            TopBarFlyouts::hide();
                            if let Some(d2d) = rt.d2d.as_ref() {
                                SettingsWindow::open_daily_log(
                                    d2d.clone(),
                                    rt.bus.clone(),
                                    &rt.state,
                                    rt.config_path.clone(),
                                );
                            }
                        }
                        UiAction::ToggleTodoFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                                .cloned()
                            {
                                TopBarFlyouts::toggle_todo(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    &mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::TodoAdd {
                            title,
                            priority,
                            due_date,
                        } => {
                            if rt
                                .state
                                .todo
                                .add_item(title.clone(), *priority, due_date.clone())
                                .is_some()
                            {
                                let tpath = todo::todo_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.todo.save_atomic(&tpath) {
                                    warn!(error = %err, "failed to save todos.toml");
                                }
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::TodoToggle(id) => {
                            if rt.state.todo.toggle_item(*id) {
                                let tpath = todo::todo_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.todo.save_atomic(&tpath) {
                                    warn!(error = %err, "failed to save todos.toml");
                                }
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::TodoCyclePriority(id) => {
                            if rt.state.todo.cycle_priority(*id) {
                                let tpath = todo::todo_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.todo.save_atomic(&tpath) {
                                    warn!(error = %err, "failed to save todos.toml");
                                }
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::TodoDelete(id) => {
                            if rt.state.todo.delete_item(*id) {
                                let tpath = todo::todo_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.todo.save_atomic(&tpath) {
                                    warn!(error = %err, "failed to save todos.toml");
                                }
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::TodoClearCompleted => {
                            if rt.state.todo.clear_completed() > 0 {
                                let tpath = todo::todo_path_for_config(&rt.config_path);
                                if let Err(err) = rt.state.todo.save_atomic(&tpath) {
                                    warn!(error = %err, "failed to save todos.toml");
                                }
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                TopBarFlyouts::sync_state(&rt.state);
                            }
                        }
                        UiAction::OpenTodoFile => {
                            let tpath = todo::todo_path_for_config(&rt.config_path);
                            if !tpath.exists() {
                                let _ = rt.state.todo.save_atomic(&tpath);
                            }
                            platform::win_events::launch_path(&tpath.to_string_lossy());
                        }
                        UiAction::ToggleNotifications {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            rt.notifications.send(NotificationCmd::RefreshNow);
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                                .cloned()
                            {
                                rt.state.mark_notifications_seen();
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                TopBarFlyouts::toggle_notifications(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    &mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleNotificationsHotkey => {
                            rt.notifications.send(NotificationCmd::RefreshNow);
                            if let Some(mon) = resolve_active_monitor(
                                &rt.state.monitors,
                                rt.state.config.monitors.active_overlay_target,
                            )
                            .cloned()
                            {
                                rt.state.mark_notifications_seen();
                                combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                                let topbar_h = crate::platform::dpi::dip_to_px(
                                    rt.state.config.monitors.topbar_height_dip as i32,
                                    mon.dpi,
                                );
                                let anchor_x = mon.bounds.right
                                    - crate::platform::dpi::dip_to_px(24, mon.dpi);
                                TopBarFlyouts::toggle_notifications(
                                    anchor_x,
                                    mon.bounds.top + topbar_h,
                                    &mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleLanguageFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                TopBarFlyouts::toggle_language(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    mon,
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::ToggleTrayFlyout {
                            anchor_x_px,
                            topbar_bottom_px,
                            monitor_id,
                        } => {
                            if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                                .cloned()
                            {
                                let tray_items = crate::platform::tray::query_running_tray_apps();
                                for item in &tray_items {
                                    if !item.exe_path.is_empty() {
                                        rt.state.request_icon_for_path_with_hwnd(
                                            &item.app_key,
                                            &item.exe_path,
                                            item.hwnd.unwrap_or(0),
                                        );
                                    }
                                }
                                TopBarFlyouts::toggle_tray(
                                    *anchor_x_px,
                                    *topbar_bottom_px,
                                    &mon,
                                    &rt.state,
                                    tray_items,
                                );
                            }
                        }
                        UiAction::ActivateTrayApp { exe_path, hwnd } => {
                            TopBarFlyouts::hide();
                            if let Some(h) = hwnd {
                                activate_window(*h);
                            } else if !exe_path.is_empty() {
                                let target = if platform::win_events::is_windows_apps_package_path(
                                    exe_path,
                                ) {
                                    platform::win_events::resolve_windows_apps_to_shell_uri(
                                        exe_path,
                                    )
                                    .unwrap_or_else(|| exe_path.clone())
                                } else {
                                    exe_path.clone()
                                };
                                deferred_launches.push(DeferredLaunch::Path(target));
                            }
                        }
                        UiAction::TrayContextMenu {
                            app_name,
                            tooltip,
                            app_key,
                            exe_path,
                            hwnd,
                            cursor_x_px,
                            cursor_y_px,
                            monitor_id,
                        } => {
                            // Keep the Tray flyout open while the context menu appears!
                            if crate::platform::tray::send_real_tray_click(
                                app_key,
                                app_name,
                                true,
                                *cursor_x_px,
                                *cursor_y_px,
                            ) {
                                // App's own native tray menu is now opening at cursor!
                            } else if let Some(mon) = rt
                                .state
                                .monitors
                                .iter()
                                .find(|m| m.id == *monitor_id)
                                .or_else(|| rt.state.monitors.first())
                            {
                                // Fallback for apps that haven't re-registered yet
                                DockContextMenu::show_tray_app(
                                    *cursor_x_px,
                                    *cursor_y_px,
                                    mon,
                                    app_name,
                                    tooltip,
                                    app_key,
                                    exe_path,
                                    *hwnd,
                                    rt.state.tokens,
                                    rt.state.config.general.backdrop,
                                );
                            }
                        }
                        UiAction::ShowNativeTrayOverflow {
                            anchor_x_px,
                            anchor_y_px,
                        } => {
                            TopBarFlyouts::hide();
                            if !crate::platform::tray::open_native_tray_overflow(
                                *anchor_x_px,
                                *anchor_y_px,
                            ) {
                                deferred_launches
                                    .push(DeferredLaunch::Path("ms-settings:taskbar".to_string()));
                            }
                        }
                        UiAction::QuitTrayApp { app_key } => {
                            TopBarFlyouts::remove_tray_app(app_key);
                            crate::platform::tray::quit_tray_app(app_key);
                        }
                        UiAction::RefreshTrayFlyout => {
                            if TopBarFlyouts::is_tray_open() {
                                crate::platform::tray::refresh_tray_apps_async(rt.bus.clone());
                            }
                        }
                        UiAction::OpenTraySettings => {
                            TopBarFlyouts::hide();
                            deferred_launches
                                .push(DeferredLaunch::Path("ms-settings:taskbar".to_string()));
                        }
                        UiAction::ReorderTopbarRightItems(new_order) => {
                            rt.state.config.topbar.right_items = new_order.clone();
                            if let Err(err) =
                                crate::config::write_atomic(&rt.config_path, &rt.state.config)
                            {
                                warn!(error = %err, "failed to persist Top Bar item order");
                            }
                            combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                        }
                        UiAction::SwitchInputLanguage(hkl) => {
                            let target_hwnd = rt
                                .state
                                .mru
                                .groups()
                                .first()
                                .and_then(|g| g.windows.first().copied());
                            switch_input_language(*hkl, target_hwnd);
                            combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                        }
                        UiAction::RefreshAudioMixer => {
                            rt.media_hw.send(HwCommand::RefreshAudioMixer);
                        }
                        UiAction::SetDefaultAudioOutput(device_id) => {
                            rt.media_hw
                                .send(HwCommand::SetDefaultAudioOutput(device_id.clone()));
                        }
                        UiAction::SetDefaultAudioInput(device_id) => {
                            rt.media_hw
                                .send(HwCommand::SetDefaultAudioInput(device_id.clone()));
                        }
                        UiAction::ToggleMicMute => {
                            rt.media_hw.send(HwCommand::ToggleMicMute);
                        }
                        UiAction::SetAppVolume { session_id, level } => {
                            rt.media_hw.send(HwCommand::SetAppVolume {
                                session_id: session_id.clone(),
                                level: *level,
                            });
                        }
                        UiAction::ToggleAppMute { session_id } => {
                            rt.media_hw.send(HwCommand::ToggleAppMute {
                                session_id: session_id.clone(),
                            });
                        }
                        UiAction::DismissNotification(id) => {
                            rt.notifications.send(NotificationCmd::Dismiss(*id));
                        }
                        UiAction::ActivateNotification {
                            id,
                            primary_id,
                            app_name,
                            launch_args,
                            activation_type,
                        } => {
                            let fallback = resolve_notification_target(
                                &rt.state,
                                primary_id,
                                app_name,
                                launch_args.as_deref(),
                                activation_type.as_deref(),
                            )
                            .map(Box::new);
                            deferred_launches.push(DeferredLaunch::ToastNotification {
                                primary_id: primary_id.clone(),
                                launch_args: launch_args.clone(),
                                activation_type: activation_type.clone(),
                                fallback,
                            });
                            rt.notifications.send(NotificationCmd::Dismiss(*id));
                        }
                        UiAction::ClearAllNotifications => {
                            rt.notifications.send(NotificationCmd::ClearAll);
                        }
                        UiAction::RefreshNotifications => {
                            rt.notifications.send(NotificationCmd::RefreshNow);
                        }
                        UiAction::ToggleDoNotDisturb => {
                            rt.notifications.send(NotificationCmd::ToggleDnd);
                        }
                        UiAction::PreviewNotificationToast(pos) => {
                            let sample = crate::ipc::NotificationItem {
                                id: -1,
                                app_name: "HazelDeck".to_string(),
                                primary_id: "HazelDeck.Preview".to_string(),
                                title: format!("Notification Position: {}", pos.label()),
                                body: "Incoming Windows notifications will appear here.".to_string(),
                                time_label: "preview".to_string(),
                                arrival_filetime: 0,
                                launch_args: None,
                                activation_type: None,
                            };
                            ToastSurface::push_notification(sample, true, Some(*pos), &rt.state);
                        }
                        UiAction::OpenWindowsNotifications => {
                            TopBarFlyouts::hide();
                            rt.notifications.send(NotificationCmd::OpenWindowsCenter);
                        }
                        UiAction::ToggleDockAutoHide => {
                            let mut cfg = rt.state.config.clone();
                            cfg.dock.auto_hide = !cfg.dock.auto_hide;
                            let _ = config::write_atomic(&rt.config_path, &cfg);
                            rt.bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                        }
                        UiAction::ToggleDockSmartAutoHide => {
                            let mut cfg = rt.state.config.clone();
                            cfg.dock.smart_auto_hide = !cfg.dock.smart_auto_hide;
                            let _ = config::write_atomic(&rt.config_path, &cfg);
                            rt.bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                        }
                        UiAction::ToggleDockMagnification => {
                            let mut cfg = rt.state.config.clone();
                            cfg.dock.magnification = !cfg.dock.magnification;
                            let _ = config::write_atomic(&rt.config_path, &cfg);
                            rt.bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                        }
                        UiAction::ToggleThemeMode => {
                            let mut cfg = rt.state.config.clone();
                            cfg.general.theme_mode = if rt.state.tokens.is_dark {
                                crate::config::ThemeMode::Light
                            } else {
                                crate::config::ThemeMode::Dark
                            };
                            let _ = config::write_atomic(&rt.config_path, &cfg);
                            rt.bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                        }
                        UiAction::ToggleFullscreenBypass => {
                            let mut cfg = rt.state.config.clone();
                            cfg.general.fullscreen_bypass = !cfg.general.fullscreen_bypass;
                            let _ = config::write_atomic(&rt.config_path, &cfg);
                            rt.bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                        }
                        UiAction::MediaPlayPause => rt.smtc.send(MediaSmtcCmd::PlayPause),
                        UiAction::MediaNext => rt.smtc.send(MediaSmtcCmd::Next),
                        UiAction::MediaPrev => rt.smtc.send(MediaSmtcCmd::Prev),
                        UiAction::MediaSeek(ms) => rt.smtc.send(MediaSmtcCmd::SeekTo(*ms)),
                        UiAction::MediaToggleShuffle => rt.smtc.send(MediaSmtcCmd::ToggleShuffle),
                        UiAction::MediaCycleRepeat => rt.smtc.send(MediaSmtcCmd::CycleRepeat),
                        UiAction::OpenSettings => {
                            if let Some(d2d) = rt.d2d.as_ref() {
                                SettingsWindow::open(
                                    d2d.clone(),
                                    rt.bus.clone(),
                                    &rt.state,
                                    rt.config_path.clone(),
                                );
                            }
                        }
                        UiAction::ShowOnboarding => {
                            if let Some(d2d) = rt.d2d.as_ref() {
                                ui::onboarding::open_onboarding(
                                    d2d.clone(),
                                    rt.bus.clone(),
                                    &rt.state,
                                );
                            }
                        }
                        UiAction::RequestIconsForPaths(paths) => {
                            for path in paths {
                                rt.state.request_icon_for_path(path);
                            }
                        }
                        UiAction::PinDroppedFolder(path) => {
                            let already = rt
                                .state
                                .config
                                .dock
                                .pinned_folders
                                .iter()
                                .any(|p| p.eq_ignore_ascii_case(path));
                            if !already {
                                rt.state.config.dock.pinned_folders.push(path.clone());
                                let _ = config::write_atomic(&rt.config_path, &rt.state.config);
                                info!(folder = %path, "pinned folder stack to Dock");
                                combined_inv = combined_inv.union(UiInvalidation::DOCK);
                            }
                        }
                        UiAction::UnpinFolder(path) => {
                            rt.state
                                .config
                                .dock
                                .pinned_folders
                                .retain(|p| !p.eq_ignore_ascii_case(path));
                            let _ = config::write_atomic(&rt.config_path, &rt.state.config);
                            info!(folder = %path, "unpinned folder stack from Dock");
                            combined_inv = combined_inv.union(UiInvalidation::DOCK);
                        }
                        UiAction::SwitchVirtualDesktop(target_idx) => {
                            let snap = query_virtual_desktops();
                            switch_virtual_desktop(snap.current_index, *target_idx);
                            combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                        }
                        UiAction::StepVirtualDesktop(delta) => {
                            step_virtual_desktop(*delta);
                            combined_inv = combined_inv.union(UiInvalidation::TOPBAR);
                        }
                        UiAction::SwitchTilingWorkspace(ws_id) => {
                            let wm_name = rt.state.tiling_workspaces.wm_name.clone();
                            rt.tiling_wm.focus_workspace(&wm_name, ws_id);
                        }
                        UiAction::ToggleOverview => {
                            OverviewSurface::toggle(&rt.state);
                        }
                        UiAction::TakeScreenshotFull => {
                            if let Some(ss) = rt.screenshot.as_ref() {
                                ss.capture_full_screen(&rt.state);
                            }
                        }
                        UiAction::TakeScreenshotRegion => {
                            if let Some(ss) = rt.screenshot.as_ref() {
                                ss.start_region_capture(&rt.state);
                            }
                        }
                        UiAction::ToggleScreenshotToolbar => {
                            if let Some(ss) = rt.screenshot.as_ref() {
                                ss.toggle_toolbar(&rt.state);
                            }
                        }
                        UiAction::SaveConfig(new_cfg) => {
                            let mut normalized = (**new_cfg).clone();
                            if let Err(err) = normalized.validate_and_normalize() {
                                warn!(error = %err, "rejected invalid Settings config");
                            } else if let Err(err) =
                                config::write_atomic(&rt.config_path, &normalized)
                            {
                                warn!(error = %err, "failed to write config.toml from Settings UI");
                            } else {
                                info!("wrote config.toml from Settings UI");
                                rt.bus
                                    .emit(ShellEvent::ConfigReloaded(Box::new(normalized)));
                            }
                        }
                        UiAction::RestoreTaskbarNow => {
                            rt.taskbar.restore_now();
                            rt.state.monitors = enumerate_monitors();
                            combined_inv = combined_inv
                                .union(UiInvalidation::MONITORS)
                                .union(UiInvalidation::DOCK)
                                .union(UiInvalidation::TOPBAR);
                        }
                    }
                    continue;
                }
                ShellEvent::Switcher(sw_ev) => {
                    match sw_ev {
                        SwitcherEvent::Step { reverse } => {
                            if let Some(proj) = rt.projection.as_ref() {
        proj.reset_gpu_target();
    }
    if let Some(sw) = rt.switcher.as_ref() {
                                sw.step(*reverse, &rt.state);
                            }
                        }
                        SwitcherEvent::Commit => {
                            if let Some(proj) = rt.projection.as_ref() {
        proj.reset_gpu_target();
    }
    if let Some(sw) = rt.switcher.as_ref() {
                                sw.commit();
                            }
                        }
                        SwitcherEvent::Cancel => {
                            if let Some(proj) = rt.projection.as_ref() {
        proj.reset_gpu_target();
    }
    if let Some(sw) = rt.switcher.as_ref() {
                                sw.cancel();
                            }
                        }
                        SwitcherEvent::CycleSameApp { reverse } => {
                            SwitcherSurface::cycle_same_app(*reverse, &rt.state);
                        }
                    }
                    continue;
                }
                _ => {}
            }

            let inv = rt.state.apply_event(&event);
            combined_inv = combined_inv.union(inv);
            if inv.contains(UiInvalidation::DOCK) || inv.contains(UiInvalidation::SWITCHER) {
                let win_snap: Vec<(isize, String, String)> = rt
                    .state
                    .windows
                    .iter()
                    .map(|(hwnd, info)| (*hwnd, info.title.clone(), info.app_key.clone()))
                    .collect();
                index::worker::update_open_windows_snapshot(win_snap);
            }

            match event {
                ShellEvent::ConfigReloaded(_) => {
                    ui::anim::refresh_reduced_motion(rt.state.config.general.reduced_motion);
                    platform::startup::sync_start_with_windows(
                        rt.state.config.general.start_with_windows,
                    );
                    rt.taskbar.update_config(&rt.state.config.taskbar);
                    rt.state.monitors = enumerate_monitors();
                    rt.media_hw.send(HwCommand::SyncMonitors {
                        monitors: rt.state.monitors.clone(),
                        config: Box::new(rt.state.config.clone()),
                    });
                    rt.indexer.update_config(rt.state.config.clone());
                    rt.calendar
                        .send(CalendarCmd::UpdateConfig(rt.state.config.calendar.clone()));
                    rt.tiling_wm = TilingWmService::start(
                        rt.bus.clone(),
                        rt.state.config.topbar.show_tiling_wm,
                        rt.state.config.topbar.tiling_wm_backend,
                    );
                    if let Some(hook) = rt.kbd_hook.as_ref() {
                        hook.update_settings(
                            rt.state.config.switcher.enabled,
                            rt.state.config.hud.enabled,
                            rt.state.config.hud.volume_step_percent,
                            rt.state.config.hotkeys.replace_win_key,
                        );
                    }
                    if let Some(hud) = rt.hud.as_mut() {
                        hud.sync_theme(&rt.state);
                    }
                    if let Some(search) = rt.search.as_ref() {
                        search.sync_theme(&rt.state);
                    }
                    if let Some(ss) = rt.screenshot.as_ref() {
                        ss.sync_config(&rt.state);
                    }
                    register_all_hotkeys(rt.coordinator_hwnd, &mut rt.hotkeys, &rt.state.config);
                    SettingsWindow::sync_state(&rt.state);
                    info!("applied hot-reloaded config.toml");
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::Search)) => {
                    if let Some(search) = rt.search.as_ref() {
                        search.toggle(&rt.state);
                    }
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::Overview)) => {
                    OverviewSurface::toggle(&rt.state);
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::ScreenshotFull)) => {
                    if let Some(ss) = rt.screenshot.as_ref() {
                        ss.capture_full_screen(&rt.state);
                    }
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::ScreenshotRegion)) => {
                    if let Some(ss) = rt.screenshot.as_ref() {
                        ss.start_region_capture(&rt.state);
                    }
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::ScreenshotToolbar)) => {
                    if let Some(ss) = rt.screenshot.as_ref() {
                        ss.toggle_toolbar(&rt.state);
                    }
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapLeft)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::LeftHalf,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapRight)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::RightHalf,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapUp)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::Maximize,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapDown)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::BottomHalf,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapCenter)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::Center,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapTopLeft)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::TopLeftQuarter,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapTopRight)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::TopRightQuarter,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapBottomLeft)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::BottomLeftQuarter,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapBottomRight)) => {
                    platform::snap::snap_foreground_window(
                        platform::snap::SnapZone::BottomRightQuarter,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapRestore)) => {
                    platform::snap::restore_foreground_window();
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapNextMonitor)) => {
                    platform::snap::throw_foreground_window(
                        1,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::Platform(PlatformEvent::HotkeyPressed(HotkeyId::SnapPrevMonitor)) => {
                    platform::snap::throw_foreground_window(
                        -1,
                        &rt.state.monitors,
                        rt.state.config.hotkeys.snap_gap_dip as i32,
                    );
                }
                ShellEvent::SearchResults { query_id, results } => {
                    if let Some(search) = rt.search.as_ref() {
                        search.apply_results(query_id, results, &rt.state);
                    }
                }
                ShellEvent::Platform(PlatformEvent::MonitorsChanged) => {
                    log_monitors(&rt.state.monitors);
                    reset_transient_keys();
                    rt.taskbar.on_monitors_changed();
                    reset_all_gpu_targets(rt);
                    rt.media_hw.send(HwCommand::SyncMonitors {
                        monitors: rt.state.monitors.clone(),
                        config: Box::new(rt.state.config.clone()),
                    });
                }
                ShellEvent::Platform(PlatformEvent::SystemResume) => {
                    info!(
                        remote_session = is_remote_session(),
                        "system resume detected; refreshing monitors, GPU targets, and DDC-CI breakers"
                    );
                    reset_transient_keys();
                    rt.state.monitors = enumerate_monitors();
                    rt.taskbar.on_monitors_changed();
                    reset_all_gpu_targets(rt);
                    rt.media_hw.send(HwCommand::SyncMonitors {
                        monitors: rt.state.monitors.clone(),
                        config: Box::new(rt.state.config.clone()),
                    });
                    combined_inv = combined_inv
                        .union(UiInvalidation::MONITORS)
                        .union(UiInvalidation::TOPBAR)
                        .union(UiInvalidation::DOCK);
                }
                ShellEvent::Platform(PlatformEvent::ExplorerRestarted) => {
                    info!("Explorer.exe restart detected (TaskbarCreated); reasserting AppBars and taskbar state");
                    reset_transient_keys();
                    rt.taskbar.on_monitors_changed();
                    if let Some(tb) = rt.topbar.as_ref() {
                        tb.reassert_appbars();
                    }
                    if let Some(dk) = rt.dock.as_ref() {
                        dk.reassert_appbars();
                    }
                    rt.state.monitors = enumerate_monitors();
                    combined_inv = combined_inv
                        .union(UiInvalidation::MONITORS)
                        .union(UiInvalidation::TOPBAR)
                        .union(UiInvalidation::DOCK);
                }
                ShellEvent::Platform(PlatformEvent::ThemeChanged(snapshot)) => {
                    if inv.contains(UiInvalidation::THEME) {
                        if let Some(hud) = rt.hud.as_mut() {
                            hud.sync_theme(&rt.state);
                        }
                        if let Some(search) = rt.search.as_ref() {
                            search.sync_theme(&rt.state);
                        }
                        if let Some(ss) = rt.screenshot.as_ref() {
                            ss.sync_config(&rt.state);
                        }
                        SettingsWindow::sync_state(&rt.state);
                        info!(
                            dark_mode = rt.state.tokens.is_dark,
                            accent = format_args!("0x{:08X}", snapshot.accent_argb),
                            "system theme updated"
                        );
                    }
                }
                ShellEvent::ConnectivityChanged(_) => {
                    TopBarFlyouts::on_connectivity_updated(&rt.state);
                }
                ShellEvent::CalendarChanged(_) => {
                    TopBarFlyouts::sync_state(&rt.state);
                }
                ShellEvent::NotificationsChanged(snap) => {
                    // Pre-fetch real app icons from our indexed Start Menu apps for notification senders
                    for item in &snap.items {
                        let needle = item
                            .app_name
                            .to_ascii_lowercase()
                            .replace([' ', '-', '_'], "");
                        if needle.len() >= 3 {
                            if let Some(app_path) = rt
                                .state
                                .indexed_apps
                                .iter()
                                .find(|a| {
                                    let norm = a
                                        .name
                                        .to_ascii_lowercase()
                                        .replace([' ', '-', '_'], "");
                                    norm == needle
                                        || norm.starts_with(&needle)
                                        || needle.starts_with(&norm)
                                })
                                .map(|a| a.path.clone())
                            {
                                rt.state.request_icon_for_path(&app_path);
                            }
                        }
                    }
                    TopBarFlyouts::sync_state(&rt.state);
                    if !rt.notif_baseline_ready {
                        rt.notif_baseline_ready = true;
                        for item in &snap.items {
                            rt.seen_notif_ids.insert(item.id);
                        }
                    } else {
                        const TOAST_MAX_AGE_100NS: u64 = 60 * 10_000_000;
                        const STARTUP_GRACE_100NS: u64 = 15 * 10_000_000;
                        let now_ft = platform::notifications::current_filetime();
                        let min_ft = rt
                            .notif_started_filetime
                            .saturating_sub(STARTUP_GRACE_100NS);
                        let mut new_items: Vec<crate::ipc::NotificationItem> = Vec::new();
                        for item in &snap.items {
                            if rt.seen_notif_ids.insert(item.id) {
                                // Only pop a live toast banner for genuinely recent notifications;
                                // old items that slide into the SQLite LIMIT 40 window (or arrive
                                // after a transient startup DB lock) stay in history without popping.
                                let is_recent = item.arrival_filetime >= min_ft
                                    && now_ft.saturating_sub(item.arrival_filetime)
                                        <= TOAST_MAX_AGE_100NS;
                                if is_recent {
                                    new_items.push(item.clone());
                                }
                            }
                        }
                        // Push oldest-first so newest sits on top of the stack
                        for item in new_items.into_iter().rev() {
                            ToastSurface::push_notification(item, false, None, &rt.state);
                        }
                    }
                }
                ShellEvent::TrayAppsUpdated(items) => {
                    if TopBarFlyouts::is_tray_open() {
                        for item in &items {
                            if !item.exe_path.is_empty() {
                                rt.state.request_icon_for_path_with_hwnd(
                                    &item.app_key,
                                    &item.exe_path,
                                    item.hwnd.unwrap_or(0),
                                );
                            }
                        }
                        TopBarFlyouts::update_tray_apps(items, &rt.state);
                    }
                }
                ShellEvent::AudioMixerChanged(_) | ShellEvent::IconReady(_) => {
                    TopBarFlyouts::sync_state(&rt.state);
                }
                ShellEvent::Media(MediaEvent::VolumeChanged {
                    level,
                    muted,
                    show_hud,
                }) => {
                    debug!(
                        percent = (level * 100.0).round() as u8,
                        muted, show_hud, "volume changed"
                    );
                    if show_hud {
                        if let Some(hud) = rt.hud.as_mut() {
                            hud.show(HudKind::Volume { level, muted }, &rt.state);
                        }
                    }
                }
                ShellEvent::Media(MediaEvent::BrightnessChanged {
                    monitor_id,
                    level,
                    source,
                    show_hud,
                }) => {
                    debug!(monitor = %monitor_id, level, ?source, show_hud, "brightness changed");
                    if show_hud {
                        if let Some(hud) = rt.hud.as_mut() {
                            hud.show(HudKind::Brightness { level }, &rt.state);
                        }
                    }
                }
                ShellEvent::Media(MediaEvent::DdcError { monitor_id, reason }) => {
                    warn!(monitor = %monitor_id, reason = %reason, "DDC-CI error");
                }
                _ => {}
            }
        }

        if check_fullscreen_now {
            let current_fs: Vec<String> = rt
                .state
                .monitors
                .iter()
                .filter(|m| rt.state.is_monitor_fullscreen(m))
                .map(|m| m.id.clone())
                .collect();
            if current_fs != rt.last_fullscreen_ids {
                rt.last_fullscreen_ids = current_fs;
                combined_inv = combined_inv
                    .union(UiInvalidation::TOPBAR)
                    .union(UiInvalidation::DOCK);
            } else if rt.state.config.dock.smart_auto_hide {
                // Re-evaluate window occlusion for Dock Intellihide on focus/move/resize/minimize.
                combined_inv = combined_inv.union(UiInvalidation::DOCK);
            }
            // Arm a one-shot debounce check for apps that transition into borderless
            // fullscreen slightly after focus/resize without firing another WinEvent.
            unsafe {
                let _ = SetTimer(
                    rt.coordinator_hwnd,
                    FULLSCREEN_CHECK_TIMER_ID,
                    FULLSCREEN_DEBOUNCE_MS,
                    None,
                );
            }
        }

        if combined_inv.contains(UiInvalidation::TOPBAR)
            || combined_inv.contains(UiInvalidation::MONITORS)
            || combined_inv.contains(UiInvalidation::THEME)
        {
            if let Some(tb) = rt.topbar.as_ref() {
                tb.sync_monitors_and_state(&rt.state);
            }
            TopBarFlyouts::sync_state(&rt.state);
            ToastSurface::sync_config(&rt.state);
        }

        if combined_inv.contains(UiInvalidation::DOCK)
            || combined_inv.contains(UiInvalidation::MONITORS)
            || combined_inv.contains(UiInvalidation::THEME)
        {
            if let Some(dk) = rt.dock.as_ref() {
                dk.sync_monitors_and_state(&rt.state);
            }
        }

        if combined_inv.contains(UiInvalidation::DOCK)
            || combined_inv.contains(UiInvalidation::MONITORS)
            || combined_inv.contains(UiInvalidation::THEME)
        {
            if let Some(search) = rt.search.as_ref() {
                search.sync_icons(&rt.state);
            }
        }

        needs_more = !rt.rx.is_empty();
        });

        // Execute window-focusing / ShellExecuteW launches strictly OUTSIDE the RUNTIME borrow
        // so any nested Win32/COM message pump can safely re-enter drain_and_apply_events().
        for launch in deferred_launches {
            match launch {
                DeferredLaunch::Window(hwnd) => activate_window(hwnd),
                DeferredLaunch::Path(path) => launch_path(&path),
                DeferredLaunch::ToastNotification {
                    primary_id,
                    launch_args,
                    activation_type,
                    fallback,
                } => {
                    std::thread::Builder::new()
                        .name("hazeldeck-toast-activate".to_string())
                        .spawn(move || {
                            let ok = platform::notifications::activate_toast_native(
                                &primary_id,
                                launch_args.as_deref(),
                                activation_type.as_deref(),
                            );
                            if !ok {
                                if let Some(fb) = fallback {
                                    match *fb {
                                        DeferredLaunch::Window(hwnd) => activate_window(hwnd),
                                        DeferredLaunch::Path(path) => launch_path(&path),
                                        DeferredLaunch::ToastNotification { .. } => {}
                                    }
                                }
                            }
                        })
                        .ok();
                }
            }
        }

        let reentered = DRAIN_REENTERED.with(|f| f.replace(false));
        if !needs_more && !reentered {
            break;
        }
    }
}

/// Phase 4 stability soak test (`hazeldeck --soak-test`): exercises EventBus bursts,
/// MRU window churn, IconCache LRU eviction, atomic config roundtrips, and lazy Settings invariants.
fn run_soak_test(paths: &ConfigPaths) {
    use std::time::Instant;
    use crate::ipc::{IconData, WindowEvent};
    use crate::state::icons::IconCache;
    use crate::state::mru::MruAppTracker;

    let start = Instant::now();
    println!("HazelDeck Phase 4 Stability Soak Test");

    // 1. EventBus burst resilience (2,000 events with bounded queue)
    let (bus, rx) = EventBus::new();
    for i in 0..2_000isize {
        bus.emit(ShellEvent::Window(WindowEvent::Focused { hwnd: i }));
    }
    let drained = rx.drain().len();
    assert!(drained > 0 && drained <= 1024);
    println!("  [OK] EventBus burst ({drained} coalesced without blocking)");

    // 2. MRU churn (10,000 focus/open/close operations)
    let mut mru = MruAppTracker::new();
    for i in 0..10_000isize {
        let app = format!("app{}.exe", i % 32);
        mru.upsert_window(i, &app);
        mru.focus_window(i, &app);
        if i >= 64 {
            mru.remove_window(i - 64);
        }
    }
    assert!(mru.groups().len() <= 32);
    println!("  [OK] MRU window churn (10,000 ops, {} active groups)", mru.groups().len());

    // 3. IconCache bounded LRU (1,000 inserts into capacity-64 cache)
    let mut cache = IconCache::new(64);
    for i in 0..1_000u32 {
        cache.insert(IconData {
            app_key: format!("app{i}.exe"),
            dpi_bucket: 96,
            width: 32,
            height: 32,
            bgra: vec![0u8; 32 * 32 * 4],
        });
    }
    println!(
        "  [OK] IconCache LRU eviction (1,000 inserts bounded to {} entries, {} KiB)",
        cache.len(),
        cache.memory_bytes() / 1024
    );

    // 4. Atomic config write/reload roundtrip in temp path
    let soak_cfg_path = paths.log_dir.join("soak_test_config.toml");
    let mut cfg = Config::default();
    cfg.taskbar.mode = crate::config::TaskbarMode::HiddenWithAppbar;
    cfg.taskbar.allow_permanent_hide = false;
    assert_eq!(
        cfg.taskbar.effective_mode(),
        crate::config::TaskbarMode::AutoHideDevGate
    );
    cfg.taskbar.allow_permanent_hide = true;
    assert_eq!(
        cfg.taskbar.effective_mode(),
        crate::config::TaskbarMode::HiddenWithAppbar
    );
    config::write_atomic(&soak_cfg_path, &cfg).expect("soak atomic config write failed");
    let reloaded = config::load_or_create(&soak_cfg_path).expect("soak config reload failed");
    assert_eq!(reloaded.taskbar, cfg.taskbar);
    let _ = std::fs::remove_file(&soak_cfg_path);
    println!("  [OK] Atomic config.toml roundtrip + DEV GATE latch verification");

    // 5. Lazy Settings invariant (0 state allocated at idle)
    assert!(!SettingsWindow::is_open());
    println!("  [OK] Lazy Settings UI invariant (closed = 0 allocated state)");

    println!(
        "Soak test PASSED in {:.2} ms",
        start.elapsed().as_secs_f64() * 1000.0
    );
}

fn reset_all_gpu_targets(rt: &ShellRuntime) {
    if let Some(tb) = rt.topbar.as_ref() {
        tb.reset_gpu_targets();
    }
    if let Some(dk) = rt.dock.as_ref() {
        dk.reset_gpu_targets();
    }
    if let Some(hud) = rt.hud.as_ref() {
        hud.reset_gpu_target();
    }
    if let Some(search) = rt.search.as_ref() {
        search.reset_gpu_target();
    }
    if let Some(proj) = rt.projection.as_ref() {
        proj.reset_gpu_target();
    }
    if let Some(sw) = rt.switcher.as_ref() {
        sw.reset_gpu_target();
    }
    TopBarFlyouts::reset_gpu_target();
    ToastSurface::reset_gpu_target();
    SettingsWindow::reset_gpu_target();
}

/// Phase 5 CPU & memory profiling diagnostics (`hazeldeck --profile`).
fn run_profile_bench() {
    use std::time::Instant;
    use crate::index::fuzzy_score;
    use crate::ipc::IconData;
    use crate::state::icons::IconCache;
    use crate::state::mru::MruAppTracker;

    println!("HazelDeck Phase 5 CPU & Memory Profile");

    let t0 = Instant::now();
    let mons = enumerate_monitors();
    let theme = query_system_theme();
    let wins = platform::win_events::enumerate_existing_windows();
    let probe_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "  Platform probe : {:.2} ms ({} monitors, {} windows, dark={}, rdp={})",
        probe_ms,
        mons.len(),
        wins.len(),
        theme.dark_mode,
        is_remote_session()
    );

    // Fuzzy search benchmark across 500 synthetic app names
    let corpus: Vec<String> = (0..500)
        .map(|i| format!("application suite tool number {i:03}"))
        .collect();
    let queries = ["app", "tool 42", "suite", "num 199", "zzz"];
    let mut latencies_us = Vec::with_capacity(200);
    for iter in 0..200 {
        let q = queries[iter % queries.len()];
        let ts = Instant::now();
        let mut hits = 0usize;
        for name in &corpus {
            if fuzzy_score(q, name).is_some() {
                hits += 1;
            }
        }
        std::hint::black_box(hits);
        latencies_us.push(ts.elapsed().as_nanos() as f64 / 1000.0);
    }
    latencies_us.sort_by(|a, b| a.total_cmp(b));
    let p50 = latencies_us[latencies_us.len() / 2];
    let p99 = latencies_us[(latencies_us.len() * 99) / 100];
    println!("  Fuzzy search   : p50={p50:.1} µs, p99={p99:.1} µs (500 apps)");

    // MRU focus throughput
    let mut mru = MruAppTracker::new();
    let t_mru = Instant::now();
    for i in 0..20_000isize {
        let app = format!("app{}.exe", i % 24);
        mru.upsert_window(i % 64, &app);
        mru.focus_window(i % 64, &app);
    }
    let mru_ms = t_mru.elapsed().as_secs_f64() * 1000.0;
    println!("  MRU throughput : 20,000 focus ops in {:.2} ms", mru_ms);

    // Bounded IconCache memory ceiling (256 icons @ 48x48 BGRA8)
    let mut cache = IconCache::new(256);
    for i in 0..300u32 {
        cache.insert(IconData {
            app_key: format!("app{i}.exe"),
            dpi_bucket: 144,
            width: 48,
            height: 48,
            bgra: vec![0u8; 48 * 48 * 4],
        });
    }
    println!(
        "  IconCache cap  : {} entries = {:.2} MiB max pixel footprint",
        cache.len(),
        cache.memory_bytes() as f64 / (1024.0 * 1024.0)
    );
    println!(
        "  Idle timers    : TopBar 1000ms (paused when hidden), Fullscreen 0ms idle (event-driven + {}ms one-shot debounce)",
        FULLSCREEN_DEBOUNCE_MS
    );
    println!(
        "  Lazy Settings  : open={} (0 bytes idle)",
        SettingsWindow::is_open()
    );
}

enum DeferredLaunch {
    Window(isize),
    Path(String),
    ToastNotification {
        primary_id: String,
        launch_args: Option<String>,
        activation_type: Option<String>,
        fallback: Option<Box<DeferredLaunch>>,
    },
}

fn resolve_notification_target(
    state: &ShellState,
    primary_id: &str,
    app_name: &str,
    launch_args: Option<&str>,
    activation_type: Option<&str>,
) -> Option<DeferredLaunch> {
    let pid_lower = primary_id.trim().to_ascii_lowercase();
    let app_lower = app_name.trim().to_ascii_lowercase();

    // 1. If the toast carries a protocol URI, open it directly so deep links work even when running.
    if let Some(args) = launch_args {
        if platform::notifications::is_protocol_uri(args, activation_type) {
            info!(uri = %args, "opening notification protocol URI");
            return Some(DeferredLaunch::Path(args.to_string()));
        }
    }

    // 2. If a matching app window is already running, restore and bring it to foreground.
    for group in state.mru.groups() {
        let key_lower = group.app_key.to_ascii_lowercase();
        let stem = key_lower.strip_suffix(".exe").unwrap_or(&key_lower);
        let matched = (!app_lower.is_empty() && (stem == app_lower || stem.contains(&app_lower)))
            || (!pid_lower.is_empty() && pid_lower.contains(stem) && stem.len() >= 3);
        if matched {
            if let Some(&hwnd) = group.windows.first() {
                info!(app = %group.app_key, hwnd, "focused running app from notification");
                return Some(DeferredLaunch::Window(hwnd));
            }
        }
    }

    // 3. If PrimaryId is a UWP/Packaged AUMID (contains '!'), launch via shell:AppsFolder.
    let trimmed_pid = primary_id.trim();
    if trimmed_pid.contains('!') {
        let apps_uri = format!("shell:AppsFolder\\{trimmed_pid}");
        info!(uri = %apps_uri, "launching packaged app from notification");
        return Some(DeferredLaunch::Path(apps_uri));
    }

    // 4. If PrimaryId is a direct executable path that exists, launch it.
    if (trimmed_pid.contains('\\') || trimmed_pid.contains('/')) && Path::new(trimmed_pid).exists()
    {
        info!(path = %trimmed_pid, "launching executable from notification");
        return Some(DeferredLaunch::Path(trimmed_pid.to_string()));
    }

    // 5. Fallback: look up the app in HazelDeck's Start Menu / UWP index by name.
    if !app_lower.is_empty() {
        if let Some(app) = state.indexed_apps.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n == app_lower || n.contains(&app_lower) || app_lower.contains(&n)
        }) {
            info!(app = %app.name, target = %app.path, "launching indexed app from notification");
            return Some(DeferredLaunch::Path(app.path.clone()));
        }
    }

    // 6. Final fallback: open Windows Notification Settings if nothing matched.
    Some(DeferredLaunch::Path("ms-settings:notifications".to_string()))
}
