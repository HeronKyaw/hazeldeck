mod helpers;
mod paint_calendar;
mod paint_control_center;
mod paint_daily_log;
mod paint_media;
mod paint_network;
mod paint_system;
mod paint_todo;
mod text_field;

pub(crate) use helpers::find_notification_icon_key;
use helpers::*;
use paint_calendar::paint_calendar;
use paint_control_center::{paint_audio_mixer, paint_battery_popover, paint_control_center};
use paint_daily_log::{
    DailyLogField, DailyLogInputMode, paint_daily_log_panel, resolve_daily_log_form_duration,
};
use paint_media::paint_media_popover;
use paint_network::{paint_bluetooth_popover, paint_vpn_popover, paint_wifi_popover};
use paint_system::{paint_language_popover, paint_notifications, paint_tray_popover};
use paint_todo::{paint_cal_right_tabs, paint_todo_panel};
use text_field::{
    TextFieldPaintBrushes, TextFieldState, hit_test_field_char_idx, paint_text_field,
};

use std::cell::RefCell;
use std::collections::HashMap;

use tracing::warn;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F,
    D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_BRUSH_PROPERTIES,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2, D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES,
    D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_WRAP,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT, UpdateWindow,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_BACK, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT, VK_NEXT,
    VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow,
    HWND_TOPMOST, IDC_ARROW, IDC_HAND, IDC_IBEAM, KillTimer, LoadCursorW, PostMessageW,
    RegisterClassW, SW_HIDE, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor,
    SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONUP, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::daily_log::{
    DailyLogStore, format_date_key, format_duration, format_time_of_day, working_hours_to_minutes,
};
use crate::ipc::{
    AudioMixerSnapshot, CalendarEventItem, CalendarSnapshot, ConnectivityInfo, EventBus, IconData,
    NotificationSnapshot, NowPlayingInfo, PowerMode, ShellEvent, UiAction, WifiNetworkInfo,
};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::MonitorInfo;
use crate::platform::telemetry::{
    BatteryStatus, InputLanguageState, query_battery_status, query_input_language,
};
use crate::platform::tray::TrayAppItem;
use crate::platform::win_events::launch_path;
use crate::state::ShellState;

use super::anim::{AnimClock, Spring, Tween};
use super::components::paint_slim_slider;
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::dock_menu::DockContextMenu;
use super::theme::{
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_WINDOW, apply_dwm_surface_style,
    extract_album_accent, paint_ambient_glow, paint_glass_frame, paint_glowing_circle,
    paint_tinted_card,
};

const CC_W_DIP: i32 = 348;
const CC_H_DIP: i32 = 416;
const WIFI_W_DIP: i32 = 324;
const WIFI_H_DIP: i32 = 436;
const BT_W_DIP: i32 = 320;
const BT_H_DIP: i32 = 320;
const VPN_W_DIP: i32 = 320;
const VPN_H_DIP: i32 = 288;
const BAT_W_DIP: i32 = 340;
const BAT_H_DIP: i32 = 262;
const MEDIA_W_DIP: i32 = 342;
const MEDIA_H_DIP: i32 = 228;
const MEDIA_LYRICS_H_DIP: i32 = 420;
const CAL_PANEL_W_DIP: i32 = 344;
const DLOG_PANEL_W_DIP: i32 = 364;
const CAL_W_DIP: i32 = CAL_PANEL_W_DIP + DLOG_PANEL_W_DIP;
const CAL_H_DIP: i32 = 628;
const NOTIF_W_DIP: i32 = 356;
const NOTIF_H_DIP: i32 = 448;
const AUDIO_W_DIP: i32 = 356;
const LANG_W_DIP: i32 = 264;
const TRAY_W_DIP: i32 = 268;
const FLYOUT_PULSE_TIMER_ID: usize = 66;
const FLYOUT_CLOCK_TIMER_ID: usize = 67;
const FLYOUT_TRAY_REFRESH_TIMER_ID: usize = 68;
const WM_MOUSELEAVE: u32 = 0x02A3;

