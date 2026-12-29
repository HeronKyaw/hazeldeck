use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum SchemaError {
    #[error("unsupported config schema_version {0} (expected {CURRENT_SCHEMA_VERSION})")]
    UnsupportedVersion(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    pub general: GeneralConfig,
    pub hotkeys: HotkeysConfig,
    pub taskbar: TaskbarConfig,
    pub monitors: MonitorsConfig,
    pub hud: HudConfig,
    pub media_hw: MediaHwConfig,
    pub search: SearchConfig,
    pub dock: DockConfig,
    pub topbar: TopbarConfig,
    pub switcher: SwitcherConfig,
    pub notifications: NotificationsConfig,
    pub calendar: CalendarConfig,
    pub daily_log: DailyLogConfig,
    pub theme: ThemeConfig,
    pub overview: OverviewConfig,
    pub screenshot: ScreenshotConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            schema_version: CURRENT_SCHEMA_VERSION,
            general: GeneralConfig::default(),
            hotkeys: HotkeysConfig::default(),
            taskbar: TaskbarConfig::default(),
            monitors: MonitorsConfig::default(),
            hud: HudConfig::default(),
            media_hw: MediaHwConfig::default(),
            search: SearchConfig::default(),
            dock: DockConfig::default(),
            topbar: TopbarConfig::default(),
            switcher: SwitcherConfig::default(),
            notifications: NotificationsConfig::default(),
            calendar: CalendarConfig::default(),
            daily_log: DailyLogConfig::default(),
            theme: ThemeConfig::default(),
            overview: OverviewConfig::default(),
            screenshot: ScreenshotConfig::default(),
        }
    }
}

impl Config {
    pub fn validate_and_normalize(&mut self) -> Result<(), SchemaError> {
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(SchemaError::UnsupportedVersion(self.schema_version));
        }

        self.monitors.topbar_height_dip = self.monitors.topbar_height_dip.clamp(24, 64);
        self.monitors.dock_height_dip = self.monitors.dock_height_dip.clamp(36, 96);
        self.hud.timeout_ms = self.hud.timeout_ms.clamp(300, 10_000);
        self.hud.volume_step_percent = self.hud.volume_step_percent.clamp(1, 25);
        self.hud.brightness_step_percent = self.hud.brightness_step_percent.clamp(1, 25);

        self.media_hw.ddc_timeout_ms = self.media_hw.ddc_timeout_ms.clamp(50, 2_000);
        self.media_hw.ddc_max_consecutive_failures =
            self.media_hw.ddc_max_consecutive_failures.clamp(1, 20);
        self.media_hw.ddc_cooldown_ms = self.media_hw.ddc_cooldown_ms.clamp(10, 1_000);

        for ov in &mut self.monitors.overrides {
            ov.ddc_min_brightness = ov.ddc_min_brightness.min(100);
            ov.ddc_max_brightness = ov.ddc_max_brightness.clamp(ov.ddc_min_brightness, 100);
        }

        self.search.max_results_rendered = self.search.max_results_rendered.clamp(1, 24);
        self.search.max_results_per_category = self.search.max_results_per_category.clamp(1, 16);
        self.search.debounce_ms = self.search.debounce_ms.clamp(0, 500);
        self.search.file_index.max_indexed_files =
            self.search.file_index.max_indexed_files.clamp(100, 500_000);
        self.search.file_index.max_depth = self.search.file_index.max_depth.clamp(1, 16);

        self.dock.icon_size_dip = self.dock.icon_size_dip.clamp(24, 72);
        self.dock.magnification_scale = self.dock.magnification_scale.clamp(1.0, 2.0);
        self.switcher.icon_size_dip = self.switcher.icon_size_dip.clamp(32, 96);
        self.calendar.refresh_interval_minutes =
            self.calendar.refresh_interval_minutes.clamp(1, 1440);
        self.daily_log.default_working_hours =
            self.daily_log.default_working_hours.clamp(0.5, 24.0);
        self.theme.opacity = self.theme.opacity.clamp(0.3, 1.0);
        self.theme.corner_radius_dip = self.theme.corner_radius_dip.clamp(0.0, 24.0);
        self.theme.dock_spacing_dip = self.theme.dock_spacing_dip.clamp(4.0, 24.0);
        self.screenshot.thumbnail_timeout_ms =
            self.screenshot.thumbnail_timeout_ms.clamp(1500, 30_000);
        self.screenshot.shadow_padding_px = self.screenshot.shadow_padding_px.clamp(0, 64);

