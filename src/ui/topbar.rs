use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;

use tracing::{debug, warn};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_BRUSH_PROPERTIES, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_EXTEND_MODE_CLAMP, D2D1_ROUNDED_RECT,
    ID2D1Bitmap, ID2D1HwndRenderTarget,
};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::Shell::{
    ABE_TOP, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer,
    LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SetCursor, SetTimer, SetWindowPos, ShowWindow, WM_APP, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{
    BackdropMode, BatteryDisplayStyle, SurfacePlacement, TopbarConfig, TopbarItem,
    default_topbar_right_items,
};
use crate::index::SystemActionKind;
use crate::ipc::{
    ConnectivityInfo, EventBus, NotificationSnapshot, NowPlayingInfo, ShellEvent,
    TilingWorkspaceSnapshot, UiAction,
};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::MonitorInfo;
use crate::platform::telemetry::{
    BatteryStatus, SystemTelemetrySampler, fetch_weather_compact, format_local_clock_with_fmt,
    format_net_speed_compact, query_battery_status, query_input_language,
};
use crate::platform::virtual_desktops::{VirtualDesktopSnapshot, query_virtual_desktops};
use crate::state::icons::decode_embedded_app_icon;
use crate::state::ShellState;

use super::anim::{AnimClock, Tween};
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::dock_menu::{DockContextMenu, MenuAction, MenuEntry};
use super::icons_vec::{
    BatteryPowerState, draw_ac_plug, draw_battery_icon, draw_hazeldeck_logo, draw_lightning_bolt,
};
use super::theme::{
    ColorRgba, FluentTokens, apply_dwm_surface_style, extract_album_accent, paint_glass_frame,
};

const TOPBAR_CLOCK_TIMER_ID: usize = 10;
const TOPBAR_PULSE_TIMER_ID: usize = 11;
const TOPBAR_EQ_TIMER_ID: usize = 12;
const TOPBAR_TELEMETRY_TIMER_ID: usize = 13;
const WM_APP_TOPBAR_APPBAR: u32 = WM_APP + 20;
const WM_MOUSELEAVE: u32 = 0x02A3;

static WEATHER_CACHE: std::sync::Mutex<(Option<std::time::Instant>, String, Option<String>)> =
    std::sync::Mutex::new((None, String::new(), None));

fn get_or_refresh_weather(location: &str) -> Option<String> {
    let mut guard = WEATHER_CACHE.lock().ok()?;
    let stale = guard
        .0
        .map(|t| t.elapsed() >= std::time::Duration::from_secs(1800))
        .unwrap_or(true)
        || guard.1 != location;
    if stale {
        guard.0 = Some(std::time::Instant::now());
        guard.1 = location.to_string();
        let loc_owned = location.to_string();
        std::thread::Builder::new()
            .name("hazeldeck-weather".to_string())
            .spawn(move || {
                if let Some(val) = fetch_weather_compact(&loc_owned) {
                    if let Ok(mut g) = WEATHER_CACHE.lock() {
                        g.2 = Some(val);
                    }
                }
            })
            .ok();
    }
    guard.2.clone()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopBarHit {
    SystemMenu,
    ActiveApp,
    VirtualDesktop(usize),
    TilingWorkspace(usize),
    Clock,
    MediaPill,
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
    Notifications,
}

impl TopBarHit {
    fn to_right_item(self) -> Option<TopbarItem> {
        match self {
            TopBarHit::MediaPill => Some(TopbarItem::Media),
            TopBarHit::Cpu => Some(TopbarItem::Cpu),
            TopBarHit::Ram => Some(TopbarItem::Ram),
            TopBarHit::NetSpeed => Some(TopbarItem::NetSpeed),
            TopBarHit::Weather => Some(TopbarItem::Weather),
            TopBarHit::Search => Some(TopbarItem::Search),
            TopBarHit::Tray => Some(TopbarItem::Tray),
            TopBarHit::Vpn => Some(TopbarItem::Vpn),
            TopBarHit::Wifi => Some(TopbarItem::Wifi),
            TopBarHit::Language => Some(TopbarItem::Language),
            TopBarHit::Battery => Some(TopbarItem::Battery),
            TopBarHit::ControlCenter => Some(TopbarItem::ControlCenter),
            TopBarHit::Notifications => Some(TopbarItem::Notifications),
            _ => None,
        }
    }
}

fn normalized_right_items(configured: &[TopbarItem]) -> Vec<TopbarItem> {
    let mut out = Vec::with_capacity(9);
    for &item in configured {
        if item != TopbarItem::Todo && !out.contains(&item) {
            out.push(item);
        }
    }
    for item in default_topbar_right_items() {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

struct TopBarInstance {
    hwnd: HWND,
    appbar_registered: bool,
    monitor: MonitorInfo,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    visible: bool,
    last_dark: bool,
    last_backdrop: BackdropMode,
    target: Option<ID2D1HwndRenderTarget>,
    brand_icon: Option<ID2D1Bitmap>,
    art_bitmap: Option<ID2D1Bitmap>,
    art_accent: Option<ColorRgba>,
    art_thumb_hash: u64,
    // Cached display snapshot for painting
    tokens: FluentTokens,
    cfg: TopbarConfig,
    active_app: String,
    active_title: String,
    active_hwnd: Option<isize>,
    clock_text: String,
    lang_code: String,
    volume_step: f32,
    battery: BatteryStatus,
    connectivity: ConnectivityInfo,
    now_playing: NowPlayingInfo,
    notifications: NotificationSnapshot,
    mic_in_use: bool,
    mic_muted: bool,
    virtual_desktops: VirtualDesktopSnapshot,
    tiling_workspaces: TilingWorkspaceSnapshot,
    telemetry: SystemTelemetrySampler,
    weather_text: Option<String>,
    telemetry_timer_active: bool,
    topbar_floating: bool,
    hits: Vec<((f32, f32), TopBarHit)>,
    hovered: Option<TopBarHit>,
    pressed: Option<TopBarHit>,
    drag_hit: Option<TopBarHit>,
    drag_item: Option<TopbarItem>,
    drag_start_x_dip: f32,
    drag_cursor_x_dip: f32,
    drag_active: bool,
    tracking_mouse: bool,
    pulse_hit: Option<TopBarHit>,
    pulse: Tween,
    anim_clock: AnimClock,
    eq_phase: f32,
    eq_timer_active: bool,
}

struct TopBarShared {
    d2d: D2dContext,
    bus: EventBus,
    left_fmt: IDWriteTextFormat,
    center_fmt: IDWriteTextFormat,
    right_fmt: IDWriteTextFormat,
    status_text_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    icon_compact_fmt: IDWriteTextFormat,
    icon_chevron_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    instances: HashMap<isize, TopBarInstance>,
}

thread_local! {
    static TOPBAR_STATE: RefCell<Option<TopBarShared>> = const { RefCell::new(None) };
}

/// Manages per-monitor configurable Fluent Glass Top Bar windows.
pub struct TopBarManager;

impl TopBarManager {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let left_fmt = d2d.create_text_format_weighted(12.5, true)?;
        let center_fmt = d2d.create_text_format_weighted(12.5, true)?;
        let right_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let status_text_fmt = d2d.create_text_format_weighted(11.0, true)?;
        let icon_fmt = d2d.create_icon_format(13.0)?;
        let icon_compact_fmt = d2d.create_icon_format(11.5)?;
        let icon_chevron_fmt = d2d.create_icon_format(10.5)?;
        let badge_fmt = d2d.create_text_format_weighted(8.5, true)?;
        d2d.set_single_line_ellipsis(&left_fmt);
        d2d.set_single_line_ellipsis(&center_fmt);
        d2d.set_single_line_ellipsis(&right_fmt);
        d2d.set_single_line_ellipsis(&status_text_fmt);
        unsafe {
            let _ = left_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = left_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = center_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = center_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = right_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = right_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = status_text_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = status_text_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(topbar_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_TopBar"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        TOPBAR_STATE.with(|cell| {
            *cell.borrow_mut() = Some(TopBarShared {
                d2d,
                bus,
                left_fmt,
                center_fmt,
                right_fmt,
                status_text_fmt,
                icon_fmt,
                icon_compact_fmt,
                icon_chevron_fmt,
                badge_fmt,
                instances: HashMap::new(),
            });
        });

        let mgr = Self;
        mgr.sync_monitors_and_state(state);
        Ok(mgr)
    }

    pub fn sync_monitors_and_state(&self, state: &ShellState) {
        let desired_monitors: Vec<&MonitorInfo> = state
            .monitors
            .iter()
            .filter(|m| should_show_topbar_on(m, state))
            .collect();

        TOPBAR_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(shared) = borrow.as_mut() else {
                return;
            };

            let desired_ids: Vec<&str> = desired_monitors.iter().map(|m| m.id.as_str()).collect();
            let to_remove: Vec<isize> = shared
                .instances
                .iter()
                .filter(|(_, inst)| !desired_ids.contains(&inst.monitor.id.as_str()))
                .map(|(&k, _)| k)
                .collect();

            for key in to_remove {
                if let Some(inst) = shared.instances.remove(&key) {
                    if inst.appbar_registered {
                        unregister_top_appbar(inst.hwnd);
                    }
                    unsafe {
                        let _ = KillTimer(inst.hwnd, TOPBAR_CLOCK_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, TOPBAR_PULSE_TIMER_ID);
                        let _ = DestroyWindow(inst.hwnd);
                    }
                }
            }

            let (active_app, active_title, active_hwnd) = active_app_context(state);
            let clock_text = format_local_clock_with_fmt(&state.config.topbar.clock_format);
            let lang_code = query_input_language(active_hwnd).active_code;
            let battery = query_battery_status();
            let virtual_desktops = if state.config.topbar.show_virtual_desktops {
                query_virtual_desktops()
            } else {
                VirtualDesktopSnapshot::default()
            };
            let weather_text = if state.config.topbar.show_weather {
                get_or_refresh_weather(&state.config.topbar.weather_location)
            } else {
                None
            };
            let topbar_floating = state.config.theme.topbar_floating;

            for mon in desired_monitors {
                let height_dip = state.config.monitors.topbar_height_dip as i32;
                let width_px = mon.bounds.width().max(1);
                let height_px = dip_to_px(height_dip, mon.dpi).max(1);
                let width_dip = (width_px as f32) * 96.0 / (mon.dpi.max(96) as f32);
                let is_fullscreen = state.is_monitor_fullscreen(mon);

                let existing_key = shared
                    .instances
                    .iter()
                    .find(|(_, inst)| inst.monitor.id == mon.id)
                    .map(|(&k, _)| k);

                let hwnd_key = if let Some(k) = existing_key {
                    k
                } else {
                    match create_topbar_hwnd(
                        mon.bounds.left,
                        mon.bounds.top,
                        width_px,
                        height_px,
                        state.tokens.is_dark,
                        state.config.general.backdrop,
                    ) {
                        Ok(hwnd) => {
                            let raw = hwnd.0 as isize;
                            let appbar_registered = register_and_position_top_appbar(
                                hwnd,
                                mon.bounds.left,
                                mon.bounds.top,
                                mon.bounds.right,
                                mon.bounds.top + height_px,
                            );
                            unsafe {
                                let _ = SetTimer(hwnd, TOPBAR_CLOCK_TIMER_ID, 1000, None);
                            }
                            shared.instances.insert(
                                raw,
                                TopBarInstance {
                                    hwnd,
                                    appbar_registered,
                                    monitor: mon.clone(),
                                    dpi: mon.dpi,
                                    width_px: width_px as u32,
                                    height_px: height_px as u32,
                                    width_dip,
                                    height_dip: height_dip as f32,
                                    visible: false,
                                    last_dark: state.tokens.is_dark,
                                    last_backdrop: state.config.general.backdrop,
                                    target: None,
                                    brand_icon: None,
                                    art_bitmap: None,
                                    art_accent: None,
                                    art_thumb_hash: 0,
                                    tokens: state.tokens,
                                    cfg: state.config.topbar.clone(),
                                    active_app: active_app.clone(),
                                    active_title: active_title.clone(),
                                    active_hwnd,
                                    clock_text: clock_text.clone(),
                                    lang_code: lang_code.clone(),
                                    volume_step: (state.config.hud.volume_step_percent as f32)
                                        / 100.0,
                                    battery,
                                    connectivity: state.connectivity.clone(),
                                    now_playing: state.now_playing.clone(),
                                    notifications: state.notifications.clone(),
                                    mic_in_use: state.audio_mixer.mic_in_use,
                                    mic_muted: state.audio_mixer.mic_muted,
                                    virtual_desktops: virtual_desktops.clone(),
                                    tiling_workspaces: state.tiling_workspaces.clone(),
                                    telemetry: SystemTelemetrySampler::new(),
                                    weather_text: weather_text.clone(),
                                    telemetry_timer_active: false,
                                    topbar_floating,
                                    hits: Vec::new(),
                                    hovered: None,
                                    pressed: None,
                                    drag_hit: None,
                                    drag_item: None,
                                    drag_start_x_dip: 0.0,
                                    drag_cursor_x_dip: 0.0,
                                    drag_active: false,
                                    tracking_mouse: false,
                                    pulse_hit: None,
                                    pulse: Tween::settled(0.0),
                                    anim_clock: AnimClock::new(),
                                    eq_phase: 0.0,
                                    eq_timer_active: false,
                                },
                            );
                            raw
                        }
                        Err(err) => {
                            warn!(error = %err, monitor = %mon.id, "failed to create TopBar HWND");
                            continue;
                        }
                    }
                };

                if let Some(inst) = shared.instances.get_mut(&hwnd_key) {
                    let size_changed = inst.dpi != mon.dpi
                        || inst.width_px != width_px as u32
                        || inst.height_px != height_px as u32;

                    inst.monitor = mon.clone();
                    inst.dpi = mon.dpi;
                    inst.width_px = width_px as u32;
                    inst.height_px = height_px as u32;
                    inst.width_dip = width_dip;
                    inst.height_dip = height_dip as f32;
                    inst.tokens = state.tokens;
                    inst.cfg = state.config.topbar.clone();
                    inst.active_app = active_app.clone();
                    inst.active_title = active_title.clone();
                    inst.active_hwnd = active_hwnd;
                    inst.clock_text = clock_text.clone();
                    inst.lang_code = lang_code.clone();
                    inst.volume_step = (state.config.hud.volume_step_percent as f32) / 100.0;
                    inst.battery = battery;
                    inst.connectivity = state.connectivity.clone();
                    inst.now_playing = state.now_playing.clone();
                    inst.notifications = state.notifications.clone();
                    inst.mic_in_use = state.audio_mixer.mic_in_use;
                    inst.mic_muted = state.audio_mixer.mic_muted;
                    inst.virtual_desktops = virtual_desktops.clone();
                    inst.tiling_workspaces = state.tiling_workspaces.clone();
                    inst.weather_text = weather_text.clone();
                    inst.topbar_floating = topbar_floating;

                    let want_telemetry = !is_fullscreen
                        && (inst.cfg.show_cpu || inst.cfg.show_ram || inst.cfg.show_net_speed);
                    if want_telemetry && !inst.telemetry_timer_active {
                        inst.telemetry.sample(
                            inst.cfg.show_cpu,
                            inst.cfg.show_ram,
                            inst.cfg.show_net_speed,
                        );
                        unsafe {
                            let _ = SetTimer(inst.hwnd, TOPBAR_TELEMETRY_TIMER_ID, 2000, None);
                        }
                        inst.telemetry_timer_active = true;
                    } else if !want_telemetry && inst.telemetry_timer_active {
                        unsafe {
                            let _ = KillTimer(inst.hwnd, TOPBAR_TELEMETRY_TIMER_ID);
                        }
                        inst.telemetry_timer_active = false;
                    }

                    let want_eq = !is_fullscreen
                        && inst.cfg.show_media
                        && inst.now_playing.has_session
                        && inst.now_playing.is_playing;
                    if want_eq && !inst.eq_timer_active {
                        unsafe {
                            let _ = SetTimer(inst.hwnd, TOPBAR_EQ_TIMER_ID, 85, None);
                        }
                        inst.eq_timer_active = true;
                    } else if !want_eq && inst.eq_timer_active {
                        unsafe {
                            let _ = KillTimer(inst.hwnd, TOPBAR_EQ_TIMER_ID);
                        }
                        inst.eq_timer_active = false;
                    }

                    if inst.last_dark != state.tokens.is_dark
                        || inst.last_backdrop != state.config.general.backdrop
                    {
                        inst.last_dark = state.tokens.is_dark;
                        inst.last_backdrop = state.config.general.backdrop;
                        apply_dwm_surface_style(inst.hwnd, inst.last_dark, inst.last_backdrop);
                    }

                    if !inst.appbar_registered {
                        inst.appbar_registered = register_and_position_top_appbar(
                            inst.hwnd,
                            mon.bounds.left,
                            mon.bounds.top,
                            mon.bounds.right,
                            mon.bounds.top + height_px,
                        );
                    } else if size_changed {
                        position_top_appbar(
                            inst.hwnd,
                            mon.bounds.left,
                            mon.bounds.top,
                            mon.bounds.right,
                            mon.bounds.top + height_px,
                        );
                    }

                    if size_changed {
                        if let Some(rt) = inst.target.as_ref() {
                            unsafe {
                                rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                                let _ = rt.Resize(&D2D_SIZE_U {
                                    width: inst.width_px,
                                    height: inst.height_px,
                                });
                            }
                        }
                    }

                    if is_fullscreen {
                        if inst.visible {
                            unsafe {
                                let _ = ShowWindow(inst.hwnd, SW_HIDE);
                            }
                            inst.visible = false;
                        }
                    } else {
                        let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                        unsafe {
                            let _ = SetWindowPos(
                                inst.hwnd,
                                HWND_TOPMOST,
                                mon.bounds.left,
                                mon.bounds.top,
                                width_px,
                                height_px,
                                flags,
                            );
                            if !inst.visible {
                                let _ = ShowWindow(inst.hwnd, SW_SHOWNOACTIVATE);
                                inst.visible = true;
                            }
                            let _ = InvalidateRect(inst.hwnd, None, false);
                        }
                    }
                }
            }
        });
    }

    pub fn hide_all(&self) {
        TOPBAR_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    if inst.appbar_registered {
                        unregister_top_appbar(inst.hwnd);
                        inst.appbar_registered = false;
                    }
                    unsafe {
                        let _ = ShowWindow(inst.hwnd, SW_HIDE);
                    }
                    inst.visible = false;
                }
            }
        });
    }

    pub fn reset_gpu_targets(&self) {
        TOPBAR_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    inst.target = None;
                    inst.brand_icon = None;
                    inst.art_bitmap = None;
                    if inst.visible {
                        unsafe {
                            let _ = InvalidateRect(inst.hwnd, None, false);
                        }
                    }
                }
            }
        });
    }

    pub fn reassert_appbars(&self) {
        TOPBAR_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    inst.appbar_registered = false;
                }
            }
        });
    }
}