const GLYPH_WIFI: char = '\u{E701}';
const GLYPH_WIFI_OFF: char = '\u{F384}';
const GLYPH_BT: char = '\u{E702}';
const GLYPH_VPN: char = '\u{E705}';
const GLYPH_AIRPLANE: char = '\u{E709}';
const GLYPH_BATTERY: char = '\u{E83F}';
const GLYPH_LOCK: char = '\u{E72E}';
const GLYPH_VOLUME: char = '\u{E767}';
const GLYPH_MUTE: char = '\u{E74F}';
const GLYPH_BRIGHTNESS: char = '\u{E706}';
const GLYPH_MUSIC: char = '\u{E8D6}';
const GLYPH_PLAY: char = '\u{E768}';
const GLYPH_PAUSE: char = '\u{E769}';
const GLYPH_PREV: char = '\u{E892}';
const GLYPH_NEXT: char = '\u{E893}';
const GLYPH_SETTINGS: char = '\u{E713}';
const GLYPH_THEME: char = '\u{E708}';
const GLYPH_CHEVRON_R: char = '\u{E76C}';
const GLYPH_CHEVRON_L: char = '\u{E76B}';
const GLYPH_REFRESH: char = '\u{E72C}';
const GLYPH_BELL: char = '\u{EA8F}';
const GLYPH_BELL_OFF: char = '\u{E7ED}';
const GLYPH_CLOSE: char = '\u{E711}';
const GLYPH_CHECK: char = '\u{E73E}';
const GLYPH_SPEAKER: char = '\u{E7F5}';
const GLYPH_GLOBE: char = '\u{E774}';
const GLYPH_COPY: char = '\u{E8C8}';
const GLYPH_CALENDAR: char = '\u{E787}';
const GLYPH_CLOCK: char = '\u{E823}';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlyoutMode {
    ControlCenter,
    Wifi,
    Bluetooth,
    Vpn,
    Battery,
    Media,
    Calendar,
    Notifications,
    AudioMixer,
    Language,
    Tray,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CalRightTab {
    DailyLog,
    Todo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragSlider {
    None,
    Brightness,
    Volume,
    AppVolume(usize),
    DailyLogText(DailyLogField),
    TodoText,
}

#[derive(Debug, Clone)]
enum HitId {
    OpenWifiSubpage,
    OpenBluetoothSubpage,
    OpenVpnSubpage,
    OpenAudioMixerSubpage,
    BackToControlCenter,
    WifiToggleOrDisconnect,
    WifiRadioToggle,
    WifiConnect(WifiNetworkInfo),
    WifiPasswordToggleReveal,
    WifiPasswordSubmit,
    WifiPasswordCancel,
    WifiScan,
    WifiSettings,
    LocationPrivacySettings,
    BluetoothToggle,
    BluetoothSettings,
    ToggleAirplaneMode,
    VpnToggle { name: String, connect: bool },
    VpnSettings,
    ToggleEnergySaver,
    SetPowerMode(PowerMode),
    PowerSettings,
    ToggleLyrics,
    ToggleTheme,
    OpenSettings,
    MediaPrev,
    MediaPlayPause,
    MediaNext,
    MediaToggleShuffle,
    MediaCycleRepeat,
    MediaSeekTo(u64),
    MuteToggle,
    CalPrevMonth,
    CalNextMonth,
    CalToday,
    CalSelectDay { year: i32, month: i32, day: i32 },
    CalCopyDate,
    CalDateTimeSettings,
    CalRefresh,
    CalOpenConfig,
    CalOpenUrl(String),
    DailyLogCopySummary,
    DailyLogOpenSettings,
    DailyLogTargetDec,
    DailyLogTargetInc,
    DailyLogModeRange,
    DailyLogModeDuration,
    DailyLogFocus(DailyLogField),
    DailyLogSubmit,
    DailyLogCancelEdit,
    DailyLogEdit(u64),
    DailyLogDelete(u64),
    CalRightTab(CalRightTab),
    TodoFocusInput,
    TodoCycleNewPriority,
    TodoSubmit,
    TodoSetFilter(crate::todo::TodoFilter),
    TodoToggle(u64),
    TodoCyclePriority(u64),
    TodoDelete(u64),
    TodoClearCompleted,
    TodoOpenFile,
    NotifToggleDnd,
    NotifClearAll,
    NotifDismiss(i64),
    NotifActivate {
        id: i64,
        primary_id: String,
        app_name: String,
        launch_args: Option<String>,
        activation_type: Option<String>,
    },
    NotifSettings,
    NotifFilterApp(Option<String>),
    SelectAudioOutput(String),
    SelectAudioInput(String),
    ToggleMicMute,
    ToggleAppMute(String),
    SoundSettings,
    SelectLanguage(isize),
    LanguageSettings,
    TrayActivate {
        app_name: String,
        tooltip: String,
        app_key: String,
        exe_path: String,
        hwnd: Option<isize>,
    },
    TrayNativeOverflow,
}

struct FlyoutState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    title_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    center_fmt: IDWriteTextFormat,
    right_fmt: IDWriteTextFormat,
    clock_hero_fmt: IDWriteTextFormat,
    tiny_fmt: IDWriteTextFormat,
    lyric_active_fmt: IDWriteTextFormat,
    lyric_sub_fmt: IDWriteTextFormat,
    icon_sm: IDWriteTextFormat,
    icon_md: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    art_bitmap: Option<ID2D1Bitmap>,
    art_accent: Option<ColorRgba>,
    art_thumb_hash: u64,
    icon_cache: HashMap<String, IconData>,
    icon_bitmaps: HashMap<String, ID2D1Bitmap>,
    tray_apps: Vec<TrayAppItem>,
    tray_scroll: usize,
    tray_quitting: HashMap<String, std::time::Instant>,
    monitor: Option<MonitorInfo>,
    anchor_x_px: i32,
    topbar_bottom_px: i32,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    visible: bool,
    mode: FlyoutMode,
    entered_from_cc: bool,
    last_hidden_mode: Option<FlyoutMode>,
    last_hidden_at: Option<std::time::Instant>,
    tray_menu_guard_until: Option<std::time::Instant>,
    // Live data
    connectivity: ConnectivityInfo,
    now_playing: NowPlayingInfo,
    notifications: NotificationSnapshot,
    calendar: CalendarSnapshot,
    daily_log: DailyLogStore,
    dlog_working_hours: f32,
    dlog_input_mode: DailyLogInputMode,
    dlog_input_active: bool,
    dlog_focus: DailyLogField,
    dlog_desc_input: TextFieldState,
    dlog_from_input: TextFieldState,
    dlog_to_input: TextFieldState,
    dlog_dur_input: TextFieldState,
    dlog_field_rects: [(f32, f32, f32, f32); 4],
    dlog_editing_id: Option<u64>,
    dlog_error: Option<String>,
    dlog_scroll: usize,
    dlog_copied_until: Option<std::time::Instant>,
    cal_right_tab: CalRightTab,
    todo: crate::todo::TodoStore,
    todo_input: TextFieldState,
    todo_input_active: bool,
    todo_input_rect: (f32, f32, f32, f32),
    todo_new_priority: crate::todo::TodoPriority,
    todo_filter: crate::todo::TodoFilter,
    todo_scroll: usize,
    audio_mixer: AudioMixerSnapshot,
    input_language: InputLanguageState,
    battery: BatteryStatus,
    energy_saver_ac_blocked: bool,
    active_power_mode: PowerMode,
    show_lyrics: bool,
    lyrics_scroll: usize,
    lyrics_manual_until: Option<std::time::Instant>,
    lyrics_last_active: Option<usize>,
    wifi_scroll: usize,
    notif_scroll: usize,
    notif_app_filter: Option<String>,
    mixer_scroll: usize,
    volume_level: f32,
    volume_muted: bool,
    brightness_level: u8,
    // Calendar state
    cal_year: i32,
    cal_month: i32,
    cal_selected_year: i32,
    cal_selected_month: i32,
    cal_selected_day: i32,
    cal_copied_until: Option<std::time::Instant>,
    cal_events_scroll: usize,
    cal_hover_schedule: bool,
    cal_schedule_rect: (f32, f32, f32, f32),
    today_year: i32,
    today_month: i32,
    today_day: i32,
    // Interaction
    hits: Vec<((f32, f32, f32, f32), HitId)>,
    mouse_pos: Option<(f32, f32)>,
    hovered_hit: Option<usize>,
    kbd_focus_hit: Option<usize>,
    hovered_slider: bool,
    tracking_mouse: bool,
    pulse_hit: Option<usize>,
    pulse: Tween,
    open_tween: Tween,
    height_tween: Tween,
    target_left_px: i32,
    target_top_px: i32,
    switch_wifi: Spring,
    switch_bt: Spring,
    switch_energy: Spring,
    anim_clock: AnimClock,
    busy_note: Option<String>,
    vpn_busy: Option<(String, bool)>,
    vpn_anim_phase: f32,
    cal_refresh_angle: f32,
    cal_refresh_spin_min: f32,
    wifi_pw_target: Option<WifiNetworkInfo>,
    wifi_pw_input: String,
    wifi_pw_reveal: bool,
    wifi_connecting_ssid: Option<String>,
    wifi_error: Option<String>,
    brightness_slider_rect: (f32, f32, f32, f32),
    volume_slider_rect: (f32, f32, f32, f32),
    seek_bar_rect: (f32, f32, f32, f32),
    media_last_sec: u64,
    app_slider_rects: Vec<((f32, f32, f32, f32), String)>,
    dragging: DragSlider,
}

impl FlyoutState {
    pub(super) fn push_hit(&mut self, rect: (f32, f32, f32, f32), id: HitId) -> usize {
        let idx = self.hits.len();
        self.hits.push((rect, id));
        if self.hovered_hit.is_none() {
            if let Some((mx, my)) = self.mouse_pos {
                if in_rect(mx, my, rect) {
                    self.hovered_hit = Some(idx);
                }
            }
        }
        idx
    }

    pub(super) fn dlog_field_mut(&mut self, field: DailyLogField) -> (&mut TextFieldState, usize) {
        match field {
            DailyLogField::Description => (&mut self.dlog_desc_input, 120),
            DailyLogField::From => (&mut self.dlog_from_input, 12),
            DailyLogField::To => (&mut self.dlog_to_input, 12),
            DailyLogField::Duration => (&mut self.dlog_dur_input, 24),
        }
    }

    pub(super) fn dlog_field(&self, field: DailyLogField) -> &TextFieldState {
        match field {
            DailyLogField::Description => &self.dlog_desc_input,
            DailyLogField::From => &self.dlog_from_input,
            DailyLogField::To => &self.dlog_to_input,
            DailyLogField::Duration => &self.dlog_dur_input,
        }
    }
}

fn submit_daily_log_form(st: &mut FlyoutState) -> Option<(EventBus, UiAction)> {
    let desc = st.dlog_desc_input.as_str().trim().to_string();
    if desc.is_empty() {
        st.dlog_error = Some("Enter a task description".to_string());
        st.dlog_focus = DailyLogField::Description;
        return None;
    }
    let Some((from_minute, to_minute, duration_minutes)) = resolve_daily_log_form_duration(
        st.dlog_input_mode,
        st.dlog_from_input.as_str(),
        st.dlog_to_input.as_str(),
        st.dlog_dur_input.as_str(),
    ) else {
        st.dlog_error = Some(match st.dlog_input_mode {
            DailyLogInputMode::Range => "Use HH:MM for From & To (e.g. 09:00 – 10:15)".to_string(),
            DailyLogInputMode::Duration => "Use duration like 1h 14m, 45m, or 1.5h".to_string(),
        });
        return None;
    };

    let action = if let Some(id) = st.dlog_editing_id.take() {
        UiAction::DailyLogUpdate {
            id,
            description: desc,
            from_minute,
            to_minute,
            duration_minutes,
        }
    } else {
        let date = format_date_key(
            st.cal_selected_year,
            st.cal_selected_month,
            st.cal_selected_day,
        );
        UiAction::DailyLogAdd {
            date,
            description: desc,
            from_minute,
            to_minute,
            duration_minutes,
        }
    };

    st.dlog_desc_input.clear();
    st.dlog_from_input.clear();
    st.dlog_to_input.clear();
    st.dlog_dur_input.clear();
    st.dlog_error = None;
    st.dlog_focus = DailyLogField::Description;
    Some((st.bus.clone(), action))
}

thread_local! {
    static FLYOUT_STATE: RefCell<Option<FlyoutState>> = const { RefCell::new(None) };
}

/// Hosts native Windows 11 glass popovers for Control Center, dedicated Wi-Fi Manager,
/// VPN Manager, and Calendar anchored cleanly beneath the Top Bar.
pub struct TopBarFlyouts;

impl TopBarFlyouts {
    pub fn init(d2d: D2dContext, bus: EventBus) -> windows::core::Result<Self> {
        let title_fmt = d2d.create_text_format_weighted(12.5, true)?;
        let sub_fmt = d2d.create_text_format_weighted(11.0, false)?;
        let center_fmt = d2d.create_text_format_weighted(11.5, true)?;
        let right_fmt = d2d.create_text_format_weighted(11.0, false)?;
        let clock_hero_fmt = d2d.create_text_format_weighted(26.0, true)?;
        let tiny_fmt = d2d.create_text_format_weighted(10.0, true)?;
        let lyric_active_fmt = d2d.create_text_format_weighted(12.5, true)?;
        let lyric_sub_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let icon_sm = d2d.create_icon_format(13.0)?;
        let icon_md = d2d.create_icon_format(15.5)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&sub_fmt);
        d2d.set_single_line_ellipsis(&center_fmt);
        d2d.set_single_line_ellipsis(&right_fmt);
        d2d.set_single_line_ellipsis(&clock_hero_fmt);
        d2d.set_single_line_ellipsis(&tiny_fmt);
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = center_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = center_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = right_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = right_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = clock_hero_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = clock_hero_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = tiny_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = tiny_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = lyric_active_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = lyric_active_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = lyric_active_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = lyric_sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = lyric_sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = lyric_sub_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(flyout_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Flyout"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        // Note: NO WS_EX_LAYERED! Native Windows 11 DWM Acrylic/Mica renders cleanly
        // with real GPU blur, crisp drop shadows, and zero muddy artifacts when unlayered.
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Flyout"),
                w!("HazelDeck Flyout"),
                WS_POPUP,
                0,
                0,
                CC_W_DIP,
                CC_H_DIP,
                HWND::default(),
                None,
                hinstance,
                None,
            )?
        };

        let now = unsafe { GetLocalTime() };
        FLYOUT_STATE.with(|cell| {
            *cell.borrow_mut() = Some(FlyoutState {
                hwnd,
                d2d,
                bus,
                title_fmt,
                sub_fmt,
                center_fmt,
                right_fmt,
                clock_hero_fmt,
                tiny_fmt,
                lyric_active_fmt,
                lyric_sub_fmt,
                icon_sm,
                icon_md,
                target: None,
                art_bitmap: None,
                art_accent: None,
                art_thumb_hash: 0,
                icon_cache: HashMap::new(),
                icon_bitmaps: HashMap::new(),
                tray_apps: Vec::new(),
                tray_scroll: 0,
                tray_quitting: HashMap::new(),
                monitor: None,
                anchor_x_px: 0,
                topbar_bottom_px: 0,
                dpi: 96,
                width_px: CC_W_DIP as u32,
                height_px: CC_H_DIP as u32,
                width_dip: CC_W_DIP as f32,
                height_dip: CC_H_DIP as f32,
                tokens: FluentTokens::resolve(
                    crate::config::ThemeMode::Dark,
                    crate::ipc::SystemThemeSnapshot {
                        dark_mode: true,
                        accent_argb: 0xFF0078D4,
                    },
                ),
                backdrop: BackdropMode::Acrylic,
                visible: false,
                mode: FlyoutMode::ControlCenter,
                entered_from_cc: false,
                connectivity: ConnectivityInfo::default(),
                now_playing: NowPlayingInfo::default(),
                notifications: NotificationSnapshot::default(),
                calendar: CalendarSnapshot::default(),
                daily_log: DailyLogStore::default(),
                dlog_working_hours: 8.0,
                dlog_input_mode: DailyLogInputMode::Range,
                dlog_input_active: false,
                dlog_focus: DailyLogField::Description,
                dlog_desc_input: TextFieldState::new(),
                dlog_from_input: TextFieldState::new(),
                dlog_to_input: TextFieldState::new(),
                dlog_dur_input: TextFieldState::new(),
                dlog_field_rects: [(0.0, 0.0, 0.0, 0.0); 4],
                dlog_editing_id: None,
                dlog_error: None,
                dlog_scroll: 0,
                dlog_copied_until: None,
                cal_right_tab: CalRightTab::DailyLog,
                todo: crate::todo::TodoStore::default(),
                todo_input: TextFieldState::new(),
                todo_input_active: false,
                todo_input_rect: (0.0, 0.0, 0.0, 0.0),
                todo_new_priority: crate::todo::TodoPriority::Normal,
                todo_filter: crate::todo::TodoFilter::All,
                todo_scroll: 0,
                audio_mixer: AudioMixerSnapshot::default(),
                input_language: InputLanguageState::default(),
                battery: query_battery_status(),
                energy_saver_ac_blocked: false,
                active_power_mode: PowerMode::Balanced,
                show_lyrics: false,
                lyrics_scroll: 0,
                lyrics_manual_until: None,
                lyrics_last_active: None,
                wifi_scroll: 0,
                notif_scroll: 0,
                notif_app_filter: None,
                mixer_scroll: 0,
                volume_level: 0.5,
                volume_muted: false,
                brightness_level: 75,
                cal_year: now.wYear as i32,
                cal_month: now.wMonth as i32,
                cal_selected_year: now.wYear as i32,
                cal_selected_month: now.wMonth as i32,
                cal_selected_day: now.wDay as i32,
                cal_copied_until: None,
                cal_events_scroll: 0,
                cal_hover_schedule: false,
                cal_schedule_rect: (0.0, 0.0, 0.0, 0.0),
                today_year: now.wYear as i32,
                today_month: now.wMonth as i32,
                today_day: now.wDay as i32,
                hits: Vec::new(),
                mouse_pos: None,
                hovered_hit: None,
                kbd_focus_hit: None,
                hovered_slider: false,
                tracking_mouse: false,
                pulse_hit: None,
                pulse: Tween::settled(0.0),
                open_tween: Tween::settled(1.0),
                height_tween: Tween::settled(CC_H_DIP as f32),
                target_left_px: 0,
                target_top_px: 0,
                switch_wifi: Spring::snappy(0.0),
                switch_bt: Spring::snappy(0.0),
                switch_energy: Spring::snappy(0.0),
                anim_clock: AnimClock::new(),
                busy_note: None,
                vpn_busy: None,
                vpn_anim_phase: 0.0,
                cal_refresh_angle: 0.0,
                cal_refresh_spin_min: 0.0,
                wifi_pw_target: None,
                wifi_pw_input: String::new(),
                wifi_pw_reveal: false,
                wifi_connecting_ssid: None,
                wifi_error: None,
                brightness_slider_rect: (0.0, 0.0, 0.0, 0.0),
                volume_slider_rect: (0.0, 0.0, 0.0, 0.0),
                seek_bar_rect: (0.0, 0.0, 0.0, 0.0),
                media_last_sec: 0,
                app_slider_rects: Vec::new(),
                dragging: DragSlider::None,
                last_hidden_mode: None,
                last_hidden_at: None,
                tray_menu_guard_until: None,
            });
        });

        Ok(Self)
    }

    pub fn toggle_control_center(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::ControlCenter,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_wifi(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Wifi,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_vpn(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Vpn,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_battery(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Battery,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_media(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Media,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_calendar(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Calendar,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_notifications(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Notifications,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_todo(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        // If Calendar flyout is already visible on the Daily Log tab, switch directly to To-Do
        // instead of dismissing it.
        let switched_in_place = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return false;
            };
            if st.visible && st.mode == FlyoutMode::Calendar && st.cal_right_tab != CalRightTab::Todo
            {
                st.cal_right_tab = CalRightTab::Todo;
                st.dlog_input_active = false;
                st.todo_input_active = true;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
                return true;
            }
            st.cal_right_tab = CalRightTab::Todo;
            st.dlog_input_active = false;
            st.todo_input_active = true;
            false
        });
        if switched_in_place {
            return;
        }
        Self::toggle(
            FlyoutMode::Calendar,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_language(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        Self::toggle(
            FlyoutMode::Language,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    pub fn toggle_tray(
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
        mut tray_apps: Vec<TrayAppItem>,
    ) {
        FLYOUT_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                let now = std::time::Instant::now();
                st.tray_quitting.retain(|_, until| *until > now);
                tray_apps.retain(|a| !st.tray_quitting.contains_key(&a.app_key.to_ascii_lowercase()));
                st.tray_apps = tray_apps;
                st.tray_scroll = 0;
            }
        });
        Self::toggle(
            FlyoutMode::Tray,
            false,
            anchor_x_px,
            topbar_bottom_px,
            mon,
            state,
        );
    }

    /// Immediately removes a tray app that the user just quit so the Tray flyout
    /// updates without waiting for the process to finish shutting down.
    pub fn remove_tray_app(app_key: &str) {
        let key_lower = app_key.to_ascii_lowercase();
        if key_lower.is_empty() {
            return;
        }
        let repaint = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            st.tray_quitting.insert(
                key_lower.clone(),
                std::time::Instant::now() + std::time::Duration::from_millis(1500),
            );
            let before = st.tray_apps.len();
            st.tray_apps
                .retain(|a| a.app_key.to_ascii_lowercase() != key_lower);
            if !st.visible || st.mode != FlyoutMode::Tray || st.tray_apps.len() == before {
                return None;
            }
            let max_scroll = st.tray_apps.len().div_ceil(5).saturating_sub(5);
            if st.tray_scroll > max_scroll {
                st.tray_scroll = max_scroll;
            }
            let mut resized_rect = None;
            let prev_w = st.width_px;
            let prev_h = st.height_px;
            if let Some((l, t, w_px, h_px)) = resize_flyout_for_mode(st) {
                if st.width_px != prev_w || st.height_px != prev_h {
                    st.height_tween = Tween::settled(st.height_dip);
                    st.target_left_px = l;
                    st.target_top_px = t;
                    resized_rect = Some((l, t, w_px, h_px));
                }
            }
            Some((st.hwnd, resized_rect))
        });
        if let Some((hwnd, resized_rect)) = repaint {
            unsafe {
                if let Some((l, t, w_px, h_px)) = resized_rect {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        l,
                        t,
                        w_px,
                        h_px,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    /// Applies a fresh tray app snapshot while the Tray flyout is open, resizing
    /// and repainting only when the list actually changed.
    pub fn update_tray_apps(mut tray_apps: Vec<TrayAppItem>, state: &ShellState) {
        let repaint = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible || st.mode != FlyoutMode::Tray {
                return None;
            }
            let now = std::time::Instant::now();
            st.tray_quitting.retain(|_, until| *until > now);
            tray_apps.retain(|a| !st.tray_quitting.contains_key(&a.app_key.to_ascii_lowercase()));
            if st.tray_apps == tray_apps {
                return None;
            }
            st.tray_apps = tray_apps;
            st.icon_cache = state.icons.snapshot_by_key();
            let max_scroll = st.tray_apps.len().div_ceil(5).saturating_sub(5);
            if st.tray_scroll > max_scroll {
                st.tray_scroll = max_scroll;
            }
            let mut resized_rect = None;
            let prev_w = st.width_px;
            let prev_h = st.height_px;
            if let Some((l, t, w_px, h_px)) = resize_flyout_for_mode(st) {
                if st.width_px != prev_w || st.height_px != prev_h {
                    st.height_tween = Tween::settled(st.height_dip);
                    st.target_left_px = l;
                    st.target_top_px = t;
                    resized_rect = Some((l, t, w_px, h_px));
                }
            }
            Some((st.hwnd, resized_rect))
        });
        if let Some((hwnd, resized_rect)) = repaint {
            unsafe {
                if let Some((l, t, w_px, h_px)) = resized_rect {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        l,
                        t,
                        w_px,
                        h_px,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    fn toggle(
        mode: FlyoutMode,
        entered_from_cc: bool,
        anchor_x_px: i32,
        topbar_bottom_px: i32,
        mon: &MonitorInfo,
        state: &ShellState,
    ) {
        let already_same = FLYOUT_STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| {
                    let open_same = s.visible && s.mode == mode && !entered_from_cc;
                    let just_closed_same = !s.visible
                        && !entered_from_cc
                        && s.last_hidden_mode == Some(mode)
                        && s.last_hidden_at
                            .map(|t| t.elapsed().as_millis() < 280)
                            .unwrap_or(false);
                    open_same || just_closed_same
                })
                .unwrap_or(false)
        });
        if already_same {
            Self::hide();
            FLYOUT_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.last_hidden_mode = None;
                    st.last_hidden_at = None;
                }
            });
            return;
        }

        DockContextMenu::hide();
        let now = unsafe { GetLocalTime() };
        let primary_brightness = state
            .monitor_brightness
            .get(&mon.id)
            .copied()
            .or_else(|| state.monitor_brightness.values().next().copied())
            .unwrap_or(75);

        let pos_info = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;

            st.monitor = Some(mon.clone());
            st.anchor_x_px = anchor_x_px;
            st.topbar_bottom_px = topbar_bottom_px;
            st.mode = mode;
            st.entered_from_cc = entered_from_cc;
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            if st.connectivity != state.connectivity {
                st.connectivity = state.connectivity.clone();
                st.busy_note = None;
                st.vpn_busy = None;
            }
            st.now_playing = state.now_playing.clone();
            st.notifications = state.notifications.clone();
            st.calendar = state.calendar.clone();
            st.daily_log = state.daily_log.clone();
            st.todo = state.todo.clone();
            st.dlog_working_hours = state.config.daily_log.default_working_hours;
            st.audio_mixer = state.audio_mixer.clone();
            st.icon_cache = state.icons.snapshot_by_key();
            let active_hwnd = state
                .mru
                .groups()
                .first()
                .and_then(|g| g.windows.first().copied());
            st.input_language = query_input_language(active_hwnd);
            st.battery = query_battery_status();
            st.energy_saver_ac_blocked = false;
            if mode == FlyoutMode::Battery {
                st.active_power_mode = crate::platform::media_smtc::query_active_power_mode();
            }
            st.switch_wifi
                .snap(if st.connectivity.wifi_radio_on { 1.0 } else { 0.0 });
            st.switch_bt
                .snap(if st.connectivity.bluetooth_on { 1.0 } else { 0.0 });
            st.switch_energy
                .snap(if st.battery.energy_saver { 1.0 } else { 0.0 });
            st.volume_level = state.audio.level;
            st.volume_muted = state.audio.muted;
            st.brightness_level = primary_brightness;
            st.lyrics_scroll = 0;
            st.lyrics_manual_until = None;
            st.lyrics_last_active = None;
            st.wifi_scroll = 0;
            st.notif_scroll = 0;
            st.mixer_scroll = 0;
            st.today_year = now.wYear as i32;
            st.today_month = now.wMonth as i32;
            st.today_day = now.wDay as i32;
            if mode == FlyoutMode::Calendar {
                st.cal_year = st.today_year;
                st.cal_month = st.today_month;
                st.cal_selected_year = st.today_year;
                st.cal_selected_month = st.today_month;
                st.cal_selected_day = st.today_day;
                st.cal_copied_until = None;
                st.cal_events_scroll = 0;
                st.cal_hover_schedule = false;
                st.dlog_input_active = false;
                st.dlog_focus = DailyLogField::Description;
                st.dlog_error = None;
                st.dlog_copied_until = None;
                st.dlog_scroll = 0;
                st.dlog_editing_id = None;
            }
            st.mouse_pos = None;
            st.hovered_hit = None;
            st.hovered_slider = false;
            st.pulse_hit = None;
            st.busy_note = None;
            st.wifi_pw_target = None;
            st.wifi_pw_input.clear();
            st.wifi_pw_reveal = false;
            st.wifi_error = None;
            st.dragging = DragSlider::None;
            st.visible = true;

            let effective_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic, // transient popovers look best with Acrylic
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, effective_backdrop);
            let (left, top, w_px, h_px) = resize_flyout_for_mode(st)?;
            st.height_tween = Tween::settled(st.height_dip);
            st.target_left_px = left;
            st.target_top_px = top;
            st.open_tween.start(0.0, 1.0, 0.20);
            st.anim_clock.reset();
            let slide_px = if super::anim::is_reduced_motion() {
                0
            } else {
                dip_to_px(flyout_slide_dip(st.height_dip), st.dpi)
            };
            Some((st.hwnd, left, top - slide_px, w_px, h_px))
        });

        if let Some((hwnd, left, top, w_px, h_px)) = pos_info {
            unsafe {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, left, top, w_px, h_px, SWP_SHOWWINDOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
                let _ = UpdateWindow(hwnd);
            }
            // Reset the animation clock after the synchronous first paint so heavy flyouts
            // (e.g., Calendar) don't lose the start of their drop tween to D2D resize/paint.
            FLYOUT_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.anim_clock.reset();
                }
            });
            unsafe {
                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                if mode == FlyoutMode::Calendar {
                    let _ = SetTimer(hwnd, FLYOUT_CLOCK_TIMER_ID, 1000, None);
                } else {
                    let _ = KillTimer(hwnd, FLYOUT_CLOCK_TIMER_ID);
                }
                if mode == FlyoutMode::Tray {
                    let _ = SetTimer(hwnd, FLYOUT_TRAY_REFRESH_TIMER_ID, 400, None);
                } else {
                    let _ = KillTimer(hwnd, FLYOUT_TRAY_REFRESH_TIMER_ID);
                }
            }
        }
    }

    pub fn on_connectivity_updated(state: &ShellState) {
        FLYOUT_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.connectivity = state.connectivity.clone();
                st.busy_note = None;
                st.vpn_busy = None;
                st.wifi_connecting_ssid = None;
                st.wifi_error = state.connectivity.wifi_status_msg.clone();
            }
        });
        Self::sync_state(state);
    }

    pub fn sync_state(state: &ShellState) {
        let repaint = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            if st.connectivity != state.connectivity {
                st.connectivity = state.connectivity.clone();
                st.busy_note = None;
                st.vpn_busy = None;
            }
            st.now_playing = state.now_playing.clone();
            st.notifications = state.notifications.clone();
            st.calendar = state.calendar.clone();
            st.daily_log = state.daily_log.clone();
            st.todo = state.todo.clone();
            st.dlog_working_hours = state.config.daily_log.default_working_hours;
            if !matches!(st.dragging, DragSlider::AppVolume(_)) {
                st.audio_mixer = state.audio_mixer.clone();
            }
            if st.mode == FlyoutMode::Tray
                || st.mode == FlyoutMode::Notifications
                || st.mode == FlyoutMode::AudioMixer
            {
                st.icon_cache = state.icons.snapshot_by_key();
            }
            let max_notif_scroll = st.notifications.items.len().saturating_sub(4);
            if st.notif_scroll > max_notif_scroll {
                st.notif_scroll = max_notif_scroll;
            }
            let max_mixer_scroll = st.audio_mixer.sessions.len().saturating_sub(5);
            if st.mixer_scroll > max_mixer_scroll {
                st.mixer_scroll = max_mixer_scroll;
            }
            let mut resized_rect: Option<(i32, i32, i32, i32)> = None;
            if st.mode == FlyoutMode::AudioMixer {
                let prev_w = st.width_px;
                let prev_h = st.height_px;
                if let Some((l, t, w_px, h_px)) = resize_flyout_for_mode(st) {
                    if st.width_px != prev_w || st.height_px != prev_h {
                        st.height_tween = Tween::settled(st.height_dip);
                        st.target_left_px = l;
                        st.target_top_px = t;
                        resized_rect = Some((l, t, w_px, h_px));
                    }
                }
            }
            let prev_expected_es = st.battery.energy_saver;
            st.battery = query_battery_status();
            if st.mode == FlyoutMode::Battery {
                st.active_power_mode = crate::platform::media_smtc::query_active_power_mode();
                if prev_expected_es && !st.battery.energy_saver && st.battery.ac_plugged {
                    st.energy_saver_ac_blocked = true;
                } else if st.battery.energy_saver || !st.battery.ac_plugged {
                    st.energy_saver_ac_blocked = false;
                }
            }
            st.switch_wifi
                .set_target(if st.connectivity.wifi_radio_on { 1.0 } else { 0.0 });
            st.switch_bt
                .set_target(if st.connectivity.bluetooth_on { 1.0 } else { 0.0 });
            st.switch_energy
                .set_target(if st.battery.energy_saver { 1.0 } else { 0.0 });
            if st.dragging != DragSlider::Volume {
                st.volume_level = state.audio.level;
            }
            st.volume_muted = state.audio.muted;
            if st.dragging != DragSlider::Brightness {
                if let Some(&b) = state.monitor_brightness.values().next() {
                    st.brightness_level = b;
                }
            }
            let effective_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, effective_backdrop);
            let needs_anim = !st.switch_wifi.is_settled()
                || !st.switch_bt.is_settled()
                || !st.switch_energy.is_settled();
            if needs_anim {
                st.anim_clock.reset();
            }
            Some((st.hwnd, needs_anim, resized_rect))
        });
        if let Some((hwnd, needs_anim, resized_rect)) = repaint {
            unsafe {
                if let Some((l, t, w_px, h_px)) = resized_rect {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_TOPMOST,
                        l,
                        t,
                        w_px,
                        h_px,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                if needs_anim {
                    let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                }
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn reset_gpu_target() {
        FLYOUT_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.target = None;
                st.art_bitmap = None;
                st.icon_bitmaps.clear();
                if st.visible {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        });
    }

    pub fn is_tray_open() -> bool {
        FLYOUT_STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|s| s.visible && s.mode == FlyoutMode::Tray)
                .unwrap_or(false)
        })
    }

    pub fn hide() {
        let hwnd_opt = FLYOUT_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            st.last_hidden_mode = Some(st.mode);
            st.last_hidden_at = Some(std::time::Instant::now());
            st.dragging = DragSlider::None;
            st.mouse_pos = None;
            st.hovered_hit = None;
            st.hovered_slider = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hwnd_opt {
            unsafe {
                let _ = KillTimer(hwnd, FLYOUT_PULSE_TIMER_ID);
                let _ = KillTimer(hwnd, FLYOUT_CLOCK_TIMER_ID);
                let _ = KillTimer(hwnd, FLYOUT_TRAY_REFRESH_TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for TopBarFlyouts {
    fn drop(&mut self) {
        FLYOUT_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = KillTimer(st.hwnd, FLYOUT_PULSE_TIMER_ID);
                    let _ = KillTimer(st.hwnd, FLYOUT_CLOCK_TIMER_ID);
                    let _ = KillTimer(st.hwnd, FLYOUT_TRAY_REFRESH_TIMER_ID);
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn resize_flyout_for_mode(st: &mut FlyoutState) -> Option<(i32, i32, i32, i32)> {
    let mon = st.monitor.as_ref()?;
    let (w_dip, h_dip) = match st.mode {
        FlyoutMode::ControlCenter => (CC_W_DIP, CC_H_DIP),
        FlyoutMode::Wifi => (WIFI_W_DIP, WIFI_H_DIP),
        FlyoutMode::Bluetooth => (BT_W_DIP, BT_H_DIP),
        FlyoutMode::Vpn => (VPN_W_DIP, VPN_H_DIP),
        FlyoutMode::Battery => (BAT_W_DIP, BAT_H_DIP),
        FlyoutMode::Media => (
            MEDIA_W_DIP,
            if st.show_lyrics && st.now_playing.lyrics.is_some() {
                MEDIA_LYRICS_H_DIP
            } else {
                MEDIA_H_DIP
            },
        ),
        FlyoutMode::Calendar => (CAL_W_DIP, CAL_H_DIP),
        FlyoutMode::Notifications => (NOTIF_W_DIP, NOTIF_H_DIP),
        FlyoutMode::AudioMixer => {
            let dev_rows = st.audio_mixer.outputs.len().clamp(1, 3) as i32;
            let app_rows = st.audio_mixer.sessions.len().clamp(1, 5) as i32;
            let dynamic_h = 140 + dev_rows * 39 + app_rows * 56;
            (AUDIO_W_DIP, dynamic_h.clamp(300, 560))
        }
        FlyoutMode::Language => {
            let rows = st.input_language.layouts.len().clamp(1, 7) as i32;
            (LANG_W_DIP, 52 + rows * 44 + 42)
        }
        FlyoutMode::Tray => {
            let cols = 5usize;
            let count = st.tray_apps.len().max(1);
            let grid_rows = count.div_ceil(cols).clamp(1, 5) as i32;
            (TRAY_W_DIP, 44 + grid_rows * 50 + 44)
        }
    };
    let w_px = dip_to_px(w_dip, mon.dpi).max(1);
    let h_px = dip_to_px(h_dip, mon.dpi).max(1);
    let gap = dip_to_px(8, mon.dpi);
    let min_left = mon.bounds.left + gap;
    let max_left = (mon.bounds.right - w_px - gap).max(min_left);
    let left = (st.anchor_x_px - w_px / 2).clamp(min_left, max_left);
    let top = st.topbar_bottom_px + gap;

    let size_changed =
        st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
    st.dpi = mon.dpi;
    st.width_px = w_px as u32;
    st.height_px = h_px as u32;
    st.width_dip = w_dip as f32;
    st.height_dip = h_dip as f32;

    if size_changed {
        if let Some(rt) = st.target.as_ref() {
            unsafe {
                rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: st.width_px,
                    height: st.height_px,
                });
            }
        }
    }
    Some((left, top, w_px, h_px))
}

fn flyout_slide_dip(height_dip: f32) -> i32 {
    (height_dip * 0.035).round().clamp(14.0, 22.0) as i32
}

fn slider_fraction(x_dip: f32, rect: (f32, f32, f32, f32)) -> f32 {
    let w = (rect.2 - rect.0).max(1.0);
    ((x_dip - rect.0) / w).clamp(0.0, 1.0)
}

fn in_rect(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

unsafe extern "system" fn flyout_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let cursor_id = FLYOUT_STATE.with(|cell| {
                    let borrow = cell.borrow();
                    let Some(st) = borrow.as_ref() else {
                        return IDC_ARROW;
                    };
                    let dragging_text = matches!(
                        st.dragging,
                        DragSlider::DailyLogText(_) | DragSlider::TodoText
                    );
                    let hovering_text = st.hovered_hit.and_then(|idx| st.hits.get(idx)).is_some_and(
                        |(_, id)| matches!(id, HitId::DailyLogFocus(_) | HitId::TodoFocusInput),
                    );
                    if dragging_text || hovering_text {
                        IDC_IBEAM
                    } else if st.hovered_hit.is_some()
                        || st.hovered_slider
                        || st.dragging != DragSlider::None
                    {
                        IDC_HAND
                    } else {
                        IDC_ARROW
                    }
                });
                unsafe {
                    if let Ok(cur) = LoadCursorW(None, cursor_id) {
                        SetCursor(cur);
                    }
                }
                return LRESULT(1);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_TIMER => {
            if wparam.0 == FLYOUT_PULSE_TIMER_ID {
                let (keep, repaint, slide_pos, resize_wh) = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return (false, false, None, None);
                    };
                    let dt = st.anim_clock.tick_dt();
                    let open_was_active = st.open_tween.is_active();
                    let open_active = st.open_tween.step(dt);
                    let slide_pos = if open_was_active {
                        let t = st.open_tween.value().clamp(0.0, 1.0);
                        let slide_px = dip_to_px(flyout_slide_dip(st.height_dip), st.dpi) as f32;
                        let cur_top = st.target_top_px - ((1.0 - t) * slide_px).round() as i32;
                        Some((st.target_left_px, cur_top))
                    } else {
                        None
                    };
                    let height_active = st.height_tween.step(dt);
                    let resize_wh = if height_active {
                        let cur_h_dip = st.height_tween.value().max(100.0);
                        let cur_h_px = dip_to_px(cur_h_dip.round() as i32, st.dpi).max(1) as u32;
                        st.height_dip = cur_h_dip;
                        if st.height_px != cur_h_px {
                            st.height_px = cur_h_px;
                            if let Some(rt) = st.target.as_ref() {
                                unsafe {
                                    let _ = rt.Resize(&D2D_SIZE_U {
                                        width: st.width_px,
                                        height: st.height_px,
                                    });
                                }
                            }
                            Some((st.width_px as i32, st.height_px as i32))
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let pulse_active = st.pulse.step(dt);
                    if !pulse_active {
                        st.pulse_hit = None;
                    }
                    let sw_w = st.switch_wifi.step(dt);
                    let sw_b = st.switch_bt.step(dt);
                    let sw_e = st.switch_energy.step(dt);
                    let switch_active = sw_w || sw_b || sw_e;
                    let vpn_active = st.vpn_busy.is_some() || st.wifi_connecting_ssid.is_some();
                    if vpn_active {
                        st.vpn_anim_phase = (st.vpn_anim_phase + dt * 4.5) % (std::f32::consts::TAU);
                    }
                    let mut cal_spin_active = false;
                    if st.visible && st.mode == FlyoutMode::Calendar {
                        if st.calendar.loading || st.cal_refresh_spin_min > 0.0 {
                            st.cal_refresh_spin_min = (st.cal_refresh_spin_min - dt).max(0.0);
                            st.cal_refresh_angle = (st.cal_refresh_angle + dt * 420.0) % 360.0;
                            cal_spin_active = true;
                        } else if st.cal_refresh_angle > 0.5 {
                            st.cal_refresh_angle += dt * 420.0;
                            if st.cal_refresh_angle >= 360.0 {
                                st.cal_refresh_angle = 0.0;
                            } else {
                                cal_spin_active = true;
                            }
                        }
                    } else {
                        st.cal_refresh_angle = 0.0;
                        st.cal_refresh_spin_min = 0.0;
                    }
                    let media_live = st.visible
                        && st.mode == FlyoutMode::Media
                        && st.now_playing.is_playing
                        && st.now_playing.duration_ms > 0;
                    let mut media_changed = false;
                    if media_live {
                        let live_ms = live_playback_pos_ms(&st.now_playing);
                        let cur_sec = live_ms / 250; // smooth 4Hz progress + lyric sync
                        if cur_sec != st.media_last_sec {
                            st.media_last_sec = cur_sec;
                            media_changed = true;
                        }
                        if st.show_lyrics {
                            let cur_idx = current_lyric_index(&st.now_playing);
                            if cur_idx != st.lyrics_last_active {
                                st.lyrics_last_active = cur_idx;
                                media_changed = true;
                            }
                        }
                    }
                    let any_paint = pulse_active
                        || switch_active
                        || vpn_active
                        || cal_spin_active
                        || height_active
                        || media_changed;
                    (
                        open_active
                            || pulse_active
                            || switch_active
                            || vpn_active
                            || cal_spin_active
                            || height_active
                            || media_live,
                        any_paint,
                        slide_pos,
                        resize_wh,
                    )
                });
                unsafe {
                    if let Some((lx, ty)) = slide_pos {
                        let _ = SetWindowPos(
                            hwnd,
                            HWND::default(),
                            lx,
                            ty,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    if let Some((w_px, h_px)) = resize_wh {
                        let _ = SetWindowPos(
                            hwnd,
                            HWND::default(),
                            0,
                            0,
                            w_px,
                            h_px,
                            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                        );
                    }
                    if !keep {
                        let _ = KillTimer(hwnd, FLYOUT_PULSE_TIMER_ID);
                    }
                    if repaint {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == FLYOUT_CLOCK_TIMER_ID {
                let repaint = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if !st.visible
                        || st.mode != FlyoutMode::Calendar
                        || st.dlog_input_active
                        || st.todo_input_active
                    {
                        return false;
                    }
                    let now = unsafe { GetLocalTime() };
                    let prev_today = (st.today_year, st.today_month, st.today_day);
                    st.today_year = now.wYear as i32;
                    st.today_month = now.wMonth as i32;
                    st.today_day = now.wDay as i32;
                    if (st.today_year, st.today_month, st.today_day) != prev_today
                        && (st.cal_selected_year, st.cal_selected_month, st.cal_selected_day)
                            == prev_today
                    {
                        st.cal_selected_year = st.today_year;
                        st.cal_selected_month = st.today_month;
                        st.cal_selected_day = st.today_day;
                    }
                    if let Some(until) = st.cal_copied_until {
                        if std::time::Instant::now() >= until {
                            st.cal_copied_until = None;
                        }
                    }
                    true
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == FLYOUT_TRAY_REFRESH_TIMER_ID {
                let bus_opt = FLYOUT_STATE.with(|cell| {
                    let borrow = cell.borrow();
                    let st = borrow.as_ref()?;
                    if st.visible && st.mode == FlyoutMode::Tray {
                        Some(st.bus.clone())
                    } else {
                        None
                    }
                });
                if let Some(bus) = bus_opt {
                    bus.emit(ShellEvent::Ui(UiAction::RefreshTrayFlyout));
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                let keep_tray_open = FLYOUT_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|s| {
                            s.mode == FlyoutMode::Tray
                                && (DockContextMenu::is_visible()
                                    || s.tray_menu_guard_until
                                        .map(|u| std::time::Instant::now() < u)
                                        .unwrap_or(false))
                        })
                        .unwrap_or(false)
                });
                if !keep_tray_open {
                    TopBarFlyouts::hide();
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let cancelled_inner = FLYOUT_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.mode == FlyoutMode::Wifi && st.wifi_pw_target.is_some() {
                            st.wifi_pw_target = None;
                            st.wifi_pw_input.clear();
                            st.wifi_pw_reveal = false;
                            return true;
                        }
                        if st.mode == FlyoutMode::Calendar
                            && st.cal_right_tab == CalRightTab::Todo
                            && st.todo_input_active
                        {
                            st.todo_input_active = false;
                            return true;
                        }
                        if st.mode == FlyoutMode::Calendar
                            && (st.dlog_editing_id.is_some() || st.dlog_input_active)
                        {
                            st.dlog_input_active = false;
                            if st.dlog_editing_id.is_some() {
                                st.dlog_editing_id = None;
                                st.dlog_desc_input.clear();
                                st.dlog_from_input.clear();
                                st.dlog_to_input.clear();
                                st.dlog_dur_input.clear();
                            }
                            st.dlog_error = None;
                            return true;
                        }
                    }
                    false
                });
                if cancelled_inner {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else {
                    TopBarFlyouts::hide();
                }
            } else if vk == VK_TAB.0 {
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                let repaint = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if st.mode != FlyoutMode::Calendar {
                        if st.hits.is_empty() {
                            return false;
                        }
                        let len = st.hits.len();
                        let next = match (st.kbd_focus_hit, shift) {
                            (None, false) => 0,
                            (None, true) => len - 1,
                            (Some(i), false) => (i + 1) % len,
                            (Some(i), true) => if i == 0 { len - 1 } else { i - 1 },
                        };
                        st.kbd_focus_hit = Some(next);
                        return true;
                    }
                    if st.cal_right_tab == CalRightTab::Todo {
                        st.todo_input_active = true;
                        st.todo_input.select_all();
                        return true;
                    }
                    if !st.dlog_input_active {
                        st.dlog_input_active = true;
                        st.dlog_focus = DailyLogField::Description;
                        st.dlog_desc_input.select_all();
                        return true;
                    }
                    st.dlog_focus = match (st.dlog_input_mode, st.dlog_focus, shift) {
                        (DailyLogInputMode::Range, DailyLogField::Description, false) => {
                            DailyLogField::From
                        }
                        (DailyLogInputMode::Range, DailyLogField::From, false) => DailyLogField::To,
                        (DailyLogInputMode::Range, _, false) => DailyLogField::Description,
                        (DailyLogInputMode::Range, DailyLogField::Description, true) => {
                            DailyLogField::To
                        }
                        (DailyLogInputMode::Range, DailyLogField::To, true) => DailyLogField::From,
                        (DailyLogInputMode::Range, _, true) => DailyLogField::Description,
                        (DailyLogInputMode::Duration, DailyLogField::Description, _) => {
                            DailyLogField::Duration
                        }
                        (DailyLogInputMode::Duration, _, _) => DailyLogField::Description,
                    };
                    let focus = st.dlog_focus;
                    st.dlog_field_mut(focus).0.select_all();
                    true
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == FLYOUT_TRAY_REFRESH_TIMER_ID {
                let bus_opt = FLYOUT_STATE.with(|cell| {
                    let borrow = cell.borrow();
                    let st = borrow.as_ref()?;
                    if st.visible && st.mode == FlyoutMode::Tray {
                        Some(st.bus.clone())
                    } else {
                        None
                    }
                });
                if let Some(bus) = bus_opt {
                    bus.emit(ShellEvent::Ui(UiAction::RefreshTrayFlyout));
                }
            } else if vk == VK_RETURN.0 {
                let submit = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let st = borrow.as_mut()?;
                    if st.mode == FlyoutMode::Calendar
                        && st.cal_right_tab == CalRightTab::DailyLog
                        && st.dlog_input_active
                    {
                        let res = submit_daily_log_form(st);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return res;
                    }
                    if st.mode == FlyoutMode::Calendar
                        && st.cal_right_tab == CalRightTab::Todo
                        && st.todo_input_active
                    {
                        let title = st.todo_input.as_str().trim().to_string();
                        if !title.is_empty() {
                            st.todo_input.clear();
                            let priority = st.todo_new_priority;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Some((
                                st.bus.clone(),
                                UiAction::TodoAdd {
                                    title,
                                    priority,
                                    due_date: None,
                                },
                            ));
                        }
                        return None;
                    }
                    if st.mode == FlyoutMode::Wifi {
                        if let Some(net) = st.wifi_pw_target.clone() {
                            if !st.wifi_pw_input.is_empty() {
                                let pw = std::mem::take(&mut st.wifi_pw_input);
                                st.wifi_pw_target = None;
                                st.wifi_pw_reveal = false;
                                st.wifi_error = None;
                                st.wifi_connecting_ssid = Some(net.ssid.clone());
                                st.vpn_anim_phase = 0.0;
                                st.anim_clock.reset();
                                unsafe {
                                    let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 33, None);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return Some((
                                    st.bus.clone(),
                                    UiAction::WifiConnect {
                                        ssid: net.ssid,
                                        profile_name: net.profile_name,
                                        password: Some(pw),
                                        auth_type: net.auth_type,
                                    },
                                ));
                            }
                        }
                    }
                    None
                });
                if let Some((bus, act)) = submit {
                    bus.emit(ShellEvent::Ui(act));
                } else {
                    let click_pt = FLYOUT_STATE.with(|cell| {
                        let borrow = cell.borrow();
                        let st = borrow.as_ref()?;
                        let idx = st.kbd_focus_hit?;
                        let (r, _) = st.hits.get(idx)?;
                        let scale = (st.dpi.max(96) as f32) / 96.0;
                        let cx = (((r.0 + r.2) * 0.5) * scale).round() as i32;
                        let cy = (((r.1 + r.3) * 0.5) * scale).round() as i32;
                        Some((cx, cy))
                    });
                    if let Some((cx, cy)) = click_pt {
                        let lp = LPARAM((((cy as u32 & 0xFFFF) << 16) | (cx as u32 & 0xFFFF)) as isize);
                        unsafe {
                            let _ = PostMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(0), lp);
                        }
                    }
                }
            } else {
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) < 0 };
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                let handled_dlog_edit = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if !st.visible {
                        return false;
                    }
                    let (field, max_len, is_dlog) =
                        if st.mode == FlyoutMode::Calendar
                            && st.cal_right_tab == CalRightTab::DailyLog
                            && st.dlog_input_active
                        {
                            let focus = st.dlog_focus;
                            let (f, m) = st.dlog_field_mut(focus);
                            (f, m, true)
                        } else if st.mode == FlyoutMode::Calendar
                            && st.cal_right_tab == CalRightTab::Todo
                            && st.todo_input_active
                        {
                            (&mut st.todo_input, 120usize, false)
                        } else {
                            return false;
                        };
                    let mut edited = false;
                    let mut handled = true;

                    if vk == VK_LEFT.0 {
                        field.move_left(ctrl, shift);
                    } else if vk == VK_RIGHT.0 {
                        field.move_right(ctrl, shift);
                    } else if vk == VK_HOME.0 {
                        field.move_home(shift);
                    } else if vk == VK_END.0 {
                        field.move_end(shift);
                    } else if vk == VK_BACK.0 {
                        edited = field.backspace(ctrl);
                    } else if vk == VK_DELETE.0 {
                        edited = field.delete(ctrl);
                    } else if ctrl && vk == b'A' as u16 {
                        field.select_all();
                    } else if ctrl && vk == b'C' as u16 {
                        let sel = field.selected_text();
                        if !sel.is_empty() {
                            write_clipboard_text(&sel);
                        }
                    } else if ctrl && vk == b'X' as u16 {
                        if let Some(cut) = field.cut() {
                            write_clipboard_text(&cut);
                            edited = true;
                        }
                    } else if ctrl && vk == b'V' as u16 {
                        if let Some(clip) = read_clipboard_text() {
                            edited = field.insert_str(&clip, max_len);
                        }
                    } else {
                        handled = false;
                    }

                    if edited && is_dlog {
                        st.dlog_error = None;
                    }
                    handled
                });
                if handled_dlog_edit {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return LRESULT(0);
                }

                let cal_repaint = FLYOUT_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if !st.visible
                        || st.mode != FlyoutMode::Calendar
                        || st.dlog_input_active
                        || st.todo_input_active
                    {
                        return false;
                    }
                    let step_days = |st: &mut FlyoutState, delta: i64| {
                        let z = civil_to_days(
                            st.cal_selected_year,
                            st.cal_selected_month,
                            st.cal_selected_day,
                        ) + delta;
                        let (y, m, d) = days_to_civil(z);
                        st.cal_selected_year = y;
                        st.cal_selected_month = m;
                        st.cal_selected_day = d;
                        st.cal_year = y;
                        st.cal_month = m;
                        st.cal_events_scroll = 0;
                    };
                    if vk == VK_LEFT.0 {
                        step_days(st, -1);
                        true
                    } else if vk == VK_RIGHT.0 {
                        step_days(st, 1);
                        true
                    } else if vk == VK_UP.0 {
                        step_days(st, -7);
                        true
                    } else if vk == VK_DOWN.0 {
                        step_days(st, 7);
                        true
                    } else if vk == VK_PRIOR.0 {
                        shift_calendar_month(st, -1);
                        true
                    } else if vk == VK_NEXT.0 {
                        shift_calendar_month(st, 1);
                        true
                    } else if vk == VK_HOME.0 || vk == b'T' as u16 {
                        st.cal_year = st.today_year;
                        st.cal_month = st.today_month;
                        st.cal_selected_year = st.today_year;
                        st.cal_selected_month = st.today_month;
                        st.cal_selected_day = st.today_day;
                        true
                    } else {
                        false
                    }
                });
                if cal_repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else if vk == VK_UP.0
                    || vk == VK_DOWN.0
                    || vk == VK_HOME.0
                    || vk == VK_END.0
                    || vk == VK_SPACE.0
                {
                    let nav_res: Option<(bool, Option<(i32, i32)>)> = FLYOUT_STATE.with(|cell| {
                        let mut borrow = cell.borrow_mut();
                        let st = borrow.as_mut()?;
                        if st.mode == FlyoutMode::Calendar
                            || (st.mode == FlyoutMode::Wifi && st.wifi_pw_target.is_some())
                        {
                            return None;
                        }
                        if st.hits.is_empty() {
                            return None;
                        }
                        if vk == VK_SPACE.0 {
                            let idx = st.kbd_focus_hit?;
                            let (r, _) = st.hits.get(idx)?;
                            let scale = (st.dpi.max(96) as f32) / 96.0;
                            let cx = (((r.0 + r.2) * 0.5) * scale).round() as i32;
                            let cy = (((r.1 + r.3) * 0.5) * scale).round() as i32;
                            return Some((false, Some((cx, cy))));
                        }
                        let len = st.hits.len();
                        let next = if vk == VK_HOME.0 {
                            0
                        } else if vk == VK_END.0 {
                            len - 1
                        } else if vk == VK_DOWN.0 {
                            st.kbd_focus_hit.map(|i| (i + 1) % len).unwrap_or(0)
                        } else {
                            st.kbd_focus_hit
                                .map(|i| if i == 0 { len - 1 } else { i - 1 })
                                .unwrap_or(len - 1)
                        };
                        st.kbd_focus_hit = Some(next);
                        Some((true, None))
                    });
                    if let Some((repaint, click_pt)) = nav_res {
                        if let Some((cx, cy)) = click_pt {
                            let lp = LPARAM(
                                (((cy as u32 & 0xFFFF) << 16) | (cx as u32 & 0xFFFF)) as isize,
                            );
                            unsafe {
                                let _ = PostMessageW(hwnd, WM_LBUTTONDOWN, WPARAM(0), lp);
                            }
                        } else if repaint {
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch_u32 = wparam.0 as u32;
            let repaint = FLYOUT_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if st.mode == FlyoutMode::Calendar
                    && st.cal_right_tab == CalRightTab::Todo
                    && st.todo_input_active
                {
                    if ch_u32 < 32 || ch_u32 == 127 {
                        return false;
                    }
                    return char::from_u32(ch_u32)
                        .map(|c| st.todo_input.insert_char(c, 120))
                        .unwrap_or(false);
                }
                if st.mode == FlyoutMode::Calendar
                    && st.cal_right_tab == CalRightTab::DailyLog
                    && st.dlog_input_active
                {
                    // Control characters (Backspace, Ctrl+A/C/X/V, Ctrl+Backspace 0x7F)
                    // are handled in WM_KEYDOWN with full cursor & selection support.
                    if ch_u32 < 32 || ch_u32 == 127 {
                        return false;
                    }
                    let focus = st.dlog_focus;
                    let (field, max_len) = st.dlog_field_mut(focus);
                    let changed = char::from_u32(ch_u32)
                        .map(|c| field.insert_char(c, max_len))
                        .unwrap_or(false);
                    if changed {
                        st.dlog_error = None;
                    }
                    return changed;
                }
                if st.mode != FlyoutMode::Wifi || st.wifi_pw_target.is_none() {
                    return false;
                }
                if ch_u32 == 8 {
                    // Backspace
                    st.wifi_pw_input.pop().is_some()
                } else if ch_u32 == 22 {
                    // Ctrl+V paste from clipboard
                    if let Some(clip) = read_clipboard_text() {
                        let clean: String = clip
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(63usize.saturating_sub(st.wifi_pw_input.len()))
                            .collect();
                        if !clean.is_empty() {
                            st.wifi_pw_input.push_str(&clean);
                            return true;
                        }
                    }
                    false
                } else if ch_u32 >= 32 {
                    if let Some(c) = char::from_u32(ch_u32) {
                        if st.wifi_pw_input.len() < 63 {
                            st.wifi_pw_input.push(c);
                            return true;
                        }
                    }
                    false
                } else {
                    false
                }
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

            enum Post {
                None,
                Capture,
                Resize(i32, i32, i32, i32, Option<(EventBus, UiAction)>),
                OpenUri(&'static str),
                OpenUrl(String),
                Action(EventBus, UiAction, bool),
            }

            let post = FLYOUT_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return Post::None;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                st.mouse_pos = Some((x, y));

                if st.mode == FlyoutMode::ControlCenter || st.mode == FlyoutMode::Media {
                    if st.mode == FlyoutMode::ControlCenter && in_rect(x, y, st.brightness_slider_rect) {
                        st.dragging = DragSlider::Brightness;
                        let lvl = (slider_fraction(x, st.brightness_slider_rect) * 100.0).round()
                            as u8;
                        st.brightness_level = lvl;
                        st.bus.emit(ShellEvent::Ui(UiAction::SetBrightness(lvl)));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return Post::Capture;
                    }
                    if st.mode == FlyoutMode::Media
                        && st.now_playing.duration_ms > 0
                        && in_rect(x, y, st.seek_bar_rect)
                    {
                        let frac = slider_fraction(x, st.seek_bar_rect);
                        let target_ms =
                            ((st.now_playing.duration_ms as f64) * (frac as f64)).round() as u64;
                        let now_ms = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_millis() as u64)
                            .unwrap_or(0);
                        st.now_playing.position_ms = target_ms;
                        st.now_playing.position_updated_ms = now_ms;
                        st.lyrics_manual_until = None;
                        st.bus.emit(ShellEvent::Ui(UiAction::MediaSeek(target_ms)));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return Post::None;
                    }
                    if in_rect(x, y, st.volume_slider_rect) {
                        st.dragging = DragSlider::Volume;
                        let frac = slider_fraction(x, st.volume_slider_rect);
                        st.volume_level = frac;
                        st.bus.emit(ShellEvent::Ui(UiAction::SetVolume(frac)));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return Post::Capture;
                    }
                } else if st.mode == FlyoutMode::AudioMixer {
                    if let Some((idx, (rect, sid))) = st
                        .app_slider_rects
                        .iter()
                        .enumerate()
                        .find(|(_, (r, _))| in_rect(x, y, *r))
                        .map(|(i, (r, s))| (i, (*r, s.clone())))
                    {
                        st.dragging = DragSlider::AppVolume(idx);
                        let frac = slider_fraction(x, rect);
                        if let Some(sess) = st
                            .audio_mixer
                            .sessions
                            .iter_mut()
                            .find(|s| s.session_id == sid)
                        {
                            sess.volume = frac;
                        }
                        st.bus.emit(ShellEvent::Ui(UiAction::SetAppVolume {
                            session_id: sid,
                            level: frac,
                        }));
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return Post::Capture;
                    }
                }

                let hit_entry = st
                    .hits
                    .iter()
                    .enumerate()
                    .find(|(_, (r, _))| in_rect(x, y, *r))
                    .map(|(idx, (_, id))| (idx, id.clone()));

                if let Some((idx, id)) = hit_entry {
                    st.pulse_hit = Some(idx);
                    st.pulse.start(1.0, 0.0, 0.18);
                    st.anim_clock.reset();
                    unsafe {
                        let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    match id {
                        HitId::OpenWifiSubpage => {
                            st.mode = FlyoutMode::Wifi;
                            st.entered_from_cc = true;
                            st.hovered_hit = None;
                            st.pulse_hit = None;
                            st.busy_note = Some("Scanning…".to_string());
                            if let Some((l, t, w, h)) = resize_flyout_for_mode(st) {
                                return Post::Resize(l, t, w, h, Some((st.bus.clone(), UiAction::WifiScan)));
                            }
                        }
                        HitId::OpenBluetoothSubpage => {
                            st.mode = FlyoutMode::Bluetooth;
                            st.entered_from_cc = true;
                            st.hovered_hit = None;
                            st.pulse_hit = None;
                            if let Some((l, t, w, h)) = resize_flyout_for_mode(st) {
                                return Post::Resize(l, t, w, h, Some((st.bus.clone(), UiAction::WifiScan)));
                            }
                        }
                        HitId::OpenVpnSubpage => {
                            st.mode = FlyoutMode::Vpn;
                            st.entered_from_cc = true;
                            st.hovered_hit = None;
                            st.pulse_hit = None;
                            if let Some((l, t, w, h)) = resize_flyout_for_mode(st) {
                                return Post::Resize(l, t, w, h, Some((st.bus.clone(), UiAction::WifiScan)));
                            }
                        }
                        HitId::OpenAudioMixerSubpage => {
                            st.mode = FlyoutMode::AudioMixer;
                            st.entered_from_cc = true;
                            st.hovered_hit = None;
                            st.pulse_hit = None;
                            st.mixer_scroll = 0;
                            if let Some((l, t, w, h)) = resize_flyout_for_mode(st) {
                                return Post::Resize(
                                    l,
                                    t,
                                    w,
                                    h,
                                    Some((st.bus.clone(), UiAction::RefreshAudioMixer)),
                                );
                            }
                        }
                        HitId::BackToControlCenter => {
                            st.mode = FlyoutMode::ControlCenter;
                            st.entered_from_cc = false;
                            st.hovered_hit = None;
                            st.pulse_hit = None;
                            st.busy_note = None;
                            if let Some((l, t, w, h)) = resize_flyout_for_mode(st) {
                                return Post::Resize(l, t, w, h, None);
                            }
                        }
                        HitId::WifiToggleOrDisconnect => {
                            let act = if st.connectivity.wifi_connected {
                                st.busy_note = Some("Disconnecting…".to_string());
                                UiAction::WifiDisconnect
                            } else {
                                st.busy_note = Some("Scanning…".to_string());
                                UiAction::WifiScan
                            };
                            return Post::Action(st.bus.clone(), act, false);
                        }
                        HitId::WifiRadioToggle => {
                            let next_on = !st.connectivity.wifi_radio_on;
                            st.connectivity.wifi_radio_on = next_on;
                            st.switch_wifi.set_target(if next_on { 1.0 } else { 0.0 });
                            if !next_on {
                                st.connectivity.wifi_connected = false;
                                st.connectivity.wifi_ssid.clear();
                            } else {
                                st.connectivity.airplane_mode = false;
                            }
                            return Post::Action(st.bus.clone(), UiAction::ToggleWifiRadio, false);
                        }
                        HitId::WifiConnect(net) => {
                            st.wifi_error = None;
                            if !net.saved && net.secured {
                                // Unsaved secured network: open inline Windows-style password prompt.
                                st.wifi_pw_target = Some(net);
                                st.wifi_pw_input.clear();
                                st.wifi_pw_reveal = false;
                                unsafe {
                                    let _ = SetFocus(hwnd);
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return Post::None;
                            }
                            st.wifi_connecting_ssid = Some(net.ssid.clone());
                            st.vpn_anim_phase = 0.0;
                            st.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 33, None);
                            }
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::WifiConnect {
                                    ssid: net.ssid,
                                    profile_name: net.profile_name,
                                    password: None,
                                    auth_type: net.auth_type,
                                },
                                false,
                            );
                        }
                        HitId::WifiPasswordToggleReveal => {
                            st.wifi_pw_reveal = !st.wifi_pw_reveal;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::WifiPasswordCancel => {
                            st.wifi_pw_target = None;
                            st.wifi_pw_input.clear();
                            st.wifi_pw_reveal = false;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::WifiPasswordSubmit => {
                            if let Some(net) = st.wifi_pw_target.clone() {
                                if !st.wifi_pw_input.is_empty() {
                                    let pw = std::mem::take(&mut st.wifi_pw_input);
                                    st.wifi_pw_target = None;
                                    st.wifi_pw_reveal = false;
                                    st.wifi_error = None;
                                    st.wifi_connecting_ssid = Some(net.ssid.clone());
                                    st.vpn_anim_phase = 0.0;
                                    st.anim_clock.reset();
                                    unsafe {
                                        let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 33, None);
                                    }
                                    return Post::Action(
                                        st.bus.clone(),
                                        UiAction::WifiConnect {
                                            ssid: net.ssid,
                                            profile_name: net.profile_name,
                                            password: Some(pw),
                                            auth_type: net.auth_type,
                                        },
                                        false,
                                    );
                                }
                            }
                        }
                        HitId::WifiScan => {
                            st.busy_note = Some("Scanning…".to_string());
                            return Post::Action(st.bus.clone(), UiAction::WifiScan, false);
                        }
                        HitId::WifiSettings => return Post::OpenUri("ms-settings:network-wifi"),
                        HitId::LocationPrivacySettings => {
                            return Post::OpenUri("ms-settings:privacy-location");
                        }
                        HitId::BluetoothToggle => {
                            let next_on = !st.connectivity.bluetooth_on;
                            st.connectivity.bluetooth_on = next_on;
                            st.switch_bt.set_target(if next_on { 1.0 } else { 0.0 });
                            if next_on {
                                st.connectivity.airplane_mode = false;
                            }
                            return Post::Action(st.bus.clone(), UiAction::ToggleBluetooth, false);
                        }
                        HitId::BluetoothSettings => return Post::OpenUri("ms-settings:bluetooth"),
                        HitId::ToggleAirplaneMode => {
                            let enable = !st.connectivity.airplane_mode;
                            st.connectivity.airplane_mode = enable;
                            if enable {
                                st.connectivity.wifi_radio_on = false;
                                st.connectivity.wifi_connected = false;
                                st.connectivity.wifi_ssid.clear();
                                st.connectivity.bluetooth_on = false;
                                st.switch_wifi.set_target(0.0);
                                st.switch_bt.set_target(0.0);
                            }
                            return Post::Action(st.bus.clone(), UiAction::ToggleAirplaneMode, false);
                        }
                        HitId::VpnToggle { name, connect } => {
                            st.vpn_busy = Some((name.clone(), connect));
                            st.vpn_anim_phase = 0.0;
                            st.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 33, None);
                            }
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::VpnToggle { name, connect },
                                false,
                            );
                        }
                        HitId::VpnSettings => return Post::OpenUri("ms-settings:network-vpn"),
                        HitId::ToggleEnergySaver => {
                            st.battery.energy_saver = !st.battery.energy_saver;
                            st.energy_saver_ac_blocked = false;
                            st.switch_energy
                                .set_target(if st.battery.energy_saver { 1.0 } else { 0.0 });
                            unsafe {
                                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                            }
                            return Post::Action(st.bus.clone(), UiAction::ToggleEnergySaver, false);
                        }
                        HitId::SetPowerMode(mode) => {
                            st.active_power_mode = mode;
                            return Post::Action(st.bus.clone(), UiAction::SetPowerMode(mode), false);
                        }
                        HitId::PowerSettings => return Post::OpenUri("ms-settings:powersleep"),
                        HitId::ToggleLyrics => {
                            let start_h = st.height_dip;
                            st.show_lyrics = !st.show_lyrics;
                            st.lyrics_scroll = 0;
                            let target_h = if st.show_lyrics && st.now_playing.lyrics.is_some() {
                                MEDIA_LYRICS_H_DIP as f32
                            } else {
                                MEDIA_H_DIP as f32
                            };
                            st.height_tween.start(start_h, target_h, 0.22);
                            st.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::ToggleTheme => {
                            return Post::Action(st.bus.clone(), UiAction::ToggleThemeMode, false);
                        }
                        HitId::OpenSettings => {
                            return Post::Action(st.bus.clone(), UiAction::OpenSettings, true);
                        }
                        HitId::MediaPrev => {
                            return Post::Action(st.bus.clone(), UiAction::MediaPrev, false);
                        }
                        HitId::MediaPlayPause => {
                            return Post::Action(st.bus.clone(), UiAction::MediaPlayPause, false);
                        }
                        HitId::MediaNext => {
                            return Post::Action(st.bus.clone(), UiAction::MediaNext, false);
                        }
                        HitId::MediaToggleShuffle => {
                            st.now_playing.shuffle_active = !st.now_playing.shuffle_active;
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::MediaToggleShuffle,
                                false,
                            );
                        }
                        HitId::MediaCycleRepeat => {
                            st.now_playing.repeat_mode = match st.now_playing.repeat_mode {
                                0 => 2,
                                2 => 1,
                                _ => 0,
                            };
                            return Post::Action(st.bus.clone(), UiAction::MediaCycleRepeat, false);
                        }
                        HitId::MediaSeekTo(target_ms) => {
                            let now_ms = std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|d| d.as_millis() as u64)
                                .unwrap_or(0);
                            st.now_playing.position_ms = target_ms;
                            st.now_playing.position_updated_ms = now_ms;
                            st.lyrics_manual_until = None;
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::MediaSeek(target_ms),
                                false,
                            );
                        }
                        HitId::MuteToggle => {
                            return Post::Action(st.bus.clone(), UiAction::ToggleMute, false);
                        }
                        HitId::CalPrevMonth => {
                            shift_calendar_month(st, -1);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::CalNextMonth => {
                            shift_calendar_month(st, 1);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::CalToday => {
                            st.cal_year = st.today_year;
                            st.cal_month = st.today_month;
                            st.cal_selected_year = st.today_year;
                            st.cal_selected_month = st.today_month;
                            st.cal_selected_day = st.today_day;
                            st.cal_events_scroll = 0;
                            st.dlog_scroll = 0;
                            st.dlog_editing_id = None;
                            st.dlog_input_active = false;
                            st.dlog_error = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::CalSelectDay { year, month, day } => {
                            st.cal_year = year;
                            st.cal_month = month;
                            st.cal_selected_year = year;
                            st.cal_selected_month = month;
                            st.cal_selected_day = day;
                            st.cal_events_scroll = 0;
                            st.dlog_scroll = 0;
                            st.dlog_editing_id = None;
                            st.dlog_input_active = false;
                            st.dlog_error = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::CalCopyDate => {
                            let iso = format!(
                                "{:04}-{:02}-{:02}",
                                st.cal_selected_year, st.cal_selected_month, st.cal_selected_day
                            );
                            if write_clipboard_text(&iso) {
                                st.cal_copied_until = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(1600),
                                );
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                        HitId::CalDateTimeSettings => {
                            return Post::OpenUri("ms-settings:dateandtime");
                        }
                        HitId::CalRefresh => {
                            st.cal_refresh_spin_min = 0.55;
                            st.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, FLYOUT_PULSE_TIMER_ID, 16, None);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::Action(st.bus.clone(), UiAction::RefreshCalendar, false);
                        }
                        HitId::CalOpenConfig => {
                            return Post::Action(st.bus.clone(), UiAction::OpenCalendarConfig, true);
                        }
                        HitId::CalOpenUrl(url) => {
                            return Post::OpenUrl(url);
                        }
                        HitId::DailyLogCopySummary => {
                            let date_key = format_date_key(
                                st.cal_selected_year,
                                st.cal_selected_month,
                                st.cal_selected_day,
                            );
                            let target = working_hours_to_minutes(st.dlog_working_hours);
                            let summary = st.daily_log.format_day_summary(&date_key, target);
                            if write_clipboard_text(&summary) {
                                st.dlog_copied_until = Some(
                                    std::time::Instant::now()
                                        + std::time::Duration::from_millis(1600),
                                );
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                        HitId::DailyLogOpenSettings => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::OpenDailyLogSettings,
                                true,
                            );
                        }
                        HitId::DailyLogTargetDec => {
                            let next = ((st.dlog_working_hours * 2.0).round() - 1.0)
                                .max(1.0)
                                / 2.0;
                            st.dlog_working_hours = next;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::DailyLogSetWorkingHours(next),
                                false,
                            );
                        }
                        HitId::DailyLogTargetInc => {
                            let next = ((st.dlog_working_hours * 2.0).round() + 1.0)
                                .min(48.0)
                                / 2.0;
                            st.dlog_working_hours = next;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::DailyLogSetWorkingHours(next),
                                false,
                            );
                        }
                        HitId::DailyLogModeRange => {
                            st.dlog_input_mode = DailyLogInputMode::Range;
                            if st.dlog_focus == DailyLogField::Duration {
                                st.dlog_focus = DailyLogField::From;
                            }
                            st.dlog_error = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::DailyLogModeDuration => {
                            st.dlog_input_mode = DailyLogInputMode::Duration;
                            if matches!(st.dlog_focus, DailyLogField::From | DailyLogField::To) {
                                st.dlog_focus = DailyLogField::Duration;
                            }
                            st.dlog_error = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::DailyLogFocus(field) => {
                            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                            let already_focused = st.dlog_input_active && st.dlog_focus == field;
                            st.dlog_input_active = true;
                            st.dlog_focus = field;
                            st.dlog_error = None;
                            let rect = st.dlog_field_rects[field.index()];
                            let pos = hit_test_field_char_idx(
                                &st.d2d,
                                &st.sub_fmt,
                                st.dlog_field(field),
                                rect,
                                x,
                            );
                            st.dlog_field_mut(field)
                                .0
                                .move_to(pos, shift && already_focused);
                            st.dragging = DragSlider::DailyLogText(field);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::Capture;
                        }
                        HitId::DailyLogSubmit => {
                            let res = submit_daily_log_form(st);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            if let Some((bus, act)) = res {
                                return Post::Action(bus, act, false);
                            }
                        }
                        HitId::DailyLogCancelEdit => {
                            st.dlog_editing_id = None;
                            st.dlog_input_active = false;
                            st.dlog_desc_input.clear();
                            st.dlog_from_input.clear();
                            st.dlog_to_input.clear();
                            st.dlog_dur_input.clear();
                            st.dlog_error = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::DailyLogEdit(id) => {
                            if let Some(entry) =
                                st.daily_log.entries.iter().find(|e| e.id == id).cloned()
                            {
                                st.dlog_editing_id = Some(entry.id);
                                st.dlog_input_active = true;
                                st.dlog_desc_input.set_text(entry.description);
                                if let (Some(f), Some(t)) = (entry.from_minute, entry.to_minute) {
                                    st.dlog_input_mode = DailyLogInputMode::Range;
                                    st.dlog_from_input.set_text(format_time_of_day(f));
                                    st.dlog_to_input.set_text(format_time_of_day(t));
                                    st.dlog_dur_input.clear();
                                } else {
                                    st.dlog_input_mode = DailyLogInputMode::Duration;
                                    st.dlog_dur_input
                                        .set_text(format_duration(entry.duration_minutes));
                                    st.dlog_from_input.clear();
                                    st.dlog_to_input.clear();
                                }
                                st.dlog_focus = DailyLogField::Description;
                                st.dlog_error = None;
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                        }
                        HitId::DailyLogDelete(id) => {
                            if st.dlog_editing_id == Some(id) {
                                st.dlog_editing_id = None;
                                st.dlog_desc_input.clear();
                                st.dlog_from_input.clear();
                                st.dlog_to_input.clear();
                                st.dlog_dur_input.clear();
                            }
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::DailyLogDelete(id),
                                false,
                            );
                        }
                        HitId::CalRightTab(tab) => {
                            st.cal_right_tab = tab;
                            st.dlog_input_active = false;
                            st.todo_input_active = tab == CalRightTab::Todo;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::TodoFocusInput => {
                            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) < 0 };
                            let already_focused = st.todo_input_active;
                            st.todo_input_active = true;
                            let idx = hit_test_field_char_idx(
                                &st.d2d,
                                &st.sub_fmt,
                                &st.todo_input,
                                st.todo_input_rect,
                                x,
                            );
                            st.todo_input.move_to(idx, shift && already_focused);
                            st.dragging = DragSlider::TodoText;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::Capture;
                        }
                        HitId::TodoCycleNewPriority => {
                            st.todo_new_priority = st.todo_new_priority.cycle();
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::TodoSubmit => {
                            let title = st.todo_input.as_str().trim().to_string();
                            if !title.is_empty() {
                                st.todo_input.clear();
                                let priority = st.todo_new_priority;
                                return Post::Action(
                                    st.bus.clone(),
                                    UiAction::TodoAdd {
                                        title,
                                        priority,
                                        due_date: None,
                                    },
                                    false,
                                );
                            }
                        }
                        HitId::TodoSetFilter(f) => {
                            st.todo_filter = f;
                            st.todo_scroll = 0;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                        HitId::TodoToggle(id) => {
                            return Post::Action(st.bus.clone(), UiAction::TodoToggle(id), false);
                        }
                        HitId::TodoCyclePriority(id) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::TodoCyclePriority(id),
                                false,
                            );
                        }
                        HitId::TodoDelete(id) => {
                            return Post::Action(st.bus.clone(), UiAction::TodoDelete(id), false);
                        }
                        HitId::TodoClearCompleted => {
                            st.todo_scroll = 0;
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::TodoClearCompleted,
                                false,
                            );
                        }
                        HitId::TodoOpenFile => {
                            return Post::Action(st.bus.clone(), UiAction::OpenTodoFile, true);
                        }
                        HitId::NotifToggleDnd => {
                            return Post::Action(st.bus.clone(), UiAction::ToggleDoNotDisturb, false);
                        }
                        HitId::NotifClearAll => {
                            st.notif_scroll = 0;
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ClearAllNotifications,
                                false,
                            );
                        }
                        HitId::NotifDismiss(id) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::DismissNotification(id),
                                false,
                            );
                        }
                        HitId::NotifActivate {
                            id,
                            primary_id,
                            app_name,
                            launch_args,
                            activation_type,
                        } => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ActivateNotification {
                                    id,
                                    primary_id,
                                    app_name,
                                    launch_args,
                                    activation_type,
                                },
                                true,
                            );
                        }
                        HitId::NotifSettings => {
                            return Post::OpenUri("ms-settings:notifications");
                        }
                        HitId::NotifFilterApp(app_opt) => {
                            st.notif_app_filter = app_opt;
                            st.notif_scroll = 0;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return Post::None;
                        }
                        HitId::SelectAudioOutput(device_id) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::SetDefaultAudioOutput(device_id),
                                false,
                            );
                        }
                        HitId::SelectAudioInput(device_id) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::SetDefaultAudioInput(device_id),
                                false,
                            );
                        }
                        HitId::ToggleMicMute => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ToggleMicMute,
                                false,
                            );
                        }
                        HitId::ToggleAppMute(session_id) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ToggleAppMute { session_id },
                                false,
                            );
                        }
                        HitId::SoundSettings => {
                            return Post::OpenUri("ms-settings:sound");
                        }
                        HitId::SelectLanguage(hkl) => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::SwitchInputLanguage(hkl),
                                true,
                            );
                        }
                        HitId::LanguageSettings => {
                            return Post::OpenUri("ms-settings:regionlanguage");
                        }
                        HitId::TrayActivate { exe_path, hwnd, .. } => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ActivateTrayApp { exe_path, hwnd },
                                true,
                            );
                        }
                        HitId::TrayNativeOverflow => {
                            return Post::Action(
                                st.bus.clone(),
                                UiAction::ShowNativeTrayOverflow {
                                    anchor_x_px: st.anchor_x_px,
                                    anchor_y_px: st.topbar_bottom_px,
                                },
                                true,
                            );
                        }
                    }
                }
                Post::None
            });

            match post {
                Post::Capture => unsafe {
                    let _ = SetCapture(hwnd);
                },
                Post::Resize(l, t, w, h, maybe_act) => {
                    unsafe {
                        let _ = SetWindowPos(hwnd, HWND_TOPMOST, l, t, w, h, SWP_SHOWWINDOW);
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    if let Some((bus, act)) = maybe_act {
                        bus.emit(ShellEvent::Ui(act));
                    }
                }
                Post::OpenUri(uri) => {
                    TopBarFlyouts::hide();
                    launch_path(uri);
                }
                Post::OpenUrl(url) => {
                    TopBarFlyouts::hide();
                    launch_path(&url);
                }
                Post::Action(bus, act, close_after) => {
                    if close_after {
                        TopBarFlyouts::hide();
                    }
                    bus.emit(ShellEvent::Ui(act));
                }
                Post::None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let repaint = FLYOUT_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                st.mouse_pos = Some((x, y));
                match st.dragging {
                    DragSlider::Brightness => {
                        let lvl = (slider_fraction(x, st.brightness_slider_rect) * 100.0).round()
                            as u8;
                        if lvl != st.brightness_level {
                            st.brightness_level = lvl;
                            st.bus.emit(ShellEvent::Ui(UiAction::SetBrightness(lvl)));
                            return true;
                        }
                        return false;
                    }
                    DragSlider::Volume => {
                        let frac = slider_fraction(x, st.volume_slider_rect);
                        if (frac - st.volume_level).abs() >= 0.01 {
                            st.volume_level = frac;
                            st.bus.emit(ShellEvent::Ui(UiAction::SetVolume(frac)));
                            return true;
                        }
                        return false;
                    }
                    DragSlider::AppVolume(idx) => {
                        if let Some((rect, sid)) = st.app_slider_rects.get(idx).cloned() {
                            let frac = slider_fraction(x, rect);
                            if let Some(sess) = st
                                .audio_mixer
                                .sessions
                                .iter_mut()
                                .find(|s| s.session_id == sid)
                            {
                                if (frac - sess.volume).abs() >= 0.01 {
                                    sess.volume = frac;
                                    st.bus.emit(ShellEvent::Ui(UiAction::SetAppVolume {
                                        session_id: sid,
                                        level: frac,
                                    }));
                                    return true;
                                }
                            }
                        }
                        return false;
                    }
                    DragSlider::DailyLogText(field) => {
                        let rect = st.dlog_field_rects[field.index()];
                        let pos = hit_test_field_char_idx(
                            &st.d2d,
                            &st.sub_fmt,
                            st.dlog_field(field),
                            rect,
                            x,
                        );
                        let (tf, _) = st.dlog_field_mut(field);
                        if tf.cursor != pos {
                            tf.move_to(pos, true);
                            return true;
                        }
                        return false;
                    }
                    DragSlider::TodoText => {
                        let pos = hit_test_field_char_idx(
                            &st.d2d,
                            &st.sub_fmt,
                            &st.todo_input,
                            st.todo_input_rect,
                            x,
                        );
                        if st.todo_input.cursor != pos {
                            st.todo_input.move_to(pos, true);
                            return true;
                        }
                        return false;
                    }
                    DragSlider::None => {
                        if st.mode == FlyoutMode::Calendar {
                            st.cal_hover_schedule = in_rect(x, y, st.cal_schedule_rect);
                        }
                        let new_h = st.hits.iter().position(|(r, _)| in_rect(x, y, *r));
                        st.hovered_slider = (st.mode == FlyoutMode::ControlCenter
                            && in_rect(x, y, st.brightness_slider_rect))
                            || ((st.mode == FlyoutMode::ControlCenter
                                || st.mode == FlyoutMode::Media)
                                && in_rect(x, y, st.volume_slider_rect))
                            || (st.mode == FlyoutMode::Media
                                && st.now_playing.duration_ms > 0
                                && in_rect(x, y, st.seek_bar_rect))
                            || (st.mode == FlyoutMode::AudioMixer
                                && st.app_slider_rects.iter().any(|(r, _)| in_rect(x, y, *r)));
                        let need_track = !st.tracking_mouse;
                        st.tracking_mouse = true;
                        if need_track {
                            let mut tme = TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: hwnd,
                                dwHoverTime: 0,
                            };
                            unsafe {
                                let _ = TrackMouseEvent(&mut tme);
                            }
                        }
                        if new_h != st.hovered_hit {
                            st.hovered_hit = new_h;
                            return true;
                        }
                        false
                    }
                }
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let repaint = FLYOUT_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    st.mouse_pos = None;
                    st.hovered_hit.take().is_some()
                } else {
                    false
                }
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let action = FLYOUT_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                if st.mode != FlyoutMode::Tray {
                    return None;
                }
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                for (rect, hit) in &st.hits {
                    if in_rect(x, y, *rect) {
                        if let HitId::TrayActivate {
                            app_name,
                            tooltip,
                            app_key,
                            exe_path,
                            hwnd,
                        } = hit
                        {
                            let mut pt = windows::Win32::Foundation::POINT::default();
                            unsafe {
                                let _ = windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt);
                            }
                            let mon_id = st
                                .monitor
                                .as_ref()
                                .map(|m| m.id.clone())
                                .unwrap_or_default();
                            // Keep the Tray flyout open while the app's context menu is shown
                            st.tray_menu_guard_until = Some(
                                std::time::Instant::now() + std::time::Duration::from_millis(900),
                            );
                            return Some((
                                st.bus.clone(),
                                UiAction::TrayContextMenu {
                                    app_name: app_name.clone(),
                                    tooltip: tooltip.clone(),
                                    app_key: app_key.clone(),
                                    exe_path: exe_path.clone(),
                                    hwnd: *hwnd,
                                    cursor_x_px: pt.x,
                                    cursor_y_px: pt.y,
                                    monitor_id: mon_id,
                                },
                            ));
                        }
                    }
                }
                None
            });
            if let Some((bus, act)) = action {
                bus.emit(ShellEvent::Ui(act));
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was_dragging = FLYOUT_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let d = st.dragging != DragSlider::None;
                    st.dragging = DragSlider::None;
                    d
                } else {
                    false
                }
            });
            if was_dragging {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let repaint = FLYOUT_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if st.mode == FlyoutMode::Media && st.show_lyrics {
                    let total = if !st.now_playing.synced_lyrics.is_empty() {
                        st.now_playing.synced_lyrics.len()
                    } else {
                        st.now_playing
                            .lyrics
                            .as_ref()
                            .map(|l| l.lines().count())
                            .unwrap_or(0)
                    };
                    if total > 0 {
                        let max_scroll = total.saturating_sub(1);
                        if delta < 0 {
                            st.lyrics_scroll = (st.lyrics_scroll + 1).min(max_scroll);
                        } else {
                            st.lyrics_scroll = st.lyrics_scroll.saturating_sub(1);
                        }
                        st.lyrics_manual_until =
                            Some(std::time::Instant::now() + std::time::Duration::from_secs(6));
                        return true;
                    }
                } else if st.mode == FlyoutMode::Wifi {
                    let count = st
                        .connectivity
                        .wifi_networks
                        .iter()
                        .filter(|n| !n.connected)
                        .count();
                    let max_scroll = count.saturating_sub(5);
                    if delta < 0 {
                        let next = (st.wifi_scroll + 1).min(max_scroll);
                        if next != st.wifi_scroll {
                            st.wifi_scroll = next;
                            return true;
                        }
                    } else if st.wifi_scroll > 0 {
                        st.wifi_scroll = st.wifi_scroll.saturating_sub(1);
                        return true;
                    }
                } else if st.mode == FlyoutMode::Notifications {
                    let max_scroll = st.notifications.items.len().saturating_sub(4);
                    if delta < 0 {
                        let next = (st.notif_scroll + 1).min(max_scroll);
                        if next != st.notif_scroll {
                            st.notif_scroll = next;
                            return true;
                        }
                    } else if st.notif_scroll > 0 {
                        st.notif_scroll = st.notif_scroll.saturating_sub(1);
                        return true;
                    }
                } else if st.mode == FlyoutMode::AudioMixer {
                    let max_scroll = st.audio_mixer.sessions.len().saturating_sub(4);
                    if delta < 0 {
                        let next = (st.mixer_scroll + 1).min(max_scroll);
                        if next != st.mixer_scroll {
                            st.mixer_scroll = next;
                            return true;
                        }
                    } else if st.mixer_scroll > 0 {
                        st.mixer_scroll = st.mixer_scroll.saturating_sub(1);
                        return true;
                    }
                } else if st.mode == FlyoutMode::Calendar {
                    let over_right = st
                        .mouse_pos
                        .is_some_and(|(mx, _)| mx >= CAL_PANEL_W_DIP as f32);
                    if over_right {
                        if st.cal_right_tab == CalRightTab::Todo {
                            let count = st.todo.filtered_items(st.todo_filter).len();
                            let max_scroll = count.saturating_sub(8);
                            if delta < 0 {
                                let next = (st.todo_scroll + 1).min(max_scroll);
                                if next != st.todo_scroll {
                                    st.todo_scroll = next;
                                    return true;
                                }
                            } else if st.todo_scroll > 0 {
                                st.todo_scroll = st.todo_scroll.saturating_sub(1);
                                return true;
                            }
                            return false;
                        }
                        let date_key = format_date_key(
                            st.cal_selected_year,
                            st.cal_selected_month,
                            st.cal_selected_day,
                        );
                        let count = st.daily_log.entries_for_date(&date_key).len();
                        let max_scroll = count.saturating_sub(5);
                        if delta < 0 {
                            let next = (st.dlog_scroll + 1).min(max_scroll);
                            if next != st.dlog_scroll {
                                st.dlog_scroll = next;
                                return true;
                            }
                        } else if st.dlog_scroll > 0 {
                            st.dlog_scroll = st.dlog_scroll.saturating_sub(1);
                            return true;
                        }
                        return false;
                    }
                    let day_count = st
                        .calendar
                        .events
                        .iter()
                        .filter(|e| {
                            e.year == st.cal_selected_year
                                && e.month == st.cal_selected_month
                                && e.day == st.cal_selected_day
                        })
                        .count();
                    if st.cal_hover_schedule && day_count > 3 {
                        let max_scroll = day_count.saturating_sub(3);
                        if delta < 0 {
                            let next = (st.cal_events_scroll + 1).min(max_scroll);
                            if next != st.cal_events_scroll {
                                st.cal_events_scroll = next;
                                return true;
                            }
                        } else if st.cal_events_scroll > 0 {
                            st.cal_events_scroll = st.cal_events_scroll.saturating_sub(1);
                            return true;
                        }
                        return false;
                    }
                    if delta < 0 {
                        shift_calendar_month(st, 1);
                    } else if delta > 0 {
                        shift_calendar_month(st, -1);
                    }
                    return delta != 0;
                } else if st.mode == FlyoutMode::Tray {
                    let max_scroll = st.tray_apps.len().saturating_sub(7);
                    if delta < 0 {
                        let next = (st.tray_scroll + 1).min(max_scroll);
                        if next != st.tray_scroll {
                            st.tray_scroll = next;
                            return true;
                        }
                    } else if st.tray_scroll > 0 {
                        st.tray_scroll = st.tray_scroll.saturating_sub(1);
                        return true;
                    }
                }
                false
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_flyout(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_flyout(hwnd: HWND) {
    FLYOUT_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };

        if st.target.is_none() {
            st.target = st
                .d2d
                .create_hwnd_target(hwnd, st.width_px, st.height_px, st.dpi)
                .ok();
        }
        let Some(rt) = st.target.clone() else {
            return;
        };

        st.hits.clear();
        st.app_slider_rects.clear();
        let w = st.width_dip;
        let h = st.height_dip;
        let tokens = st.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(tokens.backdrop_clear_color(st.backdrop))));
            paint_glass_frame(&rt, w, h, RADIUS_WINDOW, tokens);

            // Signature Liquid Glass ambient radial glow for every flyout surface
            match st.mode {
                FlyoutMode::Media => {
                    // Media paints its own vibrant album-art-reactive radial glow
                }
                _ => {
                    paint_ambient_glow(&rt, w, h, 44.0, 36.0, tokens.accent, 0.19, tokens.is_dark);
                }
            }

            match st.mode {
                FlyoutMode::ControlCenter => paint_control_center(&rt, st),
                FlyoutMode::Wifi => paint_wifi_popover(&rt, st),
                FlyoutMode::Bluetooth => paint_bluetooth_popover(&rt, st),
                FlyoutMode::Vpn => paint_vpn_popover(&rt, st),
                FlyoutMode::Battery => paint_battery_popover(&rt, st),
                FlyoutMode::Media => paint_media_popover(&rt, st),
                FlyoutMode::Calendar => {
                    paint_calendar(&rt, st);
                    let right_top_y = paint_cal_right_tabs(&rt, st, CAL_PANEL_W_DIP as f32);
                    match st.cal_right_tab {
                        CalRightTab::DailyLog => {
                            paint_daily_log_panel(&rt, st, CAL_PANEL_W_DIP as f32, right_top_y);
                        }
                        CalRightTab::Todo => {
                            paint_todo_panel(&rt, st, CAL_PANEL_W_DIP as f32, right_top_y);
                        }
                    }
                }
                FlyoutMode::Notifications => paint_notifications(&rt, st),
                FlyoutMode::AudioMixer => paint_audio_mixer(&rt, st),
                FlyoutMode::Language => paint_language_popover(&rt, st),
                FlyoutMode::Tray => paint_tray_popover(&rt, st),
            }

            // Keep hovered_hit synchronized with the freshly rebuilt hit list
            st.hovered_hit = st
                .mouse_pos
                .and_then(|(mx, my)| st.hits.iter().position(|(r, _)| in_rect(mx, my, *r)));

            // Paint crisp Fluent keyboard focus ring when navigating with Tab / Arrow keys
            if let Some(fidx) = st.kbd_focus_hit {
                if let Some((r, _)) = st.hits.get(fidx) {
                    if let Ok(focus_br) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None) {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: r.0 + 1.0,
                                top: r.1 + 1.0,
                                right: r.2 - 1.0,
                                bottom: r.3 - 1.0,
                            },
                            radiusX: 7.0,
                            radiusY: 7.0,
                        };
                        rt.DrawRoundedRectangle(&rr, &focus_br, 1.75, None);
                    }
                } else {
                    st.kbd_focus_hit = None;
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Flyout D2D target lost; recreating immediately");
                    st.target = None;
                    st.art_bitmap = None;
                    st.icon_bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

struct Palette {
    card: Option<ID2D1SolidColorBrush>,
    hover: Option<ID2D1SolidColorBrush>,
    border: Option<ID2D1SolidColorBrush>,
    tp: Option<ID2D1SolidColorBrush>,
    ts: Option<ID2D1SolidColorBrush>,
    accent: Option<ID2D1SolidColorBrush>,
    accent_fg: Option<ID2D1SolidColorBrush>,
    track: Option<ID2D1SolidColorBrush>,
}

unsafe fn make_palette(rt: &ID2D1HwndRenderTarget, tokens: FluentTokens) -> Palette {
    unsafe {
        Palette {
            card: rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_bg), None).ok(),
            hover: rt.CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None).ok(),
            border: rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_border), None).ok(),
            tp: rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None).ok(),
            ts: rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None).ok(),
            accent: rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None).ok(),
            accent_fg: rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent_fg), None)
                .ok(),
            track: rt.CreateSolidColorBrush(&to_d2d_color(tokens.track_bg), None).ok(),
        }
    }
}


