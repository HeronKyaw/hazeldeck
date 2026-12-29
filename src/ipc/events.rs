#![allow(dead_code)]

use crate::config::Config;
use crate::index::{IndexedApp, SearchItem};
use crate::platform::monitors::MonitorInfo;

/// Top-level events delivered to the main STA UI thread.
#[derive(Debug, Clone)]
pub enum ShellEvent {
    Platform(PlatformEvent),
    Window(WindowEvent),
    Media(MediaEvent),
    Ui(UiAction),
    SearchResults {
        query_id: u64,
        results: Vec<SearchItem>,
    },
    AppIndexUpdated(Vec<IndexedApp>),
    NowPlayingChanged(NowPlayingInfo),
    ConnectivityChanged(ConnectivityInfo),
    NotificationsChanged(NotificationSnapshot),
    CalendarChanged(CalendarSnapshot),
    AudioMixerChanged(AudioMixerSnapshot),
    TrayAppsUpdated(Vec<crate::platform::tray::TrayAppItem>),
    TilingWorkspacesChanged(TilingWorkspaceSnapshot),
    Switcher(SwitcherEvent),
    IconReady(IconData),
    ConfigReloaded(Box<Config>),
    RecoveryRequested,
    ShutdownRequested,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherEvent {
    Step { reverse: bool },
    Commit,
    Cancel,
    CycleSameApp { reverse: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LyricLine {
    /// Timestamp in milliseconds from LRC `[mm:ss.xx]`, or `None` for plain lyrics.
    pub time_ms: Option<u64>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NowPlayingInfo {
    pub title: String,
    pub artist: String,
    pub is_playing: bool,
    pub has_session: bool,
    /// Decoded premultiplied BGRA8 album art `(width, height, bgra)` from Windows SMTC.
    pub thumbnail: Option<(u32, u32, Vec<u8>)>,
    /// Fast content hash of `thumbnail` bytes (0 when `thumbnail` is `None`), used to detect
    /// asynchronous artwork updates for the same `(title, artist)` without comparing full buffers.
    pub thumbnail_hash: u64,
    /// Plain lyrics fetched off-thread when available.
    pub lyrics: Option<String>,
    /// Timestamped LRC lines when available (or plain lines with `time_ms: None`).
    pub synced_lyrics: Vec<LyricLine>,
    /// Last reported SMTC playback position in milliseconds.
    pub position_ms: u64,
    /// Track duration in milliseconds (if reported by SMTC).
    pub duration_ms: u64,
    /// Unix epoch milliseconds when `position_ms` was sampled (from SMTC `LastUpdatedTime`).
    pub position_updated_ms: u64,
    pub shuffle_active: bool,
    /// 0 = Off, 1 = Track, 2 = List
    pub repeat_mode: u8,
    pub source_app: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WifiAuthType {
    Open,
    #[default]
    Wpa2Psk,
    Wpa3Sae,
    WpaPsk,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WifiNetworkInfo {
    pub ssid: String,
    pub profile_name: String,
    pub signal: u8,
    pub secured: bool,
    pub saved: bool,
    pub connected: bool,
    pub auth_type: WifiAuthType,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VpnProfileInfo {
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BluetoothDeviceInfo {
    pub name: String,
    pub connected: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConnectivityInfo {
    pub wifi_radio_on: bool,
    pub wifi_connected: bool,
    pub wifi_ssid: String,
    pub wifi_signal: u8,
    pub wifi_networks: Vec<WifiNetworkInfo>,
    pub wifi_location_blocked: bool,
    pub wifi_status_msg: Option<String>,
    pub bluetooth_on: bool,
    pub bluetooth_devices: Vec<BluetoothDeviceInfo>,
    pub vpn_connected: bool,
    pub vpn_profiles: Vec<VpnProfileInfo>,
    pub airplane_mode: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationItem {
    pub id: i64,
    pub primary_id: String,
    pub app_name: String,
    pub title: String,
    pub body: String,
    pub time_label: String,
    pub arrival_filetime: u64,
    pub launch_args: Option<String>,
    pub activation_type: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotificationSnapshot {
    pub items: Vec<NotificationItem>,
    pub unread_count: usize,
    pub do_not_disturb: bool,
    pub available: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarEventItem {
    pub year: i32,
    pub month: i32,
    pub day: i32,
    /// Minutes from local midnight (`0..1440`), or `None` for all-day events.
    pub start_minute: Option<u16>,
    /// Minutes from local midnight (`0..1440`), or `None` for all-day / point events.
    pub end_minute: Option<u16>,
    pub all_day: bool,
    pub summary: String,
    pub location: String,
    pub calendar_name: String,
    /// 0xRRGGBB accent color for this calendar feed.
    pub color_rgb: u32,
    /// Optional meeting/event link (Google Meet, Zoom, Teams, or event URL).
    pub meeting_url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarSnapshot {
    pub events: Vec<CalendarEventItem>,
    pub feed_count: usize,
    pub loading: bool,
    pub last_error: Option<String>,
    pub last_synced_label: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioOutputDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AppAudioSession {
    pub session_id: String,
    pub app_name: String,
    pub volume: f32,
    pub muted: bool,
    pub is_system_sounds: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioMixerSnapshot {
    pub outputs: Vec<AudioOutputDevice>,
    pub inputs: Vec<AudioOutputDevice>,
    pub sessions: Vec<AppAudioSession>,
    pub mic_muted: bool,
    pub mic_in_use: bool,
    pub mic_active_apps: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TilingWorkspaceItem {
    pub id: String,
    pub label: String,
    pub is_focused: bool,
    pub has_windows: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TilingWorkspaceSnapshot {
    pub wm_name: String,
    pub workspaces: Vec<TilingWorkspaceItem>,
    pub active: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMode {
    PowerSaver,
    Balanced,
    HighPerformance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectionMode {
    PcScreenOnly,
    Duplicate,
    Extend,
    SecondScreenOnly,
}

#[derive(Debug, Clone)]
pub enum UiAction {
    ToggleMute,
    AdjustVolume(f32),
    SetVolume(f32),
    SetBrightness(u8),
    TogglePinApp { app_key: String, exe_path: String },
    PinOrReorderDock {
        app_key: String,
        exe_path: String,
        target_index: usize,
    },
    PinDroppedPath(String),
    PinDroppedFolder(String),
    UnpinFolder(String),
    SwitchVirtualDesktop(usize),
    StepVirtualDesktop(i32),
    SwitchTilingWorkspace(String),
    ToggleOverview,
    TakeScreenshotFull,
    TakeScreenshotRegion,
    ToggleScreenshotToolbar,
    SearchQueryChanged { query_id: u64, text: String },
    OpenSearch,
    ToggleSearch,
    OpenSettings,
    ShowOnboarding,
    ToggleControlCenter { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleWifiFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleVpnFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleBatteryFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleMediaFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleCalendar { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    RefreshCalendar,
    OpenCalendarConfig,
    DailyLogAdd {
        date: String,
        description: String,
        from_minute: Option<u16>,
        to_minute: Option<u16>,
        duration_minutes: u32,
    },
    DailyLogUpdate {
        id: u64,
        description: String,
        from_minute: Option<u16>,
        to_minute: Option<u16>,
        duration_minutes: u32,
    },
    DailyLogDelete(u64),
    DailyLogSetWorkingHours(f32),
    OpenDailyLogSettings,
    ToggleTodoFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    TodoAdd {
        title: String,
        priority: crate::todo::TodoPriority,
        due_date: Option<String>,
    },
    TodoToggle(u64),
    TodoCyclePriority(u64),
    TodoDelete(u64),
    TodoClearCompleted,
    OpenTodoFile,
    ToggleNotifications { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleNotificationsHotkey,
    ToggleLanguageFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ToggleTrayFlyout { anchor_x_px: i32, topbar_bottom_px: i32, monitor_id: String },
    ActivateTrayApp { exe_path: String, hwnd: Option<isize> },
    TrayContextMenu {
        app_name: String,
        tooltip: String,
        app_key: String,
        exe_path: String,
        hwnd: Option<isize>,
        cursor_x_px: i32,
        cursor_y_px: i32,
        monitor_id: String,
    },
    ShowNativeTrayOverflow { anchor_x_px: i32, anchor_y_px: i32 },
    QuitTrayApp { app_key: String },
    RefreshTrayFlyout,
    OpenTraySettings,
    ReorderTopbarRightItems(Vec<crate::config::TopbarItem>),
    SwitchInputLanguage(isize),
    RefreshAudioMixer,
    SetDefaultAudioOutput(String),
    SetDefaultAudioInput(String),
    ToggleMicMute,
    SetAppVolume { session_id: String, level: f32 },
    ToggleAppMute { session_id: String },
    DismissNotification(i64),
    ActivateNotification {
        id: i64,
        primary_id: String,
        app_name: String,
        launch_args: Option<String>,
        activation_type: Option<String>,
    },
    ClearAllNotifications,
    RefreshNotifications,
    ToggleDoNotDisturb,
    PreviewNotificationToast(crate::config::NotificationPosition),
    OpenWindowsNotifications,
    ToggleProjection,
    SetProjection(ProjectionMode),
    SetPowerMode(PowerMode),
    ToggleEnergySaver,
    RefreshPowerState,
    ToggleAirplaneMode,
    WifiConnect {
        ssid: String,
        profile_name: String,
        password: Option<String>,
        auth_type: WifiAuthType,
    },
    WifiDisconnect,
    WifiScan,
    ToggleWifiRadio,
    ToggleBluetooth,
    VpnToggle { name: String, connect: bool },
    ToggleDockAutoHide,
    ToggleDockSmartAutoHide,
    ToggleDockMagnification,
    ToggleThemeMode,
    ToggleFullscreenBypass,
    MediaPlayPause,
    MediaNext,
    MediaPrev,
    MediaSeek(u64),
    MediaToggleShuffle,
    MediaCycleRepeat,
    RequestIconsForPaths(Vec<String>),
    SaveConfig(Box<Config>),
    RestoreTaskbarNow,
}

#[derive(Debug, Clone)]
pub enum PlatformEvent {
    MonitorsChanged,
    DpiChanged { hwnd: isize, dpi: u32 },
    ThemeChanged(SystemThemeSnapshot),
    HotkeyPressed(HotkeyId),
    FullscreenChanged { monitor_id: String, active: bool },
    SystemResume,
    ExplorerRestarted,
}

#[derive(Debug, Clone)]
pub enum WindowEvent {
    CreatedOrShown { hwnd: isize },
    DestroyedOrHidden { hwnd: isize },
    Focused { hwnd: isize },
    TitleChanged { hwnd: isize },
    Minimized { hwnd: isize, minimized: bool },
    MovedOrResized { hwnd: isize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HotkeyId {
    Recovery = 1,
    Search = 2,
    Overview = 4,
    ScreenshotFull = 5,
    ScreenshotRegion = 6,
    ScreenshotToolbar = 7,
    SnapLeft = 8,
    SnapRight = 9,
    SnapUp = 10,
    SnapDown = 11,
    SnapCenter = 12,
    SnapTopLeft = 13,
    SnapTopRight = 14,
    SnapBottomLeft = 15,
    SnapBottomRight = 16,
    SnapRestore = 17,
    SnapNextMonitor = 18,
    SnapPrevMonitor = 19,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemThemeSnapshot {
    pub dark_mode: bool,
    pub accent_argb: u32,
}

#[derive(Debug, Clone)]
pub struct IconData {
    pub app_key: String,
    pub dpi_bucket: u32,
    pub width: u32,
    pub height: u32,
    /// Premultiplied BGRA8 pixel buffer ready for Direct2D bitmap upload.
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct IconRequest {
    pub app_key: String,
    pub exe_path: String,
    pub hwnd: isize,
    pub dpi_bucket: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrightnessSource {
    Internal,
    DdcCi,
}

#[derive(Debug, Clone)]
pub enum MediaEvent {
    VolumeChanged {
        level: f32,
        muted: bool,
        show_hud: bool,
    },
    BrightnessChanged {
        monitor_id: String,
        level: u8,
        source: BrightnessSource,
        show_hud: bool,
    },
    DdcError {
        monitor_id: String,
        reason: String,
    },
}

/// Commands dispatched from UI/platform to the background media/hardware worker.
#[derive(Debug, Clone)]
pub enum HwCommand {
    SetVolume(f32),
    AdjustVolume(f32),
    ToggleMute,
    RefreshAudioMixer,
    SetDefaultAudioOutput(String),
    SetDefaultAudioInput(String),
    ToggleMicMute,
    SetAppVolume { session_id: String, level: f32 },
    ToggleAppMute { session_id: String },
    SetBrightness { monitor_id: String, level: u8 },
    AdjustBrightness { monitor_id: String, delta: i8 },
    SyncMonitors {
        monitors: Vec<MonitorInfo>,
        config: Box<Config>,
    },
    Shutdown,
}

/// Bitmask indicating which UI surfaces need redraw/relayout after a state update.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct UiInvalidation(u32);

impl UiInvalidation {
    pub const NONE: Self = Self(0);
    pub const TOPBAR: Self = Self(1 << 0);
    pub const DOCK: Self = Self(1 << 1);
    pub const HUD: Self = Self(1 << 2);
    pub const SEARCH: Self = Self(1 << 3);
    pub const SWITCHER: Self = Self(1 << 5);
    pub const THEME: Self = Self(1 << 6);
    pub const MONITORS: Self = Self(1 << 7);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn contains(self, flag: Self) -> bool {
        (self.0 & flag.0) == flag.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}