impl Drop for TopBarManager {
    fn drop(&mut self) {
        TOPBAR_STATE.with(|cell| {
            if let Some(mut shared) = cell.borrow_mut().take() {
                for (_, inst) in shared.instances.drain() {
                    if inst.appbar_registered {
                        unregister_top_appbar(inst.hwnd);
                    }
                    unsafe {
                        let _ = KillTimer(inst.hwnd, TOPBAR_CLOCK_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, TOPBAR_PULSE_TIMER_ID);
                        let _ = DestroyWindow(inst.hwnd);
                    }
                }
            }
        });
    }
}

fn register_and_position_top_appbar(
    hwnd: HWND,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
) -> bool {
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APP_TOPBAR_APPBAR,
        ..Default::default()
    };
    let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut abd) != 0 };
    if ok {
        position_top_appbar(hwnd, left, top, right, bottom);
        debug!(left, top, right, bottom, "registered TopBar AppBar reservation");
    }
    ok
}

fn position_top_appbar(hwnd: HWND, left: i32, top: i32, right: i32, bottom: i32) {
    let height = (bottom - top).max(1);
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: ABE_TOP,
        rc: RECT {
            left,
            top,
            right,
            bottom,
        },
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        abd.rc.bottom = abd.rc.top + height;
        let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
}

fn unregister_top_appbar(hwnd: HWND) {
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

fn should_show_topbar_on(mon: &MonitorInfo, state: &ShellState) -> bool {
    if let Some(ov) = state.config.monitors.find_override(&mon.id, &mon.gdi_name) {
        if !ov.enabled {
            return false;
        }
        if let Some(explicit) = ov.topbar {
            return explicit;
        }
    }
    match state.config.monitors.default_topbar {
        SurfacePlacement::All => true,
        SurfacePlacement::Primary | SurfacePlacement::Active => mon.is_primary,
        SurfacePlacement::None => false,
    }
}

fn active_app_context(state: &ShellState) -> (String, String, Option<isize>) {
    let Some(group) = state.mru.groups().first() else {
        return ("Desktop".to_string(), String::new(), None);
    };
    let app_name = pretty_app_name(&group.app_key);
    let top_hwnd = group.windows.first().copied();
    let title = top_hwnd
        .and_then(|hwnd| state.windows.get_title(hwnd))
        .unwrap_or_default();
    (app_name, title, top_hwnd)
}

pub fn pretty_app_name(app_key: &str) -> String {
    let stem = app_key.strip_suffix(".exe").unwrap_or(app_key);
    let mut chars = stem.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "App".to_string(),
    }
}