unsafe fn draw_rounded_bitmap(
    rt: &ID2D1HwndRenderTarget,
    bmp: &ID2D1Bitmap,
    rect: D2D_RECT_F,
    radius: f32,
    border: Option<&ID2D1SolidColorBrush>,
) {
    unsafe {
        let sz = bmp.GetSize();
        let w = (rect.right - rect.left).max(1.0);
        let h = (rect.bottom - rect.top).max(1.0);
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: radius,
            radiusY: radius,
        };
        let bprops = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_CLAMP,
            extendModeY: D2D1_EXTEND_MODE_CLAMP,
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        if let Ok(bbrush) = rt.CreateBitmapBrush(bmp, Some(&bprops), None) {
            let mat = Matrix3x2 {
                M11: w / sz.width.max(1.0),
                M12: 0.0,
                M21: 0.0,
                M22: h / sz.height.max(1.0),
                M31: rect.left,
                M32: rect.top,
            };
            bbrush.SetTransform(&mat);
            rt.FillRoundedRectangle(&rr, &bbrush);
        } else {
            rt.DrawBitmap(
                bmp,
                Some(&rect),
                1.0,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
        }
        if let Some(bd) = border {
            rt.DrawRoundedRectangle(&rr, bd, 0.85, None);
        }
    }
}