        Ok(())
    }

    pub fn is_ddc_opted_out(&self, device_id: &str, gdi_name: &str) -> bool {
        if !self.media_hw.ddc_ci_enabled {
            return true;
        }
        if self
            .media_hw
            .ddc_opt_out_monitors
            .iter()
            .any(|id| id.eq_ignore_ascii_case(device_id) || id.eq_ignore_ascii_case(gdi_name))
        {
            return true;
        }
        if let Some(ov) = self.monitors.find_override(device_id, gdi_name) {
            if !ov.ddc_ci_enabled || ov.brightness_backend == BrightnessBackend::Disabled {
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReducedMotionMode {
    System,
    Always,
    Never,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeneralConfig {
    pub log_level: String,
    pub theme_mode: ThemeMode,
    pub backdrop: BackdropMode,
    pub fullscreen_bypass: bool,
    pub start_with_windows: bool,
    pub onboarding_completed: bool,
    pub reduced_motion: ReducedMotionMode,
}

impl Default for GeneralConfig {
    fn default() -> Self {
        Self {
            log_level: "info".to_string(),
            theme_mode: ThemeMode::System,
            backdrop: BackdropMode::Mica,
            fullscreen_bypass: true,
            start_with_windows: false,
            onboarding_completed: false,
            reduced_motion: ReducedMotionMode::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackdropMode {
    Mica,
    Acrylic,
    Solid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeysConfig {
    pub recovery: String,
    pub search: String,
    pub overview: String,
    pub switcher_same_app: String,
    pub screenshot_fullscreen: String,
    pub screenshot_region: String,
    pub screenshot_toolbar: String,
    pub snap_left: String,
    pub snap_right: String,
    pub snap_up: String,
    pub snap_down: String,
    pub snap_center: String,
    pub snap_top_left: String,
    pub snap_top_right: String,
    pub snap_bottom_left: String,
    pub snap_bottom_right: String,
    pub snap_restore: String,
    pub snap_next_monitor: String,
    pub snap_prev_monitor: String,
    /// Outer/inner gap in DIPs when snapping windows with HazelDeck shortcuts.
    pub snap_gap_dip: u32,
    /// Snap dragged resizable windows when released near a monitor edge or corner.
    pub snap_drag_zones: bool,
    /// Intercept solo Windows key taps to open Spotlight Search instead of the Start Menu
    /// (preserves all Win+<key> shortcuts such as Win+D, Win+E, Win+Shift+S).
    pub replace_win_key: bool,
}

impl Default for HotkeysConfig {
    fn default() -> Self {
        Self {
            recovery: "Ctrl+Alt+Shift+R".to_string(),
            search: "Alt+Space".to_string(),
            overview: "Ctrl+Alt+Tab".to_string(),
            switcher_same_app: "Alt+Grave".to_string(),
            screenshot_fullscreen: "Win+Shift+3".to_string(),
            screenshot_region: "Win+Shift+4".to_string(),
            screenshot_toolbar: "Win+Shift+5".to_string(),
            snap_left: "Ctrl+Alt+Left".to_string(),
            snap_right: "Ctrl+Alt+Right".to_string(),
            snap_up: "Ctrl+Alt+Up".to_string(),
            snap_down: "Ctrl+Alt+Down".to_string(),
            snap_center: "Ctrl+Alt+C".to_string(),
            snap_top_left: "Ctrl+Alt+U".to_string(),
            snap_top_right: "Ctrl+Alt+I".to_string(),
            snap_bottom_left: "Ctrl+Alt+J".to_string(),
            snap_bottom_right: "Ctrl+Alt+K".to_string(),
            snap_restore: "Ctrl+Alt+Backspace".to_string(),
            snap_next_monitor: "Ctrl+Alt+Shift+Right".to_string(),
            snap_prev_monitor: "Ctrl+Alt+Shift+Left".to_string(),
            snap_gap_dip: 8,
            snap_drag_zones: true,
            replace_win_key: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarMode {
    AutoHideDevGate,
    HiddenWithAppbar,
    Untouched,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskbarConfig {
    pub mode: TaskbarMode,
    pub allow_permanent_hide: bool,
    pub restore_on_exit: bool,
    pub restore_on_panic: bool,
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            mode: TaskbarMode::AutoHideDevGate,
            allow_permanent_hide: false,
            restore_on_exit: true,
            restore_on_panic: true,
        }
    }
}

impl TaskbarConfig {
    /// Enforces the Phase 3+ DEV GATE: permanent hide cannot activate unless
    /// `allow_permanent_hide` is explicitly enabled.
    pub fn effective_mode(&self) -> TaskbarMode {
        match self.mode {
            TaskbarMode::HiddenWithAppbar if !self.allow_permanent_hide => {
                TaskbarMode::AutoHideDevGate
            }
            other => other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayTarget {
    Focused,
    Cursor,
    Primary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurfacePlacement {
    All,
    Primary,
    Active,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrightnessBackend {
    Auto,
    Wmi,
    DdcCi,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorsConfig {
    pub active_overlay_target: OverlayTarget,
    pub default_topbar: SurfacePlacement,
    pub default_dock: SurfacePlacement,
    pub topbar_height_dip: u32,
    pub dock_height_dip: u32,
    pub dock_edge: DockEdge,
    pub overrides: Vec<MonitorOverride>,
}

impl Default for MonitorsConfig {
    fn default() -> Self {
        Self {
            active_overlay_target: OverlayTarget::Cursor,
            default_topbar: SurfacePlacement::All,
            default_dock: SurfacePlacement::Primary,
            topbar_height_dip: 32,
            dock_height_dip: 56,
            dock_edge: DockEdge::Bottom,
            overrides: Vec::new(),
        }
    }
}

impl MonitorsConfig {
    pub fn find_override(&self, device_id: &str, gdi_name: &str) -> Option<&MonitorOverride> {
        self.overrides.iter().find(|ov| {
            ov.id
                .as_deref()
                .is_some_and(|id| id.eq_ignore_ascii_case(device_id))
                || ov
                    .name
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(gdi_name))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MonitorOverride {
    pub id: Option<String>,
    pub name: Option<String>,
    pub enabled: bool,
    pub topbar: Option<bool>,
    pub dock: Option<bool>,
    pub dock_edge: Option<DockEdge>,
    pub ddc_ci_enabled: bool,
    pub brightness_backend: BrightnessBackend,
    pub ddc_min_brightness: u8,
    pub ddc_max_brightness: u8,
}

impl Default for MonitorOverride {
    fn default() -> Self {
        Self {
            id: None,
            name: None,
            enabled: true,
            topbar: None,
            dock: None,
            dock_edge: None,
            ddc_ci_enabled: true,
            brightness_backend: BrightnessBackend::Auto,
            ddc_min_brightness: 0,
            ddc_max_brightness: 100,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HudPosition {
    BottomCenter,
    TopRight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HudConfig {
    pub enabled: bool,
    pub click_through: bool,
    /// When true, hides the Volume/Brightness HUD on monitors running a fullscreen app.
    pub suppress_in_fullscreen: bool,
    pub timeout_ms: u32,
    pub position: HudPosition,
    pub volume_step_percent: u8,
    pub brightness_step_percent: u8,
}

impl Default for HudConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            click_through: true,
            suppress_in_fullscreen: false,
            timeout_ms: 1400,
            position: HudPosition::BottomCenter,
            volume_step_percent: 2,
            brightness_step_percent: 5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MediaHwConfig {
    pub ddc_ci_enabled: bool,
    pub ddc_timeout_ms: u32,
    pub ddc_max_consecutive_failures: u32,
    pub ddc_cooldown_ms: u32,
    pub ddc_opt_out_monitors: Vec<String>,
}

impl Default for MediaHwConfig {
    fn default() -> Self {
        Self {
            ddc_ci_enabled: true,
            ddc_timeout_ms: 250,
            ddc_max_consecutive_failures: 3,
            ddc_cooldown_ms: 50,
            ddc_opt_out_monitors: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileIndexProvider {
    Builtin,
    EverythingSdk,
    WindowsSearch,
    Disabled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchConfig {
    pub max_results_rendered: usize,
    pub max_results_per_category: usize,
    pub debounce_ms: u32,
    pub enable_math: bool,
    pub enable_system_actions: bool,
    pub enable_uwp_apps: bool,
    pub enable_clipboard_history: bool,
    pub enable_web_search: bool,
    pub enable_shell_runner: bool,
    pub file_index: FileIndexConfig,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            max_results_rendered: 8,
            max_results_per_category: 5,
            debounce_ms: 25,
            enable_math: true,
            enable_system_actions: true,
            enable_uwp_apps: true,
            enable_clipboard_history: true,
            enable_web_search: true,
            enable_shell_runner: true,
            file_index: FileIndexConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FileIndexConfig {
    pub enabled: bool,
    pub provider: FileIndexProvider,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub exclude_extensions: Vec<String>,
    pub max_indexed_files: usize,
    pub max_depth: usize,
    pub scan_throttle_ms: u32,
    pub rescan_interval_mins: u32,
}

impl Default for FileIndexConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            provider: FileIndexProvider::Builtin,
            include_paths: vec![
                "%USERPROFILE%\\Desktop".to_string(),
                "%USERPROFILE%\\Documents".to_string(),
                "%USERPROFILE%\\Downloads".to_string(),
            ],
            exclude_paths: vec![
                "node_modules".to_string(),
                ".git".to_string(),
                "target".to_string(),
                ".venv".to_string(),
                "AppData".to_string(),
            ],
            exclude_extensions: vec![
                "tmp".to_string(),
                "log".to_string(),
                "lock".to_string(),
                "pdb".to_string(),
            ],
            max_indexed_files: 50_000,
            max_depth: 6,
            scan_throttle_ms: 5,
            rescan_interval_mins: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockPinOverride {
    /// Target executable filename (e.g. "code.exe") or full path to match.
    pub target: String,
    /// Optional custom display label in Dock tooltip and menu.
    pub label: Option<String>,
    /// Optional path to a custom `.ico` or `.png` icon file.
    pub icon_path: Option<String>,
    /// Optional CLI arguments passed when launching from the Dock.
    pub args: Option<String>,
    /// Optional working directory when launching from the Dock.
    pub working_dir: Option<String>,
}

impl Default for DockPinOverride {
    fn default() -> Self {
        Self {
            target: String::new(),
            label: None,
            icon_path: None,
            args: None,
            working_dir: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DockConfig {
    pub pinned_apps: Vec<String>,
    /// Pinned folders shown on the right side of the Dock as clickable recent-file stacks.
    pub pinned_folders: Vec<String>,
    /// Optional per-app overrides (custom icons, labels, CLI flags, working dirs).
    pub pin_overrides: Vec<DockPinOverride>,
    pub icon_size_dip: u32,
    pub magnification: bool,
    pub magnification_scale: f32,
    pub hover_preview_delay_ms: u32,
    pub auto_hide: bool,
    /// Intellihide: hide the Dock only when a window overlaps or is maximized on that monitor.
    pub smart_auto_hide: bool,
    pub show_running_divider: bool,
    pub show_recycle_bin: bool,
    pub show_badges: bool,
    pub show_progress: bool,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            pinned_apps: Vec::new(),
            pinned_folders: Vec::new(),
            pin_overrides: Vec::new(),
            icon_size_dip: 42,
            magnification: true,
            magnification_scale: 1.38,
            hover_preview_delay_ms: 220,
            auto_hide: false,
            smart_auto_hide: false,
            show_running_divider: true,
            show_recycle_bin: true,
            show_badges: true,
            show_progress: true,
        }
    }
}

impl DockConfig {
    pub fn find_pin_override(&self, app_key: &str, exe_path: &str) -> Option<&DockPinOverride> {
        self.pin_overrides.iter().find(|ov| {
            !ov.target.is_empty()
                && (ov.target.eq_ignore_ascii_case(app_key)
                    || ov.target.eq_ignore_ascii_case(exe_path))
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TopbarItem {
    Media,
    Cpu,
    Ram,
    NetSpeed,
    Weather,
    Search,
    Tray,
    Vpn,
    Wifi,
    Language,
    Battery,
    ControlCenter,
    Todo,
    Notifications,
}

pub fn default_topbar_right_items() -> Vec<TopbarItem> {
    vec![
        TopbarItem::Media,
        TopbarItem::Cpu,
        TopbarItem::Ram,
        TopbarItem::NetSpeed,
        TopbarItem::Weather,
        TopbarItem::Search,
        TopbarItem::Tray,
        TopbarItem::Vpn,
        TopbarItem::Wifi,
        TopbarItem::Language,
        TopbarItem::Battery,
        TopbarItem::ControlCenter,
        TopbarItem::Notifications,
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TilingWmBackend {
    Auto,
    GlazeWm,
    Komorebi,
    Disabled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BatteryDisplayStyle {
    Beside,
    Inside,
    IconOnly,
    PercentOnly,
}

#[allow(dead_code)]
impl BatteryDisplayStyle {
    pub const ALL: [Self; 4] = [Self::Beside, Self::Inside, Self::IconOnly, Self::PercentOnly];

    pub fn label(self) -> &'static str {
        match self {
            Self::Beside => "Beside",
            Self::Inside => "Inside",
            Self::IconOnly => "Icon Only",
            Self::PercentOnly => "Text Only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TopbarConfig {
    pub clock_format: String,
    pub show_system_menu: bool,
    pub show_active_app: bool,
    pub show_window_title: bool,
    pub show_virtual_desktops: bool,
    pub show_tiling_wm: bool,
    pub tiling_wm_backend: TilingWmBackend,
    pub show_media: bool,
    pub show_cpu: bool,
    pub show_ram: bool,
    pub show_net_speed: bool,
    pub show_weather: bool,
    pub weather_location: String,
    pub show_search_button: bool,
    pub show_tray: bool,
    pub show_wifi: bool,
    pub show_battery: bool,
    pub battery_style: BatteryDisplayStyle,
    pub show_network: bool,
    pub show_language: bool,
    pub show_todo: bool,
    pub show_control_center: bool,
    pub show_notifications: bool,
    pub center_clock: bool,
    /// Left-to-right ordering of right-cluster Top Bar items (draggable directly on the Top Bar).
    pub right_items: Vec<TopbarItem>,
}

impl Default for TopbarConfig {
    fn default() -> Self {
        Self {
            clock_format: "%a %b %d  %H:%M".to_string(),
            show_system_menu: true,
            show_active_app: true,
            show_window_title: false,
            show_virtual_desktops: true,
            show_tiling_wm: false,
            tiling_wm_backend: TilingWmBackend::Auto,
            show_media: true,
            show_cpu: false,
            show_ram: false,
            show_net_speed: false,
            show_weather: false,
            weather_location: String::new(),
            show_search_button: true,
            show_tray: true,
            show_wifi: true,
            show_battery: true,
            battery_style: BatteryDisplayStyle::Beside,
            show_network: true,
            show_language: true,
            show_todo: false,
            show_control_center: true,
            show_notifications: true,
            center_clock: true,
            right_items: default_topbar_right_items(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationPosition {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl NotificationPosition {
    pub const GRID: [[Self; 3]; 3] = [
        [Self::TopLeft, Self::TopCenter, Self::TopRight],
        [Self::MiddleLeft, Self::Center, Self::MiddleRight],
        [Self::BottomLeft, Self::BottomCenter, Self::BottomRight],
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::TopLeft => "Top Left",
            Self::TopCenter => "Top Center",
            Self::TopRight => "Top Right",
            Self::MiddleLeft => "Middle Left",
            Self::Center => "Center",
            Self::MiddleRight => "Middle Right",
            Self::BottomLeft => "Bottom Left",
            Self::BottomCenter => "Bottom Center",
            Self::BottomRight => "Bottom Right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationBannerMode {
    Windows,
    #[serde(alias = "aquadock")]
    Hazeldeck,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationsConfig {
    /// "windows" (default) uses native Windows notification popups;
    /// "hazeldeck" renders HazelDeck's own Fluent toast banners and suppresses Windows popups.
    pub banner_mode: NotificationBannerMode,
    pub position: NotificationPosition,
    pub timeout_ms: u32,
    pub max_visible: usize,
}

impl Default for NotificationsConfig {
    fn default() -> Self {
        Self {
            banner_mode: NotificationBannerMode::Windows,
            position: NotificationPosition::TopRight,
            timeout_ms: 5000,
            max_visible: 3,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SwitcherConfig {
    pub enabled: bool,
    pub icon_only: bool,
    pub show_all_monitors: bool,
    pub icon_size_dip: u32,
}

impl Default for SwitcherConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            icon_only: true,
            show_all_monitors: true,
            icon_size_dip: 56,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarFeedConfig {
    pub name: String,
    /// HTTPS/webcal iCal (.ics) feed URL (Google Calendar, Outlook, iCloud) or local .ics file path.
    pub url: String,
    /// Optional hex accent color (e.g. "#3B82F6").
    pub color: Option<String>,
    pub enabled: bool,
}

impl Default for CalendarFeedConfig {
    fn default() -> Self {
        Self {
            name: "Calendar".to_string(),
            url: String::new(),
            color: None,
            enabled: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarConfig {
    /// Minimum minutes between automatic on-demand calendar feed refreshes.
    pub refresh_interval_minutes: u32,
    /// Connected iCal (.ics) subscriptions or local .ics files.
    pub feeds: Vec<CalendarFeedConfig>,
}

impl Default for CalendarConfig {
    fn default() -> Self {
        Self {
            refresh_interval_minutes: 15,
            feeds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyLogConfig {
    /// Default target working hours per day (default: 8.0).
    pub default_working_hours: f32,
}

impl Default for DailyLogConfig {
    fn default() -> Self {
        Self {
            default_working_hours: 8.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreset {
    HazelDeck,
    FluentNative,
    MacosFloatingPill,
    LinuxSlimBar,
    HighContrastMinimal,
}

#[allow(dead_code)]
impl ThemePreset {
    pub const ALL: [Self; 5] = [
        Self::HazelDeck,
        Self::FluentNative,
        Self::MacosFloatingPill,
        Self::LinuxSlimBar,
        Self::HighContrastMinimal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HazelDeck => "HazelDeck Signature",
            Self::FluentNative => "Fluent Native",
            Self::MacosFloatingPill => "macOS Floating Pill",
            Self::LinuxSlimBar => "Linux Slim Bar",
            Self::HighContrastMinimal => "High-Contrast Minimal",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeConfig {
    pub preset: ThemePreset,
    /// Optional hex accent override (e.g. "#3B82F6").
    pub accent_override: Option<String>,
    /// Optional hex surface tint override (e.g. "#141824").
    pub surface_tint_override: Option<String>,
    /// Glass surface opacity multiplier (0.3..=1.0).
    pub opacity: f32,
    /// Corner radius in DIP for Dock & floating surfaces (0.0..=24.0).
    pub corner_radius_dip: f32,
    /// Spacing between Dock icons in DIP (4.0..=24.0).
    pub dock_spacing_dip: f32,
    /// Render Top Bar as a floating pill with horizontal margins.
    pub topbar_floating: bool,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            preset: ThemePreset::HazelDeck,
            accent_override: None,
            surface_tint_override: None,
            opacity: 0.86,
            corner_radius_dip: 16.0,
            dock_spacing_dip: 10.0,
            topbar_floating: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverviewHotCorner {
    None,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverviewConfig {
    pub enabled: bool,
    pub hot_corner: OverviewHotCorner,
    pub group_by_app: bool,
}

impl Default for OverviewConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hot_corner: OverviewHotCorner::None,
            group_by_app: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotFormat {
    Png,
    Jpeg,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ScreenshotConfig {
    pub enabled: bool,
    /// Save directory (supports `%USERPROFILE%` etc.; empty defaults to Pictures\Screenshots).
    pub save_dir: String,
    pub format: ScreenshotFormat,
    /// Automatically copy every capture to the Windows clipboard.
    pub copy_to_clipboard: bool,
    /// Automatically save every capture to `save_dir`.
    pub auto_save: bool,
    /// Show the macOS-style floating thumbnail in the bottom-right after capture.
    pub show_floating_thumbnail: bool,
    /// Duration the floating thumbnail stays visible before auto-dismissing (ms).
    pub thumbnail_timeout_ms: u32,
    /// Include the mouse cursor in captures.
    pub include_cursor: bool,
    /// Add a soft macOS-style drop shadow around single-window captures.
    pub window_shadow: bool,
    /// Padding around shadowed window captures in pixels.
    pub shadow_padding_px: u32,
    /// Record system desktop audio (WASAPI loopback) in MP4 screen recordings.
    pub record_system_audio: bool,
}

impl Default for ScreenshotConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            save_dir: "%USERPROFILE%\\Pictures\\Screenshots".to_string(),
            format: ScreenshotFormat::Png,
            copy_to_clipboard: true,
            auto_save: true,
            show_floating_thumbnail: true,
            thumbnail_timeout_ms: 5000,
            include_cursor: false,
            window_shadow: true,
            shadow_padding_px: 28,
            record_system_audio: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_toml_parses_and_validates() {
        let raw = include_str!("../../config.example.toml");
        let mut cfg: Config = toml::from_str(raw).expect("config.example.toml should parse");
        cfg.validate_and_normalize()
            .expect("config.example.toml should validate");
        assert_eq!(cfg.taskbar.effective_mode(), TaskbarMode::AutoHideDevGate);
        assert_eq!(cfg.search.max_results_rendered, 8);
    }

    #[test]
    fn dev_gate_blocks_permanent_taskbar_hide_unless_latched() {
        let mut cfg = Config::default();
        cfg.taskbar.mode = TaskbarMode::HiddenWithAppbar;
        cfg.taskbar.allow_permanent_hide = false;
        assert_eq!(cfg.taskbar.effective_mode(), TaskbarMode::AutoHideDevGate);

        cfg.taskbar.allow_permanent_hide = true;
        assert_eq!(cfg.taskbar.effective_mode(), TaskbarMode::HiddenWithAppbar);
    }

    #[test]
    fn ddc_opt_out_respects_global_list_and_per_monitor_override() {
        let mut cfg = Config::default();
        cfg.media_hw
            .ddc_opt_out_monitors
            .push("DISPLAY\\OPTEDOUT\\1".to_string());
        cfg.monitors.overrides.push(MonitorOverride {
            id: Some("DISPLAY\\DEL41A2\\1".to_string()),
            ddc_ci_enabled: false,
            ..Default::default()
        });

        assert!(cfg.is_ddc_opted_out("DISPLAY\\OPTEDOUT\\1", "\\\\.\\DISPLAY1"));
        assert!(cfg.is_ddc_opted_out("DISPLAY\\DEL41A2\\1", "\\\\.\\DISPLAY2"));
        assert!(!cfg.is_ddc_opted_out("DISPLAY\\OTHER\\1", "\\\\.\\DISPLAY3"));
    }

    #[test]
    fn unsupported_schema_version_fails() {
        let mut cfg = Config::default();
        cfg.schema_version = 99;
        assert!(cfg.validate_and_normalize().is_err());
    }

    #[test]
    fn legacy_launcher_section_is_safely_ignored() {
        let legacy = r#"
schema_version = 1

[hotkeys]
search = "Alt+Space"
launcher = "Ctrl+Alt+Space"
replace_win_key = true

[topbar]
show_launcher_button = true

[launcher]
style = "fullscreen"
columns = 6
rows = 4
"#;
        let mut cfg: Config = toml::from_str(legacy).expect("legacy config should parse");
        cfg.validate_and_normalize()
            .expect("legacy config should validate");
        assert!(cfg.hotkeys.replace_win_key);
    }
}