fn create_topbar_hwnd(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    is_dark: bool,
    backdrop: BackdropMode,
) -> windows::core::Result<HWND> {
    let hinstance = unsafe { GetModuleHandleW(None)? };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            w!("HazelDeck_TopBar"),
            w!("HazelDeck TopBar"),
            WS_POPUP,
            left,
            top,
            width,
            height,
            HWND::default(),
            None,
            hinstance,
            None,
        )?
    };
    let effective_backdrop = match backdrop {
        BackdropMode::Mica => BackdropMode::Acrylic,
        other => other,
    };
    apply_dwm_surface_style(hwnd, is_dark, effective_backdrop);
    Ok(hwnd)
}

unsafe extern "system" fn topbar_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let raw = hwnd.0 as isize;
                let is_hover = TOPBAR_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .and_then(|s| s.instances.get(&raw))
                        .map(|inst| inst.hovered.is_some())
                        .unwrap_or(false)
                });
                let cursor_id = if is_hover { IDC_HAND } else { IDC_ARROW };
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
            if wparam.0 == TOPBAR_EQ_TIMER_ID {
                let raw = hwnd.0 as isize;
                let keep = TOPBAR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(shared) = borrow.as_mut() else {
                        return false;
                    };
                    let Some(inst) = shared.instances.get_mut(&raw) else {
                        return false;
                    };
                    if !inst.visible || !inst.now_playing.has_session || !inst.now_playing.is_playing
                    {
                        inst.eq_timer_active = false;
                        return false;
                    }
                    inst.eq_phase = (inst.eq_phase + 0.42) % std::f32::consts::TAU;
                    true
                });
                unsafe {
                    if !keep {
                        let _ = KillTimer(hwnd, TOPBAR_EQ_TIMER_ID);
                    } else {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == TOPBAR_PULSE_TIMER_ID {
                let raw = hwnd.0 as isize;
                let (keep_going, repaint) = TOPBAR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(shared) = borrow.as_mut() else {
                        return (false, false);
                    };
                    let Some(inst) = shared.instances.get_mut(&raw) else {
                        return (false, false);
                    };
                    let dt = inst.anim_clock.tick_dt();
                    let active = inst.pulse.step(dt);
                    if !active {
                        inst.pulse_hit = None;
                        inst.pressed = None;
                    }
                    (active, true)
                });
                unsafe {
                    if !keep_going {
                        let _ = KillTimer(hwnd, TOPBAR_PULSE_TIMER_ID);
                    }
                    if repaint {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == TOPBAR_CLOCK_TIMER_ID {
                let raw = hwnd.0 as isize;
                let needs_repaint = TOPBAR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(shared) = borrow.as_mut() else {
                        return false;
                    };
                    let Some(inst) = shared.instances.get_mut(&raw) else {
                        return false;
                    };
                    if !inst.visible {
                        return false;
                    }
                    let new_clock = format_local_clock_with_fmt(&inst.cfg.clock_format);
                    let new_bat = query_battery_status();
                    let new_lang = query_input_language(inst.active_hwnd).active_code;
                    let new_vd = if inst.cfg.show_virtual_desktops {
                        query_virtual_desktops()
                    } else {
                        inst.virtual_desktops.clone()
                    };
                    let new_weather = if inst.cfg.show_weather {
                        get_or_refresh_weather(&inst.cfg.weather_location)
                    } else {
                        None
                    };
                    if new_clock != inst.clock_text
                        || new_bat != inst.battery
                        || new_lang != inst.lang_code
                        || new_vd != inst.virtual_desktops
                        || new_weather != inst.weather_text
                    {
                        inst.clock_text = new_clock;
                        inst.battery = new_bat;
                        inst.lang_code = new_lang;
                        inst.virtual_desktops = new_vd;
                        inst.weather_text = new_weather;
                        true
                    } else {
                        false
                    }
                });
                if needs_repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if wparam.0 == TOPBAR_TELEMETRY_TIMER_ID {
                let raw = hwnd.0 as isize;
                let needs_repaint = TOPBAR_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(shared) = borrow.as_mut() else {
                        return false;
                    };
                    let Some(inst) = shared.instances.get_mut(&raw) else {
                        return false;
                    };
                    if !inst.visible {
                        return false;
                    }
                    inst.telemetry.sample(
                        inst.cfg.show_cpu,
                        inst.cfg.show_ram,
                        inst.cfg.show_net_speed,
                    );
                    true
                });
                if needs_repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;
            let (need_track, repaint) = TOPBAR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(shared) = borrow.as_mut() else {
                    return (false, false);
                };
                let Some(inst) = shared.instances.get_mut(&raw) else {
                    return (false, false);
                };
                let need_track = !inst.tracking_mouse;
                inst.tracking_mouse = true;
                let x_dip = x_px * 96.0 / (inst.dpi.max(96) as f32);
                let mut drag_repaint = false;
                if inst.drag_item.is_some() {
                    inst.drag_cursor_x_dip = x_dip;
                    if !inst.drag_active && (x_dip - inst.drag_start_x_dip).abs() >= 8.0 {
                        inst.drag_active = true;
                    }
                    if inst.drag_active {
                        drag_repaint = true;
                    }
                }
                let new_h = inst
                    .hits
                    .iter()
                    .find(|((l, r), _)| x_dip >= *l && x_dip <= *r)
                    .map(|(_, h)| *h);
                let changed = new_h != inst.hovered || drag_repaint;
                inst.hovered = new_h;
                (need_track, changed)
            });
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
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let raw = hwnd.0 as isize;
            let repaint = TOPBAR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(shared) = borrow.as_mut() else {
                    return false;
                };
                let Some(inst) = shared.instances.get_mut(&raw) else {
                    return false;
                };
                inst.tracking_mouse = false;
                let had_hover = inst.hovered.take().is_some();
                let had_press = inst.pressed.take().is_some();
                had_hover || had_press
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;

            enum UpOutcome {
                None,
                Bus(EventBus, UiAction),
            }

            let (had_capture, outcome, repaint) = TOPBAR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(shared) = borrow.as_mut() else {
                    return (false, UpOutcome::None, false);
                };
                let Some(inst) = shared.instances.get_mut(&raw) else {
                    return (false, UpOutcome::None, false);
                };
                let had_cap = inst.drag_item.is_some();
                let x_dip = x_px * 96.0 / (inst.dpi.max(96) as f32);
                let was_drag = inst.drag_active;
                let dragged_item = inst.drag_item.take();
                let dragged_hit = inst.drag_hit.take();
                inst.drag_active = false;
                let had_press = inst.pressed.take().is_some();

                if was_drag {
                    if let Some(src_item) = dragged_item {
                        let mut visible_items: Vec<(f32, f32, TopbarItem)> = inst
                            .hits
                            .iter()
                            .filter_map(|((l, r), h)| h.to_right_item().map(|it| (*l, *r, it)))
                            .collect();
                        visible_items.sort_by(|a, b| a.0.total_cmp(&b.0));

                        let others: Vec<(f32, TopbarItem)> = visible_items
                            .iter()
                            .filter(|(_, _, it)| *it != src_item)
                            .map(|(l, r, it)| ((*l + *r) * 0.5, *it))
                            .collect();
                        let insert_pos = others
                            .iter()
                            .filter(|(mid, _)| *mid < x_dip)
                            .count();

                        let mut new_visible_order: Vec<TopbarItem> =
                            others.into_iter().map(|(_, it)| it).collect();
                        new_visible_order.insert(insert_pos.min(new_visible_order.len()), src_item);

                        // Preserve relative positions of any hidden items while applying the new visible order
                        let mut full = normalized_right_items(&inst.cfg.right_items);
                        let mut vis_iter = new_visible_order.into_iter();
                        for slot in &mut full {
                            if visible_items.iter().any(|(_, _, v)| v == slot) {
                                if let Some(next_vis) = vis_iter.next() {
                                    *slot = next_vis;
                                }
                            }
                        }
                        if full != inst.cfg.right_items {
                            inst.cfg.right_items = full.clone();
                            return (
                                had_cap,
                                UpOutcome::Bus(
                                    shared.bus.clone(),
                                    UiAction::ReorderTopbarRightItems(full),
                                ),
                                true,
                            );
                        }
                    }
                    return (had_cap, UpOutcome::None, true);
                }

                // Normal click on a reorderable right-cluster item fires on button-up
                if let Some(hit) = dragged_hit {
                    if let Some(((hl, hr), _)) =
                        inst.hits.iter().find(|(_, h)| *h == hit).copied()
                    {
                        let anchor_x = inst.monitor.bounds.left
                            + dip_to_px(((hl + hr) * 0.5).round() as i32, inst.dpi);
                        let topbar_bottom = inst.monitor.bounds.top + inst.height_px as i32;
                        let action = match hit {
                            TopBarHit::MediaPill => Some(UiAction::ToggleMediaFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Search => Some(UiAction::OpenSearch),
                            TopBarHit::Tray => Some(UiAction::ToggleTrayFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Wifi => Some(UiAction::ToggleWifiFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Language => Some(UiAction::ToggleLanguageFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Vpn => Some(UiAction::ToggleVpnFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Battery => Some(UiAction::ToggleBatteryFlyout {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::ControlCenter => Some(UiAction::ToggleControlCenter {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            TopBarHit::Notifications => Some(UiAction::ToggleNotifications {
                                anchor_x_px: anchor_x,
                                topbar_bottom_px: topbar_bottom,
                                monitor_id: inst.monitor.id.clone(),
                            }),
                            _ => None,
                        };
                        if let Some(act) = action {
                            return (had_cap, UpOutcome::Bus(shared.bus.clone(), act), true);
                        }
                    }
                }

                (had_cap, UpOutcome::None, had_press)
            });

            if had_capture {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            if let UpOutcome::Bus(bus, action) = outcome {
                bus.emit(ShellEvent::Ui(action));
            }
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;

            enum ClickOutcome {
                None,
                CaptureOnly,
                Bus(EventBus, UiAction),
                SystemMenu(MonitorInfo, i32, i32, FluentTokens, BackdropMode),
                AppMenu(MonitorInfo, i32, i32, String, Option<isize>, FluentTokens, BackdropMode),
            }

            let outcome = TOPBAR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(shared) = borrow.as_mut() else {
                    return ClickOutcome::None;
                };
                let Some(inst) = shared.instances.get_mut(&raw) else {
                    return ClickOutcome::None;
                };
                let x_dip = x_px * 96.0 / (inst.dpi.max(96) as f32);
                let Some(((hl, hr), hit)) = inst
                    .hits
                    .iter()
                    .find(|((l, r), _)| x_dip >= *l && x_dip <= *r)
                    .copied()
                else {
                    return ClickOutcome::None;
                };

                // Tactile press + pulse feedback animation
                inst.pressed = Some(hit);
                inst.pulse_hit = Some(hit);
                inst.pulse.start(1.0, 0.0, 0.18);
                inst.anim_clock.reset();
                unsafe {
                    let _ = SetTimer(hwnd, TOPBAR_PULSE_TIMER_ID, 16, None);
                    let _ = InvalidateRect(hwnd, None, false);
                }

                // Right-cluster items support click-to-toggle AND drag-to-reorder
                if let Some(right_item) = hit.to_right_item() {
                    inst.drag_hit = Some(hit);
                    inst.drag_item = Some(right_item);
                    inst.drag_start_x_dip = x_dip;
                    inst.drag_cursor_x_dip = x_dip;
                    inst.drag_active = false;
                    return ClickOutcome::CaptureOnly;
                }

                let anchor_x = inst.monitor.bounds.left
                    + dip_to_px(((hl + hr) * 0.5).round() as i32, inst.dpi);
                let topbar_bottom = inst.monitor.bounds.top + inst.height_px as i32;

                match hit {
                    TopBarHit::SystemMenu => ClickOutcome::SystemMenu(
                        inst.monitor.clone(),
                        anchor_x,
                        topbar_bottom + dip_to_px(6, inst.dpi),
                        inst.tokens,
                        inst.last_backdrop,
                    ),
                    TopBarHit::ActiveApp => ClickOutcome::AppMenu(
                        inst.monitor.clone(),
                        anchor_x,
                        topbar_bottom + dip_to_px(6, inst.dpi),
                        inst.active_app.clone(),
                        inst.active_hwnd,
                        inst.tokens,
                        inst.last_backdrop,
                    ),
                    TopBarHit::Clock => ClickOutcome::Bus(
                        shared.bus.clone(),
                        UiAction::ToggleCalendar {
                            anchor_x_px: anchor_x,
                            topbar_bottom_px: topbar_bottom,
                            monitor_id: inst.monitor.id.clone(),
                        },
                    ),
                    TopBarHit::VirtualDesktop(idx) => ClickOutcome::Bus(
                        shared.bus.clone(),
                        UiAction::SwitchVirtualDesktop(idx),
                    ),
                    TopBarHit::TilingWorkspace(idx) => {
                        if let Some(ws) = inst.tiling_workspaces.workspaces.get(idx) {
                            ClickOutcome::Bus(
                                shared.bus.clone(),
                                UiAction::SwitchTilingWorkspace(ws.id.clone()),
                            )
                        } else {
                            ClickOutcome::None
                        }
                    }
                    _ => ClickOutcome::None,
                }
            });

            match outcome {
                ClickOutcome::CaptureOnly => unsafe {
                    let _ = SetCapture(hwnd);
                },
                ClickOutcome::Bus(bus, action) => bus.emit(ShellEvent::Ui(action)),
                ClickOutcome::SystemMenu(mon, ax, ay, tokens, backdrop) => {
                    let entries = vec![
                        MenuEntry::Header("HazelDeck Shell".to_string()),
                        MenuEntry::Item {
                            label: "HazelDeck Settings…".to_string(),
                            icon: Some('\u{E713}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::OpenSettings,
                        },
                        MenuEntry::Item {
                            label: "Spotlight Search".to_string(),
                            icon: Some('\u{E721}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::ToggleSearch,
                        },
                        MenuEntry::Item {
                            label: "Window Overview".to_string(),
                            icon: Some('\u{E7C4}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::EmitUi(UiAction::ToggleOverview),
                        },
                        MenuEntry::Separator,
                        MenuEntry::Item {
                            label: "Task Manager".to_string(),
                            icon: Some('\u{E9D9}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::SystemAction(SystemActionKind::TaskManager),
                        },
                        MenuEntry::Item {
                            label: "Lock Screen".to_string(),
                            icon: Some('\u{E72E}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::SystemAction(SystemActionKind::LockScreen),
                        },
                        MenuEntry::Item {
                            label: "Sleep".to_string(),
                            icon: Some('\u{E708}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::SystemAction(SystemActionKind::Sleep),
                        },
                        MenuEntry::Separator,
                        MenuEntry::Item {
                            label: "Restart…".to_string(),
                            icon: Some('\u{E777}'),
                            checked: false,
                            destructive: true,
                            action: MenuAction::RestartPc,
                        },
                        MenuEntry::Item {
                            label: "Shut Down…".to_string(),
                            icon: Some('\u{E7E8}'),
                            checked: false,
                            destructive: true,
                            action: MenuAction::ShutdownPc,
                        },
                        MenuEntry::Separator,
                        MenuEntry::Item {
                            label: "Restore Windows Taskbar".to_string(),
                            icon: Some('\u{E72C}'),
                            checked: false,
                            destructive: false,
                            action: MenuAction::RestoreTaskbar,
                        },
                        MenuEntry::Item {
                            label: "Quit HazelDeck".to_string(),
                            icon: Some('\u{E7E8}'),
                            checked: false,
                            destructive: true,
                            action: MenuAction::QuitHazelDeck,
                        },
                    ];
                    DockContextMenu::show_entries(ax, ay, false, &mon, entries, tokens, backdrop);
                }
                ClickOutcome::AppMenu(mon, ax, ay, app, active_hwnd, tokens, backdrop) => {
                    if let Some(target) = active_hwnd {
                        let entries = vec![
                            MenuEntry::Header(app),
                            MenuEntry::Item {
                                label: "Minimize Window".to_string(),
                                icon: Some('\u{E921}'),
                                checked: false,
                                destructive: false,
                                action: MenuAction::MinimizeWindow { hwnd: target },
                            },
                            MenuEntry::Item {
                                label: "Close Window".to_string(),
                                icon: Some('\u{E711}'),
                                checked: false,
                                destructive: true,
                                action: MenuAction::CloseWindow { hwnd: target },
                            },
                        ];
                        DockContextMenu::show_entries(
                            ax, ay, false, &mon, entries, tokens, backdrop,
                        );
                    }
                }
                ClickOutcome::None => {}
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let raw = hwnd.0 as isize;
            TOPBAR_STATE.with(|cell| {
                if let Some(shared) = cell.borrow().as_ref() {
                    if let Some(inst) = shared.instances.get(&raw) {
                        if matches!(inst.hovered, Some(TopBarHit::VirtualDesktop(_))) {
                            let step = if delta > 0.0 { -1 } else { 1 };
                            shared
                                .bus
                                .emit(ShellEvent::Ui(UiAction::StepVirtualDesktop(step)));
                        } else {
                            let step = if delta > 0.0 {
                                inst.volume_step
                            } else {
                                -inst.volume_step
                            };
                            shared.bus.emit(ShellEvent::Ui(UiAction::AdjustVolume(step)));
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_topbar(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_topbar(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    TOPBAR_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(shared) = borrow.as_mut() else {
            return;
        };
        let d2d = shared.d2d.clone();
        let left_fmt = shared.left_fmt.clone();
        let center_fmt = shared.center_fmt.clone();
        let right_fmt = shared.right_fmt.clone();
        let status_text_fmt = shared.status_text_fmt.clone();
        let icon_fmt = shared.icon_fmt.clone();
        let icon_compact_fmt = shared.icon_compact_fmt.clone();
        let icon_chevron_fmt = shared.icon_chevron_fmt.clone();
        let badge_fmt = shared.badge_fmt.clone();

        let Some(inst) = shared.instances.get_mut(&raw) else {
            return;
        };

        if inst.target.is_none() {
            inst.target = d2d
                .create_hwnd_target(hwnd, inst.width_px, inst.height_px, inst.dpi)
                .ok();
        }
        let Some(rt) = inst.target.as_ref() else {
            return;
        };

        inst.hits.clear();
        let w = inst.width_dip;
        let h = inst.height_dip;
        let cy = h * 0.5;
        let tokens = inst.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(inst.last_backdrop),
            )));

            let border_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                .ok();
            let tp = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let ts = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                .ok();
    let accent = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None).ok();
            let accent_fg = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent_fg), None)
                .ok();
            let success_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.success), None)
                .ok();
            let danger_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.danger), None)
                .ok();
            let hover_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None)
                .ok();
            let pill_b = rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_bg), None).ok();
            let pulse_val = inst.pulse.value().clamp(0.0, 1.0);
            let pulse_b = rt
                .CreateSolidColorBrush(
                    &to_d2d_color(tokens.accent.with_alpha(0.38 * pulse_val.max(0.25))),
                    None,
                )
                .ok();

            paint_glass_frame(
                rt,
                w,
                h,
                if inst.topbar_floating { 10.0 } else { 0.0 },
                tokens,
            );

            let draw_btn_bg = |hit: TopBarHit, l: f32, r: f32, default_pill: bool| {
                let is_pulsing = inst.pulse_hit == Some(hit) && pulse_val > 0.01;
                let is_pressed = inst.pressed == Some(hit);
                if is_pressed || is_pulsing {
                    if let Some(pb) = pulse_b.as_ref() {
                        let inset = if is_pressed { 1.5 } else { 0.5 * pulse_val };
                        draw_pill(rt, l + inset, r - inset, h, pb, border_brush.as_ref());
                    }
                } else if inst.hovered == Some(hit) {
                    if let Some(hb) = hover_b.as_ref() {
                        draw_pill(rt, l, r, h, hb, border_brush.as_ref());
                    }
                } else if default_pill {
                    if let Some(bg) = pill_b.as_ref() {
                        draw_pill(rt, l, r, h, bg, border_brush.as_ref());
                    }
                }
            };

            if let Some(bb) = border_brush.as_ref() {
                rt.DrawLine(
                    D2D_POINT_2F { x: 0.0, y: h - 0.5 },
                    D2D_POINT_2F { x: w, y: h - 0.5 },
                    bb,
                    1.0,
                    None,
                );
            }

            // LEFT ZONE
            let mut cursor_left = 6.0;
            let mut drew_left_item = false;

            if inst.cfg.show_system_menu {
                let l = cursor_left;
                let r = l + 26.0;
                inst.hits.push(((l, r), TopBarHit::SystemMenu));
                draw_btn_bg(TopBarHit::SystemMenu, l, r, false);
                if inst.brand_icon.is_none() {
                    if let Some(icon) = decode_embedded_app_icon(64) {
                        let props = D2D1_BITMAP_PROPERTIES {
                            pixelFormat: D2D1_PIXEL_FORMAT {
                                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                            },
                            dpiX: 96.0,
                            dpiY: 96.0,
                        };
                        let size_u = D2D_SIZE_U {
                            width: icon.width,
                            height: icon.height,
                        };
                        let pitch = icon.width * 4;
                        inst.brand_icon = rt
                            .CreateBitmap(
                                size_u,
                                Some(icon.bgra.as_ptr() as *const _),
                                pitch,
                                &props,
                            )
                            .ok();
                    }
                }
                if let Some(bmp) = inst.brand_icon.as_ref() {
                    let icon_sz = 18.0_f32;
                    let ix = (((l + r) * 0.5) - icon_sz * 0.5).round();
                    let iy = (cy - icon_sz * 0.5).round();
                    let icon_rect = D2D_RECT_F {
                        left: ix,
                        top: iy,
                        right: ix + icon_sz,
                        bottom: iy + icon_sz,
                    };
                    rt.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else if let Some(lb) = accent.as_ref().or(tp.as_ref()) {
                    draw_hazeldeck_logo(rt, lb, (l + r) * 0.5, cy, 16.0);
                }
                cursor_left = r + 2.0;
                drew_left_item = true;
            }

            if inst.cfg.show_active_app {
                let max_r = (w * 0.30).max(cursor_left + 80.0);
                let max_app_w = (max_r - cursor_left).min(180.0).max(36.0);
                let app_u16: Vec<u16> = inst.active_app.encode_utf16().collect();
                let measured_text_w = d2d
                    .dwrite_factory
                    .CreateTextLayout(&app_u16, &left_fmt, max_app_w, h)
                    .ok()
                    .and_then(|layout| {
                        let mut m = DWRITE_TEXT_METRICS::default();
                        layout.GetMetrics(&mut m).ok().map(|_| m.width)
                    })
                    .unwrap_or_else(|| inst.active_app.chars().count() as f32 * 6.5);
                let app_pad = 8.0_f32;
                let app_w = (measured_text_w.ceil() + app_pad * 2.0).clamp(36.0, max_app_w);
                let app_r = (cursor_left + app_w).min(max_r);
                inst.hits.push(((cursor_left, app_r), TopBarHit::ActiveApp));
                draw_btn_bg(TopBarHit::ActiveApp, cursor_left, app_r, false);
                if let Some(pb) = tp.as_ref() {
                    rt.DrawText(
                        &app_u16,
                        &left_fmt,
                        &D2D_RECT_F {
                            left: cursor_left + app_pad,
                            top: 0.0,
                            right: app_r - app_pad + 2.0,
                            bottom: h,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                cursor_left = app_r + 4.0;
                drew_left_item = true;
            }

            // Tiling WM Workspace pills (GlazeWM / Komorebi) when active, otherwise Windows Virtual Desktops pills
            let left_limit = if inst.cfg.center_clock { w * 0.39 } else { w * 0.55 };
            let has_workspaces = (inst.cfg.show_tiling_wm
                && inst.tiling_workspaces.active
                && !inst.tiling_workspaces.workspaces.is_empty())
                || (inst.cfg.show_virtual_desktops && !inst.virtual_desktops.desktops.is_empty());
            if drew_left_item && has_workspaces && cursor_left + 12.0 < left_limit {
                if let Ok(div_b) = rt.CreateSolidColorBrush(
                    &to_d2d_color(tokens.divider.with_alpha(if tokens.is_dark { 0.16 } else { 0.18 })),
                    None,
                ) {
                    let div_x = cursor_left + 2.0;
                    rt.DrawLine(
                        D2D_POINT_2F { x: div_x, y: cy - 6.0 },
                        D2D_POINT_2F { x: div_x, y: cy + 6.0 },
                        &div_b,
                        1.0,
                        None,
                    );
                }
                cursor_left += 8.0;
            }

            if inst.cfg.show_tiling_wm
                && inst.tiling_workspaces.active
                && !inst.tiling_workspaces.workspaces.is_empty()
            {
                for (idx, ws) in inst.tiling_workspaces.workspaces.iter().enumerate() {
                    let pw = (ws.label.chars().count() as f32 * 7.0 + 14.0).clamp(24.0, 68.0);
                    if cursor_left + pw > left_limit {
                        break;
                    }
                    let l = cursor_left;
                    let r = l + pw;
                    let hit = TopBarHit::TilingWorkspace(idx);
                    inst.hits.push(((l, r), hit));
                    if ws.is_focused {
                        if let Some(ab) = accent.as_ref() {
                            draw_pill(rt, l, r, h, ab, None);
                        }
                    } else {
                        draw_btn_bg(hit, l, r, ws.has_windows);
                    }
                    let text_b = if ws.is_focused {
                        accent_fg.as_ref()
                    } else if ws.has_windows {
                        tp.as_ref()
                    } else {
                        ts.as_ref()
                    };
                    if let Some(tb) = text_b {
                        let lbl: Vec<u16> = ws.label.encode_utf16().collect();
                        rt.DrawText(
                            &lbl,
                            &center_fmt,
                            &D2D_RECT_F {
                                left: l,
                                top: 0.0,
                                right: r,
                                bottom: h,
                            },
                            tb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    cursor_left = r + 3.0;
                }
            } else if inst.cfg.show_virtual_desktops && !inst.virtual_desktops.desktops.is_empty() {
                // GNOME-style workspace indicator: borderless at rest, soft hover capsule,
                // sleek elongated pill for the active desktop + muted dots for others
                let pad_x = 8.0_f32;
                let active_w = 18.0_f32;
                let dot_d = 5.5_f32;
                let dot_gap = 5.0_f32;

                let mut visible_count = 0usize;
                let mut inner_w = 0.0_f32;
                for vd in &inst.virtual_desktops.desktops {
                    let iw = if vd.is_current { active_w } else { dot_d };
                    let next_inner = if visible_count == 0 {
                        iw
                    } else {
                        inner_w + dot_gap + iw
                    };
                    if cursor_left + pad_x * 2.0 + next_inner > left_limit && visible_count > 0 {
                        break;
                    }
                    inner_w = next_inner;
                    visible_count += 1;
                }

                if visible_count > 0 {
                    let pill_l = cursor_left;
                    let pill_r = pill_l + pad_x * 2.0 + inner_w;
                    let pill_h = (h - 8.0).max(14.0);
                    let pill_rad = pill_h * 0.5;
                    let pill_rect = D2D_RECT_F {
                        left: pill_l,
                        top: 4.0,
                        right: pill_r,
                        bottom: (h - 4.0).max(6.0),
                    };
                    let pill_rr = D2D1_ROUNDED_RECT {
                        rect: pill_rect,
                        radiusX: pill_rad,
                        radiusY: pill_rad,
                    };

                    let any_vd_hovered = matches!(inst.hovered, Some(TopBarHit::VirtualDesktop(_)));
                    let any_vd_pressed = matches!(inst.pressed, Some(TopBarHit::VirtualDesktop(_)));
                    if any_vd_pressed {
                        if let Some(bg) = pulse_b.as_ref().or(hover_b.as_ref()) {
                            rt.FillRoundedRectangle(&pill_rr, bg);
                        }
                    } else if any_vd_hovered {
                        if let Some(bg) = hover_b.as_ref() {
                            rt.FillRoundedRectangle(&pill_rr, bg);
                        }
                    }

                    let dot_inactive_b = rt
                        .CreateSolidColorBrush(
                            &to_d2d_color(tokens.text_secondary.with_alpha(0.48)),
                            None,
                        )
                        .ok();
                    let dot_hover_b = rt
                        .CreateSolidColorBrush(
                            &to_d2d_color(tokens.text_primary.with_alpha(0.85)),
                            None,
                        )
                        .ok();

                    let mut dx = pill_l + pad_x;
                    let dot_top = cy - dot_d * 0.5;
                    let dot_bot = cy + dot_d * 0.5;
                    for (idx, vd) in inst
                        .virtual_desktops
                        .desktops
                        .iter()
                        .take(visible_count)
                        .enumerate()
                    {
                        let item_w = if vd.is_current { active_w } else { dot_d };
                        let hit_l = if idx == 0 { pill_l } else { dx - dot_gap * 0.5 };
                        let hit_r = if idx + 1 == visible_count {
                            pill_r
                        } else {
                            dx + item_w + dot_gap * 0.5
                        };
                        let hit = TopBarHit::VirtualDesktop(idx);
                        inst.hits.push(((hit_l, hit_r), hit));

                        let is_hov = inst.hovered == Some(hit);
                        let item_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: dx,
                                top: dot_top,
                                right: dx + item_w,
                                bottom: dot_bot,
                            },
                            radiusX: dot_d * 0.5,
                            radiusY: dot_d * 0.5,
                        };
                        let fill = if vd.is_current {
                            tp.as_ref()
                        } else if is_hov {
                            dot_hover_b.as_ref().or(tp.as_ref())
                        } else {
                            dot_inactive_b.as_ref().or(ts.as_ref())
                        };
                        if let Some(fb) = fill {
                            rt.FillRoundedRectangle(&item_rr, fb);
                        }
                        dx += item_w + dot_gap;
                    }
                }
            }

            // CENTER ZONE: Clock (when center_clock = true)
            if inst.cfg.center_clock {
                let half_w = (((inst.clock_text.chars().count() as f32) * 6.8 + 22.0)
                    .clamp(84.0, 220.0))
                    * 0.5;
                let pill_l = (w * 0.5 - half_w).max(w * 0.30);
                let pill_r = (w * 0.5 + half_w).min(w * 0.70);
                inst.hits.push(((pill_l, pill_r), TopBarHit::Clock));
                draw_btn_bg(TopBarHit::Clock, pill_l, pill_r, false);
                if let Some(pb) = tp.as_ref() {
                    let clock_w: Vec<u16> = inst.clock_text.encode_utf16().collect();
                    rt.DrawText(
                        &clock_w,
                        &center_fmt,
                        &D2D_RECT_F {
                            left: pill_l,
                            top: 0.0,
                            right: pill_r,
                            bottom: h,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // RIGHT ZONE (right-to-left layout)
            let mut cursor_right = w - 8.0;

            if !inst.cfg.center_clock {
                let cw = 136.0;
                let l = cursor_right - cw;
                inst.hits.push(((l, cursor_right), TopBarHit::Clock));
                if inst.hovered == Some(TopBarHit::Clock) {
                    if let Some(hb) = hover_b.as_ref() {
                        draw_pill(rt, l, cursor_right, h, hb, border_brush.as_ref());
                    }
                }
                if let Some(pb) = tp.as_ref() {
                    let clock_w: Vec<u16> = inst.clock_text.encode_utf16().collect();
                    rt.DrawText(
                        &clock_w,
                        &right_fmt,
                        &D2D_RECT_F {
                            left: l,
                            top: 0.0,
                            right: cursor_right - 4.0,
                            bottom: h,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                cursor_right = l - 4.0;
            }

            let right_order = normalized_right_items(&inst.cfg.right_items);
            for &right_item in right_order.iter().rev() {
                match right_item {
                    TopbarItem::Cpu => {
                        if inst.cfg.show_cpu {
                            let label = format!("CPU {}%", inst.telemetry.snapshot.cpu_percent);
                            let pw = 58.0;
                            let l = cursor_right - pw;
                            inst.hits.push(((l, cursor_right), TopBarHit::Cpu));
                            draw_btn_bg(TopBarHit::Cpu, l, cursor_right, true);
                            if let Some(tb) = tp.as_ref() {
                                let wlbl: Vec<u16> = label.encode_utf16().collect();
                                rt.DrawText(
                                    &wlbl,
                                    &status_text_fmt,
                                    &D2D_RECT_F { left: l, top: 0.0, right: cursor_right, bottom: h },
                                    tb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 3.0;
                        }
                    }
                    TopbarItem::Ram => {
                        if inst.cfg.show_ram {
                            let label = format!("RAM {}%", inst.telemetry.snapshot.ram_percent);
                            let pw = 60.0;
                            let l = cursor_right - pw;
                            inst.hits.push(((l, cursor_right), TopBarHit::Ram));
                            draw_btn_bg(TopBarHit::Ram, l, cursor_right, true);
                            if let Some(tb) = tp.as_ref() {
                                let wlbl: Vec<u16> = label.encode_utf16().collect();
                                rt.DrawText(
                                    &wlbl,
                                    &status_text_fmt,
                                    &D2D_RECT_F { left: l, top: 0.0, right: cursor_right, bottom: h },
                                    tb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 3.0;
                        }
                    }
                    TopbarItem::NetSpeed => {
                        if inst.cfg.show_net_speed {
                            let label = format_net_speed_compact(
                                inst.telemetry.snapshot.net_down_bps,
                                inst.telemetry.snapshot.net_up_bps,
                            );
                            let pw = 54.0;
                            let l = cursor_right - pw;
                            inst.hits.push(((l, cursor_right), TopBarHit::NetSpeed));
                            draw_btn_bg(TopBarHit::NetSpeed, l, cursor_right, true);
                            if let Some(tb) = tp.as_ref() {
                                let wlbl: Vec<u16> = label.encode_utf16().collect();
                                rt.DrawText(
                                    &wlbl,
                                    &status_text_fmt,
                                    &D2D_RECT_F { left: l, top: 0.0, right: cursor_right, bottom: h },
                                    tb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 3.0;
                        }
                    }
                    TopbarItem::Weather => {
                        if inst.cfg.show_weather {
                            let label = inst
                                .weather_text
                                .as_deref()
                                .unwrap_or("--°")
                                .to_string();
                            let pw = (label.chars().count() as f32 * 7.0 + 16.0).clamp(42.0, 72.0);
                            let l = cursor_right - pw;
                            inst.hits.push(((l, cursor_right), TopBarHit::Weather));
                            draw_btn_bg(TopBarHit::Weather, l, cursor_right, true);
                            if let Some(tb) = tp.as_ref() {
                                let wlbl: Vec<u16> = label.encode_utf16().collect();
                                rt.DrawText(
                                    &wlbl,
                                    &status_text_fmt,
                                    &D2D_RECT_F { left: l, top: 0.0, right: cursor_right, bottom: h },
                                    tb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 3.0;
                        }
                    }
                    TopbarItem::Todo => {
                        // To-Do List lives inside the Calendar flyout alongside Daily Log.
                    }
                    TopbarItem::Notifications => {
                        if inst.cfg.show_notifications {
                            let unread = inst.notifications.unread_count;
                            let dnd = inst.notifications.do_not_disturb;
                            let show_badge = unread > 0 && !dnd;
                            let btn_w = 28.0;
                            let l = cursor_right - btn_w;
                            inst.hits.push(((l, cursor_right), TopBarHit::Notifications));
                            draw_btn_bg(TopBarHit::Notifications, l, cursor_right, false);

                            let bell_glyph = if dnd { '\u{E7ED}' } else { '\u{EA8F}' };
                            let bell_brush = if dnd { ts.as_ref() } else { tp.as_ref() };
                            if let Some(bb) = bell_brush {
                                draw_fluent_glyph(
                                    rt,
                                    &icon_compact_fmt,
                                    bb,
                                    bell_glyph,
                                    D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                );
                            }
                            if show_badge {
                                // Clean minimalist notification dot (with subtle cutout ring)
                                let dot_cx = cursor_right - 8.0;
                                let dot_cy = cy - 5.0;
                                if let Ok(ring) = rt.CreateSolidColorBrush(
                                    &to_d2d_color(inst.tokens.backdrop_clear_color(
                                        inst.last_backdrop,
                                    )),
                                    None,
                                ) {
                                    rt.FillEllipse(
                                        &D2D1_ELLIPSE {
                                            point: D2D_POINT_2F {
                                                x: dot_cx,
                                                y: dot_cy,
                                            },
                                            radiusX: 4.4,
                                            radiusY: 4.4,
                                        },
                                        &ring,
                                    );
                                }
                                if let Some(ab) = accent.as_ref() {
                                    rt.FillEllipse(
                                        &D2D1_ELLIPSE {
                                            point: D2D_POINT_2F {
                                                x: dot_cx,
                                                y: dot_cy,
                                            },
                                            radiusX: 2.8,
                                            radiusY: 2.8,
                                        },
                                        ab,
                                    );
                                }
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::ControlCenter => {
                        if inst.cfg.show_control_center {
                            let l = cursor_right - 28.0;
                            inst.hits.push(((l, cursor_right), TopBarHit::ControlCenter));
                            draw_btn_bg(TopBarHit::ControlCenter, l, cursor_right, false);
                            if let Some(pb) = tp.as_ref() {
                                draw_fluent_glyph(
                                    rt,
                                    &icon_fmt,
                                    pb,
                                    '\u{E9E9}',
                                    D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                );
                            }
                            if inst.mic_in_use {
                                // Live macOS-style microphone privacy indicator dot (amber when active, red if muted)
                                let dot_col = if inst.mic_muted {
                                    ColorRgba::from_rgba_u8(0xFF, 0x45, 0x3A, 250)
                                } else {
                                    ColorRgba::from_rgba_u8(0xFF, 0x9F, 0x0A, 250)
                                };
                                if let Ok(mb) = rt.CreateSolidColorBrush(&to_d2d_color(dot_col), None) {
                                    rt.FillEllipse(
                                        &D2D1_ELLIPSE {
                                            point: D2D_POINT_2F {
                                                x: cursor_right - 5.5,
                                                y: 6.5,
                                            },
                                            radiusX: 3.0,
                                            radiusY: 3.0,
                                        },
                                        &mb,
                                    );
                                }
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::Language => {
                        if inst.cfg.show_language {
                            let lw = 32.0;
                            let l = cursor_right - lw;
                            inst.hits.push(((l, cursor_right), TopBarHit::Language));
                            draw_btn_bg(TopBarHit::Language, l, cursor_right, false);
                            if let Some(pb) = tp.as_ref() {
                                let lang_u16: Vec<u16> = inst.lang_code.encode_utf16().collect();
                                rt.DrawText(
                                    &lang_u16,
                                    &status_text_fmt,
                                    &D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                    pb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::Battery => {
                        if inst.cfg.show_battery && inst.battery.has_battery {
                            let style = inst.cfg.battery_style;
                            let power_state = if inst.battery.charging {
                                BatteryPowerState::Charging
                            } else if inst.battery.ac_plugged {
                                BatteryPowerState::PluggedNotCharging
                            } else {
                                BatteryPowerState::Battery
                            };
                            let on_ac = power_state != BatteryPowerState::Battery;
                            let bw = match style {
                                BatteryDisplayStyle::Beside => 60.0,
                                BatteryDisplayStyle::Inside => {
                                    if on_ac { 43.0 } else { 34.0 }
                                }
                                BatteryDisplayStyle::IconOnly => 31.0,
                                BatteryDisplayStyle::PercentOnly => {
                                    if on_ac { 46.0 } else { 38.0 }
                                }
                            };
                            let l = cursor_right - bw;
                            inst.hits.push(((l, cursor_right), TopBarHit::Battery));
                            draw_btn_bg(TopBarHit::Battery, l, cursor_right, false);
                            if let (Some(pb), Some(sb), Some(ab)) =
                                (tp.as_ref(), ts.as_ref(), accent.as_ref())
                            {
                                let low_power_col = ColorRgba::from_rgba_u8(245, 188, 28, 255);
                                let low_power_b = rt
                                    .CreateSolidColorBrush(&to_d2d_color(low_power_col), None)
                                    .ok();
                                let bat_outline_col = if inst.battery.percent <= 20 && !on_ac {
                                    inst.tokens.danger.with_alpha(0.85)
                                } else {
                                    inst.tokens.text_primary.with_alpha(0.48)
                                };
                                let bat_outline_b = rt
                                    .CreateSolidColorBrush(&to_d2d_color(bat_outline_col), None)
                                    .ok();
                                let cutout_col = if inst.tokens.is_dark {
                                    ColorRgba::from_rgba_u8(24, 24, 28, 220)
                                } else {
                                    ColorRgba::from_rgba_u8(242, 242, 246, 220)
                                };
                                let cutout_b = rt
                                    .CreateSolidColorBrush(&to_d2d_color(cutout_col), None)
                                    .ok();
                                let bat_fill = if inst.battery.charging {
                                    success_b.as_ref().unwrap_or(ab)
                                } else if inst.battery.energy_saver && !on_ac {
                                    low_power_b.as_ref().unwrap_or(pb)
                                } else if inst.battery.percent <= 20 && !on_ac {
                                    danger_b.as_ref().unwrap_or(pb)
                                } else {
                                    pb
                                };
                                let outline_ref = bat_outline_b.as_ref().unwrap_or(pb);
                                match style {
                                    BatteryDisplayStyle::Beside => {
                                        let pct_u16: Vec<u16> =
                                            format!("{}%", inst.battery.percent)
                                                .encode_utf16()
                                                .collect();
                                        rt.DrawText(
                                            &pct_u16,
                                            &right_fmt,
                                            &D2D_RECT_F {
                                                left: l,
                                                top: 0.0,
                                                right: l + 32.0,
                                                bottom: h,
                                            },
                                            sb,
                                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                            DWRITE_MEASURING_MODE_NATURAL,
                                        );
                                        draw_battery_icon(
                                            rt,
                                            outline_ref,
                                            bat_fill,
                                            pb,
                                            cutout_b.as_ref(),
                                            l + 35.0,
                                            cy,
                                            23.0,
                                            11.5,
                                            inst.battery.percent,
                                            power_state,
                                        );
                                    }
                                    BatteryDisplayStyle::IconOnly => {
                                        draw_battery_icon(
                                            rt,
                                            outline_ref,
                                            bat_fill,
                                            pb,
                                            cutout_b.as_ref(),
                                            l + 4.0,
                                            cy,
                                            23.0,
                                            11.5,
                                            inst.battery.percent,
                                            power_state,
                                        );
                                    }
                                    BatteryDisplayStyle::PercentOnly => {
                                        let pct_u16: Vec<u16> =
                                            format!("{}%", inst.battery.percent)
                                                .encode_utf16()
                                                .collect();
                                        let txt_b = if inst.battery.charging {
                                            success_b.as_ref().unwrap_or(pb)
                                        } else if inst.battery.energy_saver && !on_ac {
                                            low_power_b.as_ref().unwrap_or(pb)
                                        } else if inst.battery.percent <= 20 && !on_ac {
                                            danger_b.as_ref().unwrap_or(pb)
                                        } else {
                                            pb
                                        };
                                        let text_right = if on_ac {
                                            cursor_right - 10.0
                                        } else {
                                            cursor_right
                                        };
                                        rt.DrawText(
                                            &pct_u16,
                                            &status_text_fmt,
                                            &D2D_RECT_F {
                                                left: l,
                                                top: 0.0,
                                                right: text_right,
                                                bottom: h,
                                            },
                                            txt_b,
                                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                            DWRITE_MEASURING_MODE_NATURAL,
                                        );
                                        match power_state {
                                            BatteryPowerState::Charging => {
                                                draw_lightning_bolt(
                                                    rt,
                                                    txt_b,
                                                    None,
                                                    cursor_right - 5.5,
                                                    cy,
                                                    10.5,
                                                );
                                            }
                                            BatteryPowerState::PluggedNotCharging => {
                                                draw_ac_plug(
                                                    rt,
                                                    txt_b,
                                                    None,
                                                    cursor_right - 5.5,
                                                    cy,
                                                    10.0,
                                                );
                                            }
                                            BatteryPowerState::Battery => {}
                                        }
                                    }
                                    BatteryDisplayStyle::Inside => {
                                        let cap_w = 24.0;
                                        let cap_h = 12.0;
                                        let bx = l + 3.5;
                                        let by = (cy - cap_h * 0.5).round();
                                        let body_rr = D2D1_ROUNDED_RECT {
                                            rect: D2D_RECT_F {
                                                left: bx,
                                                top: by,
                                                right: bx + cap_w,
                                                bottom: by + cap_h,
                                            },
                                            radiusX: 3.2,
                                            radiusY: 3.2,
                                        };
                                        let fill_frac =
                                            (inst.battery.percent as f32 / 100.0).clamp(0.0, 1.0);
                                        let fill_col = if inst.battery.charging {
                                            inst.tokens.success.with_alpha(if inst.tokens.is_dark {
                                                0.36
                                            } else {
                                                0.30
                                            })
                                        } else if inst.battery.energy_saver && !on_ac {
                                            low_power_col.with_alpha(if inst.tokens.is_dark {
                                                0.42
                                            } else {
                                                0.36
                                            })
                                        } else if inst.battery.percent <= 20 && !on_ac {
                                            inst.tokens.danger.with_alpha(if inst.tokens.is_dark {
                                                0.40
                                            } else {
                                                0.32
                                            })
                                        } else {
                                            inst.tokens.text_primary.with_alpha(
                                                if inst.tokens.is_dark { 0.18 } else { 0.14 },
                                            )
                                        };
                                        let inner_w = ((cap_w - 3.0) * fill_frac).max(0.0);
                                        if inner_w > 1.0 {
                                            if let Ok(fb) = rt.CreateSolidColorBrush(
                                                &to_d2d_color(fill_col),
                                                None,
                                            ) {
                                                let fill_rr = D2D1_ROUNDED_RECT {
                                                    rect: D2D_RECT_F {
                                                        left: bx + 1.5,
                                                        top: by + 1.5,
                                                        right: bx + 1.5 + inner_w,
                                                        bottom: by + cap_h - 1.5,
                                                    },
                                                    radiusX: 2.0,
                                                    radiusY: 2.0,
                                                };
                                                rt.FillRoundedRectangle(&fill_rr, &fb);
                                            }
                                        }
                                        // Softer macOS-style outline & terminal nub
                                        let stroke_col = if inst.battery.percent <= 20 && !on_ac {
                                            inst.tokens.danger.with_alpha(0.85)
                                        } else {
                                            inst.tokens.text_primary.with_alpha(0.48)
                                        };
                                        if let Ok(stroke_b) = rt.CreateSolidColorBrush(
                                            &to_d2d_color(stroke_col),
                                            None,
                                        ) {
                                            rt.DrawRoundedRectangle(&body_rr, &stroke_b, 1.15, None);
                                            let nub_rr = D2D1_ROUNDED_RECT {
                                                rect: D2D_RECT_F {
                                                    left: bx + cap_w + 1.0,
                                                    top: cy - 2.2,
                                                    right: bx + cap_w + 2.8,
                                                    bottom: cy + 2.2,
                                                },
                                                radiusX: 0.9,
                                                radiusY: 0.9,
                                            };
                                            rt.FillRoundedRectangle(&nub_rr, &stroke_b);
                                        }
                                        // Crisp monochrome percentage number optically centered inside
                                        let num_u16: Vec<u16> = format!("{}", inst.battery.percent)
                                            .encode_utf16()
                                            .collect();
                                        let num_rect = D2D_RECT_F {
                                            left: body_rr.rect.left,
                                            top: body_rr.rect.top - 0.4,
                                            right: body_rr.rect.right,
                                            bottom: body_rr.rect.bottom - 0.4,
                                        };
                                        rt.DrawText(
                                            &num_u16,
                                            &badge_fmt,
                                            &num_rect,
                                            pb,
                                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                            DWRITE_MEASURING_MODE_NATURAL,
                                        );
                                        // Companion bolt / plug indicator beside the nub when on AC
                                        let ac_cx = bx + cap_w + 7.5;
                                        match power_state {
                                            BatteryPowerState::Charging => {
                                                draw_lightning_bolt(
                                                    rt,
                                                    success_b.as_ref().unwrap_or(pb),
                                                    None,
                                                    ac_cx,
                                                    cy,
                                                    10.5,
                                                );
                                            }
                                            BatteryPowerState::PluggedNotCharging => {
                                                draw_ac_plug(rt, pb, None, ac_cx, cy, 10.0);
                                            }
                                            BatteryPowerState::Battery => {}
                                        }
                                    }
                                }
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::Wifi => {
                        if inst.cfg.show_wifi && inst.cfg.show_network {
                            let l = cursor_right - 28.0;
                            inst.hits.push(((l, cursor_right), TopBarHit::Wifi));
                            draw_btn_bg(TopBarHit::Wifi, l, cursor_right, false);
                            if let Some(pb) = tp.as_ref() {
                                let glyph = if inst.connectivity.wifi_connected {
                                    '\u{E701}'
                                } else {
                                    '\u{F384}'
                                };
                                draw_fluent_glyph(
                                    rt,
                                    &icon_fmt,
                                    pb,
                                    glyph,
                                    D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                );
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::Vpn => {
                        if inst.connectivity.vpn_connected {
                            let vpn_w = 54.0;
                            let l = cursor_right - vpn_w;
                            inst.hits.push(((l, cursor_right), TopBarHit::Vpn));
                            if let Some(ab) = accent.as_ref() {
                                let is_pulsing =
                                    inst.pulse_hit == Some(TopBarHit::Vpn) && pulse_val > 0.01;
                                let inset = if inst.pressed == Some(TopBarHit::Vpn) || is_pulsing {
                                    1.0
                                } else {
                                    0.0
                                };
                                draw_pill(rt, l + inset, cursor_right - inset, h, ab, None);
                            }
                            if let Some(fg) = accent_fg.as_ref().or(tp.as_ref()) {
                                draw_fluent_glyph(
                                    rt,
                                    &icon_fmt,
                                    fg,
                                    '\u{E705}',
                                    D2D_RECT_F {
                                        left: l + 3.0,
                                        top: 0.0,
                                        right: l + 21.0,
                                        bottom: h,
                                    },
                                );
                                let vpn_u16: Vec<u16> = "VPN".encode_utf16().collect();
                                rt.DrawText(
                                    &vpn_u16,
                                    &left_fmt,
                                    &D2D_RECT_F {
                                        left: l + 21.0,
                                        top: 0.0,
                                        right: cursor_right - 4.0,
                                        bottom: h,
                                    },
                                    fg,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                            cursor_right = l - 5.0;
                        }
                    }
                    TopbarItem::Tray => {
                        if inst.cfg.show_tray {
                            let l = cursor_right - 28.0;
                            let tray_open = crate::ui::flyouts::TopBarFlyouts::is_tray_open();
                            inst.hits.push(((l, cursor_right), TopBarHit::Tray));
                            if tray_open {
                                if let Ok(ab) = rt.CreateSolidColorBrush(
                                    &to_d2d_color(inst.tokens.accent.with_alpha(0.22)),
                                    None,
                                ) {
                                    draw_pill(rt, l, cursor_right, h, &ab, None);
                                }
                            } else {
                                draw_btn_bg(TopBarHit::Tray, l, cursor_right, false);
                            }
                            let tray_brush = if tray_open {
                                accent.as_ref().or(tp.as_ref())
                            } else {
                                tp.as_ref()
                            };
                            if let Some(pb) = tray_brush {
                                draw_fluent_glyph(
                                    rt,
                                    &icon_chevron_fmt,
                                    pb,
                                    if tray_open { '\u{E70D}' } else { '\u{E70E}' },
                                    D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                );
                            }
                            cursor_right = l - 2.0;
                        }
                    }
                    TopbarItem::Search => {
                        if inst.cfg.show_search_button {
                            let l = cursor_right - 28.0;
                            inst.hits.push(((l, cursor_right), TopBarHit::Search));
                            draw_btn_bg(TopBarHit::Search, l, cursor_right, false);
                            if let Some(pb) = tp.as_ref() {
                                draw_fluent_glyph(
                                    rt,
                                    &icon_compact_fmt,
                                    pb,
                                    '\u{E721}',
                                    D2D_RECT_F {
                                        left: l,
                                        top: 0.0,
                                        right: cursor_right,
                                        bottom: h,
                                    },
                                );
                            }
                            cursor_right = l - 6.0;
                        }
                    }
                    TopbarItem::Media => {
                        // Redesigned Music / Now Playing Pill:
                        // Real album art thumbnail + compact Title · Artist + 3-bar audio wave
                        if inst.cfg.show_media && inst.now_playing.has_session {
                            let title = if inst.now_playing.title.is_empty() {
                                "Now Playing"
                            } else {
                                inst.now_playing.title.as_str()
                            };
                            // Strip " — Album" suffix from artist string in the compact Top Bar pill
                            let clean_artist = inst
                                .now_playing
                                .artist
                                .split(" — ")
                                .next()
                                .unwrap_or("")
                                .split(" - ")
                                .next()
                                .unwrap_or("")
                                .trim();
                            let full_label = if clean_artist.is_empty() {
                                title.to_string()
                            } else {
                                format!("{title} · {clean_artist}")
                            };
                            let est_text_w = (full_label.chars().count() as f32 * 6.4).clamp(58.0, 160.0);
                            let avail_w = (cursor_right - w * 0.58).max(0.0);
                            let pill_w = (28.0 + est_text_w + 24.0).min(avail_w).min(216.0);
                            if pill_w >= 86.0 {
                                let l = cursor_right - pill_w;
                                let r = cursor_right;
                                inst.hits.push(((l, r), TopBarHit::MediaPill));

                                // Sync album art bitmap & dynamic color whenever the thumbnail
                                // content changes (even for the same title/artist when artwork
                                // arrives asynchronously after track change).
                                let cur_thumb_hash = inst.now_playing.thumbnail_hash;
                                if inst.art_thumb_hash != cur_thumb_hash {
                                    inst.art_thumb_hash = cur_thumb_hash;
                                    inst.art_bitmap = None;
                                    inst.art_accent = inst.now_playing.thumbnail.as_ref().map(
                                        |(tw, th, bgra)| {
                                            extract_album_accent(*tw, *th, bgra, inst.tokens.accent)
                                        },
                                    );
                                } else if inst.art_accent.is_none() && cur_thumb_hash != 0 {
                                    inst.art_accent = inst.now_playing.thumbnail.as_ref().map(
                                        |(tw, th, bgra)| {
                                            extract_album_accent(*tw, *th, bgra, inst.tokens.accent)
                                        },
                                    );
                                }
                                let media_accent = inst.art_accent.unwrap_or(inst.tokens.accent);
                                let media_accent_b = rt
                                    .CreateSolidColorBrush(&to_d2d_color(media_accent), None)
                                    .ok();

                                // Subtle album-art-tinted glass pill when playing, crisp card when paused
                                let is_hov = inst.hovered == Some(TopBarHit::MediaPill);
                                let is_press = inst.pressed == Some(TopBarHit::MediaPill);
                                let inset = if is_press { 0.8 } else { 0.0 };
                                let pill_rect = D2D_RECT_F {
                                    left: l + inset,
                                    top: 4.0 + inset,
                                    right: r - inset,
                                    bottom: (h - 4.0 - inset).max(6.0),
                                };
                                let pill_h = (pill_rect.bottom - pill_rect.top).max(16.0);
                                let pill_rad = pill_h * 0.5;
                                let pill_rr = D2D1_ROUNDED_RECT {
                                    rect: pill_rect,
                                    radiusX: pill_rad,
                                    radiusY: pill_rad,
                                };
                                let fill_color = if inst.now_playing.is_playing {
                                    media_accent.with_alpha(if is_hov { 0.24 } else { 0.15 })
                                } else if is_hov {
                                    inst.tokens.card_bg_elevated
                                } else {
                                    inst.tokens.card_bg
                                };
                                let border_color = if inst.now_playing.is_playing {
                                    media_accent.with_alpha(if is_hov { 0.48 } else { 0.30 })
                                } else {
                                    inst.tokens.card_border
                                };
                                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill_color), None) {
                                    rt.FillRoundedRectangle(&pill_rr, &fb);
                                }
                                if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(border_color), None) {
                                    rt.DrawRoundedRectangle(&pill_rr, &bb, 0.9, None);
                                }

                                if inst.art_bitmap.is_none() {
                                    if let Some((tw, th, ref bgra)) = inst.now_playing.thumbnail {
                                        if tw > 0 && th > 0 && bgra.len() >= (tw * th * 4) as usize {
                                            let props = D2D1_BITMAP_PROPERTIES {
                                                pixelFormat: D2D1_PIXEL_FORMAT {
                                                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                                                },
                                                dpiX: 96.0,
                                                dpiY: 96.0,
                                            };
                                            if let Ok(bmp) = rt.CreateBitmap(
                                                D2D_SIZE_U { width: tw, height: th },
                                                Some(bgra.as_ptr() as *const _),
                                                tw * 4,
                                                &props,
                                            ) {
                                                inst.art_bitmap = Some(bmp);
                                            }
                                        }
                                    }
                                }

                                // Left: Mathematically concentric circular album art (equal pad on top, bottom, AND left!)
                                let concentric_pad = 2.5_f32;
                                let art_s = (pill_h - concentric_pad * 2.0).max(14.0);
                                let art_l = pill_rect.left + concentric_pad;
                                let art_t = pill_rect.top + concentric_pad;
                                let art_r = D2D_RECT_F {
                                    left: art_l,
                                    top: art_t,
                                    right: art_l + art_s,
                                    bottom: art_t + art_s,
                                };
                                let art_ellipse = D2D1_ELLIPSE {
                                    point: D2D_POINT_2F {
                                        x: art_l + art_s * 0.5,
                                        y: art_t + art_s * 0.5,
                                    },
                                    radiusX: art_s * 0.5,
                                    radiusY: art_s * 0.5,
                                };
                                if let Some(bmp) = inst.art_bitmap.as_ref() {
                                    let bmp_sz = bmp.GetSize();
                                    let bprops = D2D1_BITMAP_BRUSH_PROPERTIES {
                                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                                        interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                    };
                                    if let Ok(bbrush) = rt.CreateBitmapBrush(bmp, Some(&bprops), None)
                                    {
                                        let sx = art_s / bmp_sz.width.max(1.0);
                                        let sy = art_s / bmp_sz.height.max(1.0);
                                        let mat = Matrix3x2 {
                                            M11: sx,
                                            M12: 0.0,
                                            M21: 0.0,
                                            M22: sy,
                                            M31: art_l,
                                            M32: art_t,
                                        };
                                        bbrush.SetTransform(&mat);
                                        rt.FillEllipse(&art_ellipse, &bbrush);
                                    } else {
                                        rt.DrawBitmap(
                                            bmp,
                                            Some(&art_r),
                                            1.0,
                                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                            None,
                                        );
                                    }
                                    if let Ok(bb) = rt.CreateSolidColorBrush(
                                        &to_d2d_color(inst.tokens.card_border),
                                        None,
                                    ) {
                                        rt.DrawEllipse(&art_ellipse, &bb, 0.75, None);
                                    }
                                } else {
                                    let badge_rr = D2D1_ROUNDED_RECT {
                                        rect: art_r,
                                        radiusX: art_s * 0.5,
                                        radiusY: art_s * 0.5,
                                    };
                                    if let Ok(bg) = rt.CreateSolidColorBrush(
                                        &to_d2d_color(inst.tokens.accent.with_alpha(
                                            if inst.now_playing.is_playing { 0.25 } else { 0.14 },
                                        )),
                                        None,
                                    ) {
                                        rt.FillRoundedRectangle(&badge_rr, &bg);
                                    }
                                    if let Some(icon_b) = if inst.now_playing.is_playing {
                                        accent.as_ref()
                                    } else {
                                        ts.as_ref()
                                    } {
                                        draw_fluent_glyph(rt, &icon_fmt, icon_b, '\u{E8D6}', art_r);
                                    }
                                }

                                // Middle: Track title · Artist (balanced spacing)
                                let text_l = art_r.right + 7.5;
                                let text_r = pill_rect.right - 22.0;
                                if let Some(pb) = tp.as_ref() {
                                    let u16s: Vec<u16> = full_label.encode_utf16().collect();
                                    rt.DrawText(
                                        &u16s,
                                        &left_fmt,
                                        &D2D_RECT_F {
                                            left: text_l,
                                            top: pill_rect.top,
                                            right: text_r,
                                            bottom: pill_rect.bottom,
                                        },
                                        pb,
                                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                        DWRITE_MEASURING_MODE_NATURAL,
                                    );
                                }

                                // Right: Animated 3-bar equalizer wave in album art's color
                                let eq_brush = if inst.now_playing.is_playing {
                                    media_accent_b.as_ref().or(accent.as_ref()).or(tp.as_ref())
                                } else {
                                    ts.as_ref()
                                };
                                if let Some(eb) = eq_brush {
                                    let heights = if inst.now_playing.is_playing {
                                        let p = inst.eq_phase;
                                        let b0 = 4.0 + 7.5 * (0.5 + 0.5 * p.sin());
                                        let b1 = 4.5 + 8.0 * (0.5 + 0.5 * (p * 1.35 + 1.4).sin());
                                        let b2 = 4.0 + 7.0 * (0.5 + 0.5 * (p * 0.9 + 2.8).sin());
                                        [b0, b1, b2]
                                    } else {
                                        [3.5_f32, 3.5, 3.5]
                                    };
                                    let eq_x0 = pill_rect.right - 17.5;
                                    for (bi, bh) in heights.iter().enumerate() {
                                        let bx = eq_x0 + (bi as f32) * 3.6;
                                        let by = cy - bh * 0.5;
                                        let bar_rr = D2D1_ROUNDED_RECT {
                                            rect: D2D_RECT_F {
                                                left: bx,
                                                top: by,
                                                right: bx + 2.0,
                                                bottom: by + bh,
                                            },
                                            radiusX: 1.0,
                                            radiusY: 1.0,
                                        };
                                        rt.FillRoundedRectangle(&bar_rr, eb);
                                    }
                                }

                                cursor_right = l - 6.0;
                            }
                        }
                    }
                }
            }

            // Live drop-slot indicator while dragging a Top Bar item
            if inst.drag_active {
                if let Some(ab) = accent.as_ref() {
                    let drop_x = inst.drag_cursor_x_dip.clamp(w * 0.5, w - 6.0);
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: drop_x - 1.5,
                            top: 5.0,
                            right: drop_x + 1.5,
                            bottom: h - 5.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&rr, ab);
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("TopBar D2D target lost; recreating immediately");
                    inst.target = None;
                    inst.brand_icon = None;
                    inst.art_bitmap = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

unsafe fn draw_pill(
    rt: &ID2D1HwndRenderTarget,
    left: f32,
    right: f32,
    bar_h: f32,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    border: Option<&windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush>,
) {
    let pill_h = (bar_h - 8.0).max(12.0);
    let r = (pill_h * 0.5).min(8.0);
    let rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left,
            top: 4.0,
            right,
            bottom: bar_h - 4.0,
        },
        radiusX: r,
        radiusY: r,
    };
    unsafe {
        rt.FillRoundedRectangle(&rr, brush);
        if let Some(bd) = border {
            rt.DrawRoundedRectangle(&rr, bd, 0.7, None);
        }
    }
}