unsafe fn ensure_art_bitmap(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let cur_hash = st.now_playing.thumbnail_hash;
    if st.art_thumb_hash != cur_hash {
        st.art_thumb_hash = cur_hash;
        st.art_bitmap = None;
        st.art_accent = st
            .now_playing
            .thumbnail
            .as_ref()
            .map(|(w, h, bgra)| extract_album_accent(*w, *h, bgra, st.tokens.accent));
    }
    if st.art_bitmap.is_none() {
        if let Some((w, h, ref bgra)) = st.now_playing.thumbnail {
            if st.art_accent.is_none() {
                st.art_accent = Some(extract_album_accent(w, h, bgra, st.tokens.accent));
            }
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            if let Ok(bmp) = unsafe {
                rt.CreateBitmap(
                    D2D_SIZE_U { width: w, height: h },
                    Some(bgra.as_ptr() as *const _),
                    w * 4,
                    &props,
                )
            } {
                st.art_bitmap = Some(bmp);
            }
        }
    }
}


#[allow(clippy::too_many_arguments)]
unsafe fn draw_slider_card(
    rt: &ID2D1HwndRenderTarget,
    st: &FlyoutState,
    card: D2D_RECT_F,
    slider: (f32, f32, f32, f32),
    title: &str,
    readout: &str,
    frac: f32,
    glyph: char,
    pal: &Palette,
) {
    if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
        unsafe {
            draw_text(
                rt,
                title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: card.left + 12.0,
                    top: card.top + 6.0,
                    right: card.right - 70.0,
                    bottom: card.top + 26.0,
                },
            );
            draw_text(
                rt,
                readout,
                &st.right_fmt,
                sb,
                D2D_RECT_F {
                    left: card.right - 70.0,
                    top: card.top + 6.0,
                    right: card.right - 14.0,
                    bottom: card.top + 26.0,
                },
            );
            draw_fluent_glyph(
                rt,
                &st.icon_md,
                pb,
                glyph,
                D2D_RECT_F {
                    left: card.left + 10.0,
                    top: slider.1,
                    right: card.left + 36.0,
                    bottom: slider.3,
                },
            );
        }
    }

    let cy = (slider.1 + slider.3) * 0.5;
    let slider_accent = if st.mode == FlyoutMode::Media {
        st.art_accent.unwrap_or(st.tokens.accent)
    } else {
        st.tokens.accent
    };
    let is_dragging_any = !matches!(st.dragging, DragSlider::None);
    unsafe {
        paint_slim_slider(
            rt,
            slider.0,
            slider.2,
            cy,
            frac,
            slider_accent,
            st.hovered_slider || is_dragging_any,
            st.tokens,
        );
    }
}


unsafe fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    brush: &ID2D1SolidColorBrush,
    rect: D2D_RECT_F,
) {
    let u16s: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        rt.DrawText(
            &u16s,
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

/// Draws a modern macOS / Windows 11 Fluent 2 pill toggle switch with a smoothly gliding thumb.
unsafe fn draw_toggle_switch(
    rt: &ID2D1HwndRenderTarget,
    rect: (f32, f32, f32, f32),
    anim_t: f32,
    hovered: bool,
    pulse_alpha: Option<f32>,
    tokens: FluentTokens,
) {
    let t = anim_t.clamp(0.0, 1.0);
    let sw_w = (rect.2 - rect.0).max(24.0);
    let sw_h = (rect.3 - rect.1).max(16.0);
    let mut track_col = if let Some(pa) = pulse_alpha {
        tokens.accent.with_alpha(pa)
    } else {
        tokens.track_bg.blend(tokens.accent, t)
    };
    if hovered {
        track_col = ColorRgba {
            r: (track_col.r + 0.06).min(1.0),
            g: (track_col.g + 0.06).min(1.0),
            b: (track_col.b + 0.06).min(1.0),
            a: (track_col.a + 0.10).min(1.0),
        };
    }

    let pill_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: rect.0,
            top: rect.1,
            right: rect.2,
            bottom: rect.3,
        },
        radiusX: sw_h * 0.5,
        radiusY: sw_h * 0.5,
    };

    unsafe {
        if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(track_col), None) {
            rt.FillRoundedRectangle(&pill_rr, &pb);
        }
        if let Ok(bd) = rt.CreateSolidColorBrush(
            &to_d2d_color(tokens.card_border.with_alpha(tokens.card_border.a * 1.15)),
            None,
        ) {
            rt.DrawRoundedRectangle(&pill_rr, &bd, 0.85, None);
        }

        // Gliding circular switch thumb with subtle outer rim
        let knob_r = if hovered {
            sw_h * 0.365
        } else {
            sw_h * 0.335
        };
        let pad_x = sw_h * 0.5;
        let cx = rect.0 + pad_x + (sw_w - pad_x * 2.0) * t;
        let cy = rect.1 + sw_h * 0.5;

        if let Ok(ring) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 42)),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy + 0.6 },
                    radiusX: knob_r + 0.8,
                    radiusY: knob_r + 0.8,
                },
                &ring,
            );
        }
        if let Ok(kb) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 250)),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &kb,
            );
        }
    }
}

unsafe fn draw_card(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    bg: Option<&ID2D1SolidColorBrush>,
    border: Option<&ID2D1SolidColorBrush>,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: RADIUS_CARD,
        radiusY: RADIUS_CARD,
    };
    unsafe {
        if let Some(b) = bg {
            rt.FillRoundedRectangle(&rr, b);
        }
        // Subtle vertical glass sheen for tactile Liquid Glass depth
        let sheen_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 14)),
            },
            D2D1_GRADIENT_STOP {
                position: 0.55,
                color: to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 0)),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 14)),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &sheen_stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = windows::Win32::Graphics::Direct2D::D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: rect.left,
                    y: rect.bottom.max(rect.top + 1.0),
                },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.FillRoundedRectangle(&rr, &grad);
            }
        }
        if let Some(bd) = border {
            rt.DrawRoundedRectangle(&rr, bd, 0.9, None);
        }
        // Subtle top inner specular highlight for tactile Liquid Glass depth
        let inset = RADIUS_CARD.min((rect.right - rect.left) * 0.25);
        if rect.right - rect.left > inset * 2.0 + 4.0 {
            if let Ok(spec) = rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 50)),
                None,
            ) {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: rect.left + inset,
                        y: rect.top + 0.8,
                    },
                    D2D_POINT_2F {
                        x: rect.right - inset,
                        y: rect.top + 0.8,
                    },
                    &spec,
                    0.8,
                    None,
                );
            }
        }
    }
}


unsafe fn get_or_create_icon_bitmap(
    rt: &ID2D1HwndRenderTarget,
    st: &mut FlyoutState,
    app_key: &str,
) -> Option<ID2D1Bitmap> {
    if let Some(existing) = st.icon_bitmaps.get(app_key) {
        return Some(existing.clone());
    }
    let data = st.icon_cache.get(app_key)?;
    if data.width == 0 || data.height == 0 || data.bgra.len() < (data.width * data.height * 4) as usize {
        return None;
    }
    let props = D2D1_BITMAP_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
    };
    let bmp = unsafe {
        rt.CreateBitmap(
            D2D_SIZE_U {
                width: data.width,
                height: data.height,
            },
            Some(data.bgra.as_ptr() as *const _),
            data.width * 4,
            &props,
        )
        .ok()?
    };
    st.icon_bitmaps.insert(app_key.to_string(), bmp.clone());
    Some(bmp)
}

