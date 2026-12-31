use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1Bitmap,
    ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_WRAP, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer,
    LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, NotificationBannerMode, NotificationPosition};
use crate::ipc::{EventBus, IconData, NotificationItem, ShellEvent, UiAction};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::state::ShellState;

use super::anim::{AnimClock, Tween};
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::theme::{
    ColorRgba, FluentTokens, RADIUS_WINDOW, apply_dwm_surface_style, paint_ambient_glow,
    paint_glass_frame,
};

const MAX_TOAST_SLOTS: usize = 5;
const TOAST_TICK_TIMER_ID: usize = 71;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TOAST_W_DIP: f32 = 360.0;
const TOAST_MIN_H_DIP: f32 = 82.0;
const TOAST_MAX_EXPANDED_H_DIP: f32 = 360.0;
const TOAST_GAP_DIP: f32 = 10.0;
const TOAST_MARGIN_DIP: i32 = 14;
const ICON_SIZE_DIP: f32 = 36.0;
const ICON_LEFT_DIP: f32 = 14.0;
const ICON_TOP_DIP: f32 = 20.0;
const TEXT_LEFT_DIP: f32 = ICON_LEFT_DIP + ICON_SIZE_DIP + 12.0;
const TEXT_RIGHT_PAD_DIP: f32 = 14.0;
const MAX_COLLAPSED_TITLE_H_DIP: f32 = 36.0;
const MAX_COLLAPSED_BODY_H_DIP: f32 = 34.0;
const MAX_EXPANDED_TITLE_H_DIP: f32 = 120.0;
const EXPAND_BTN_H_DIP: f32 = 20.0;
const EXPAND_BTN_W_DIP: f32 = 86.0;

static SUPPRESS_WINDOWS_BANNERS: AtomicBool = AtomicBool::new(false);

pub fn set_suppress_windows_banners(suppress: bool) {
    SUPPRESS_WINDOWS_BANNERS.store(suppress, Ordering::Release);
}

pub fn should_suppress_windows_banners() -> bool {
    SUPPRESS_WINDOWS_BANNERS.load(Ordering::Acquire)
}

#[derive(Clone)]
struct ActiveToast {
    item: NotificationItem,
    is_preview: bool,
    elapsed_ms: u64,
    timeout_ms: u64,
    expanded: bool,
    scroll_y: f32,
}

#[derive(Clone, Copy)]
struct ToastMetrics {
    card_h: f32,
    title_top: f32,
    title_h: f32,
    body_top: f32,
    body_h: f32,
    full_body_h: f32,
    scroll_max: f32,
    is_truncated: bool,
    show_toggle: bool,
    toggle_rect: D2D_RECT_F,
    close_rect: D2D_RECT_F,
}

struct ToastSlot {
    hwnd: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    icon_bitmaps: HashMap<String, ID2D1Bitmap>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    visible: bool,
    mouse_inside: bool,
    tracking_mouse: bool,
    hovered_close: bool,
    hovered_expand: bool,
    target_left_px: i32,
    target_top_px: i32,
    enter_tween: Tween,
}

impl ToastSlot {
    fn new(hwnd: HWND) -> Self {
        Self {
            hwnd,
            target: None,
            icon_bitmaps: HashMap::new(),
            dpi: 96,
            width_px: TOAST_W_DIP as u32,
            height_px: TOAST_MIN_H_DIP as u32,
            width_dip: TOAST_W_DIP,
            height_dip: TOAST_MIN_H_DIP,
            visible: false,
            mouse_inside: false,
            tracking_mouse: false,
            hovered_close: false,
            hovered_expand: false,
            target_left_px: 0,
            target_top_px: 0,
            enter_tween: Tween::settled(1.0),
        }
    }
}

struct SlotWindowUpdate {
    hwnd: HWND,
    show: bool,
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

struct ToastState {
    slots: Vec<ToastSlot>,
    d2d: D2dContext,
    bus: EventBus,
    app_fmt: IDWriteTextFormat,
    title_wrap_fmt: IDWriteTextFormat,
    body_wrap_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    icon_sm_fmt: IDWriteTextFormat,
    icon_cache: HashMap<String, IconData>,
    toasts: Vec<ActiveToast>,
    position: NotificationPosition,
    monitor: Option<MonitorInfo>,
    topbar_h_dip: i32,
    dock_h_dip: i32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    timer_running: bool,
    last_tick: Instant,
    anim_clock: AnimClock,
}

impl ToastState {
    fn slot_index_for_hwnd(&self, hwnd: HWND) -> Option<usize> {
        self.slots.iter().position(|s| s.hwnd == hwnd)
    }

    fn any_mouse_inside(&self) -> bool {
        self.slots.iter().any(|s| s.visible && s.mouse_inside)
    }

    fn timer_hwnd(&self) -> Option<HWND> {
        self.slots.first().map(|s| s.hwnd)
    }
}

thread_local! {
    static TOAST_STATE: RefCell<Option<ToastState>> = const { RefCell::new(None) };
}

/// Native HazelDeck floating Fluent toast notification overlay with independent per-toast windows,
/// 3x3 screen positioning, multi-line wrapping, and expandable long messages.
pub struct ToastSurface;

impl ToastSurface {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let app_fmt = d2d.create_text_format_weighted(11.5, true)?;
        let title_wrap_fmt = d2d.create_text_format_weighted(13.0, true)?;
        let body_wrap_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let time_fmt = d2d.create_text_format_weighted(10.5, false)?;
        let btn_fmt = d2d.create_text_format_weighted(10.5, true)?;
        let icon_fmt = d2d.create_icon_format(15.0)?;
        let icon_sm_fmt = d2d.create_icon_format(10.5)?;

        d2d.set_single_line_ellipsis(&app_fmt);
        d2d.set_single_line_ellipsis(&btn_fmt);
        unsafe {
            let _ = app_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = app_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let _ = title_wrap_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = title_wrap_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_wrap_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);

            let _ = body_wrap_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            let _ = body_wrap_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = body_wrap_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);

            let _ = time_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = time_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);

            let _ = btn_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = btn_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(toast_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Toast"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let eff_backdrop = match state.config.general.backdrop {
            BackdropMode::Mica => BackdropMode::Acrylic,
            other => other,
        };

        let mut slots = Vec::with_capacity(MAX_TOAST_SLOTS);
        for _ in 0..MAX_TOAST_SLOTS {
            let hwnd = unsafe {
                CreateWindowExW(
                    WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                    w!("HazelDeck_Toast"),
                    w!("HazelDeck Notification"),
                    WS_POPUP,
                    0,
                    0,
                    TOAST_W_DIP as i32,
                    TOAST_MIN_H_DIP as i32,
                    HWND::default(),
                    None,
                    hinstance,
                    None,
                )?
            };
            apply_dwm_surface_style(hwnd, state.tokens.is_dark, eff_backdrop);
            slots.push(ToastSlot::new(hwnd));
        }

        set_suppress_windows_banners(
            state.config.notifications.banner_mode == NotificationBannerMode::Hazeldeck,
        );

        TOAST_STATE.with(|cell| {
            *cell.borrow_mut() = Some(ToastState {
                slots,
                d2d,
                bus,
                app_fmt,
                title_wrap_fmt,
                body_wrap_fmt,
                time_fmt,
                btn_fmt,
                icon_fmt,
                icon_sm_fmt,
                icon_cache: HashMap::new(),
                toasts: Vec::new(),
                position: state.config.notifications.position,
                monitor: None,
                topbar_h_dip: state.config.monitors.topbar_height_dip as i32,
                dock_h_dip: state.config.monitors.dock_height_dip as i32,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                timer_running: false,
                last_tick: Instant::now(),
                anim_clock: AnimClock::new(),
            });
        });

        Ok(Self)
    }

    pub fn push_notification(
        item: NotificationItem,
        is_preview: bool,
        position_override: Option<NotificationPosition>,
        state: &ShellState,
    ) {
        if !is_preview
            && (state.config.notifications.banner_mode != NotificationBannerMode::Hazeldeck
                || state.notifications.do_not_disturb)
        {
            return;
        }

        let Some(mon) = resolve_active_monitor(
            &state.monitors,
            state.config.monitors.active_overlay_target,
        )
        .cloned() else {
            return;
        };

        if !is_preview && state.is_monitor_fullscreen(&mon) {
            return;
        }

        let pos = position_override.unwrap_or(state.config.notifications.position);
        let timeout_ms = (state.config.notifications.timeout_ms as u64).clamp(1500, 30_000);
        let max_vis = state
            .config
            .notifications
            .max_visible
            .clamp(1, MAX_TOAST_SLOTS);
        let topbar_h_dip = state.config.monitors.topbar_height_dip as i32;
        let dock_h_dip = state.config.monitors.dock_height_dip as i32;

        let layout_plan = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;

            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            st.position = pos;
            st.monitor = Some(mon.clone());
            st.topbar_h_dip = topbar_h_dip;
            st.dock_h_dip = dock_h_dip;
            st.icon_cache = state.icons.snapshot_by_key();

            if is_preview {
                st.toasts.retain(|t| !t.is_preview);
            } else {
                st.toasts.retain(|t| t.item.id != item.id);
            }

            st.toasts.insert(
                0,
                ActiveToast {
                    item,
                    is_preview,
                    elapsed_ms: 0,
                    timeout_ms,
                    expanded: false,
                    scroll_y: 0.0,
                },
            );
            st.toasts.truncate(max_vis);
            st.last_tick = Instant::now();
            st.anim_clock.reset();

            let eff_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            for slot in &mut st.slots {
                apply_dwm_surface_style(slot.hwnd, st.tokens.is_dark, eff_backdrop);
            }
            if let Some(slot0) = st.slots.first_mut() {
                slot0.enter_tween.start(0.0, 1.0, 0.18);
            }

            let updates = layout_toast_slots(st, &mon);
            let timer_hwnd = st.timer_hwnd();
            let start_timer = !st.timer_running;
            st.timer_running = true;
            Some((updates, timer_hwnd, start_timer))
        });

        if let Some((updates, timer_hwnd, start_timer)) = layout_plan {
            apply_slot_updates(&updates);
            if start_timer {
                if let Some(th) = timer_hwnd {
                    unsafe {
                        let _ = SetTimer(th, TOAST_TICK_TIMER_ID, 16, None);
                    }
                }
            }
        }
    }

    pub fn sync_config(state: &ShellState) {
        let use_hazeldeck =
            state.config.notifications.banner_mode == NotificationBannerMode::Hazeldeck;
        set_suppress_windows_banners(use_hazeldeck);
        if !use_hazeldeck {
            Self::hide();
        }
        let visible_hwnds: Vec<HWND> = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return Vec::new();
            };
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            st.position = state.config.notifications.position;
            st.topbar_h_dip = state.config.monitors.topbar_height_dip as i32;
            st.dock_h_dip = state.config.monitors.dock_height_dip as i32;
            st.icon_cache = state.icons.snapshot_by_key();

            let eff_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            let mut hwnds = Vec::new();
            for slot in &mut st.slots {
                apply_dwm_surface_style(slot.hwnd, st.tokens.is_dark, eff_backdrop);
                if slot.visible {
                    hwnds.push(slot.hwnd);
                }
            }
            hwnds
        });
        for hwnd in visible_hwnds {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn hide() {
        let to_hide = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            st.toasts.clear();
            let timer_hwnd = if st.timer_running {
                st.timer_running = false;
                st.timer_hwnd()
            } else {
                None
            };
            let mut hwnds = Vec::new();
            for slot in &mut st.slots {
                slot.mouse_inside = false;
                slot.hovered_close = false;
                slot.hovered_expand = false;
                if slot.visible {
                    slot.visible = false;
                    hwnds.push(slot.hwnd);
                }
            }
            Some((timer_hwnd, hwnds))
        });
        if let Some((timer_hwnd, hwnds)) = to_hide {
            unsafe {
                if let Some(th) = timer_hwnd {
                    let _ = KillTimer(th, TOAST_TICK_TIMER_ID);
                }
                for hwnd in hwnds {
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            }
        }
    }

    pub fn reset_gpu_target() {
        let visible_hwnds: Vec<HWND> = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return Vec::new();
            };
            let mut hwnds = Vec::new();
            for slot in &mut st.slots {
                slot.target = None;
                slot.icon_bitmaps.clear();
                if slot.visible {
                    hwnds.push(slot.hwnd);
                }
            }
            hwnds
        });
        for hwnd in visible_hwnds {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }
}

impl Drop for ToastSurface {
    fn drop(&mut self) {
        TOAST_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    if let Some(th) = st.timer_hwnd() {
                        let _ = KillTimer(th, TOAST_TICK_TIMER_ID);
                    }
                    for slot in st.slots {
                        let _ = DestroyWindow(slot.hwnd);
                    }
                }
            }
        });
    }
}

fn measure_wrapped_height(
    d2d: &D2dContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_w: f32,
    max_h: f32,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let u16s: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        d2d.dwrite_factory
            .CreateTextLayout(&u16s, fmt, max_w.max(24.0), max_h.max(20.0))
            .ok()
            .and_then(|layout| {
                let mut m = DWRITE_TEXT_METRICS::default();
                layout.GetMetrics(&mut m).ok().map(|_| m.height)
            })
            .unwrap_or(18.0)
    }
}

fn measure_toast_metrics(st: &ToastState, toast: &ActiveToast, w: f32) -> ToastMetrics {
    let text_w = (w - TEXT_LEFT_DIP - TEXT_RIGHT_PAD_DIP).max(80.0);
    let title_text = if toast.item.title.is_empty() {
        toast.item.app_name.as_str()
    } else {
        toast.item.title.as_str()
    };

    let full_title_h =
        measure_wrapped_height(&st.d2d, &st.title_wrap_fmt, title_text, text_w, 400.0).max(18.0);
    let full_body_h = if toast.item.body.is_empty() {
        0.0
    } else {
        measure_wrapped_height(&st.d2d, &st.body_wrap_fmt, &toast.item.body, text_w, 2400.0)
            .max(16.0)
    };

    let is_truncated = full_title_h > MAX_COLLAPSED_TITLE_H_DIP + 1.0
        || full_body_h > MAX_COLLAPSED_BODY_H_DIP + 1.0;
    let show_toggle = is_truncated || toast.expanded;

    let title_top = 26.0;
    let title_h = if toast.expanded {
        full_title_h.min(MAX_EXPANDED_TITLE_H_DIP)
    } else {
        full_title_h.min(MAX_COLLAPSED_TITLE_H_DIP)
    };

    let body_top = title_top + title_h + 3.0;
    let toggle_block_h = if show_toggle { EXPAND_BTN_H_DIP + 4.0 } else { 0.0 };
    let bottom_pad = 12.0;

    let (body_h, scroll_max, card_h) = if toast.item.body.is_empty() {
        let raw_h = body_top + toggle_block_h + bottom_pad;
        (0.0, 0.0, raw_h.max(TOAST_MIN_H_DIP).min(TOAST_MAX_EXPANDED_H_DIP))
    } else if toast.expanded {
        let max_body_h = (TOAST_MAX_EXPANDED_H_DIP - body_top - toggle_block_h - bottom_pad)
            .max(40.0);
        let vis_body_h = full_body_h.min(max_body_h);
        let scroll_max = (full_body_h - vis_body_h).max(0.0);
        let raw_h = body_top + vis_body_h + toggle_block_h + bottom_pad;
        (
            vis_body_h,
            scroll_max,
            raw_h.max(TOAST_MIN_H_DIP).min(TOAST_MAX_EXPANDED_H_DIP),
        )
    } else {
        let vis_body_h = full_body_h.min(MAX_COLLAPSED_BODY_H_DIP);
        let raw_h = body_top + vis_body_h + toggle_block_h + bottom_pad;
        (vis_body_h, 0.0, raw_h.max(TOAST_MIN_H_DIP))
    };

    let toggle_top = if toast.item.body.is_empty() {
        body_top + 2.0
    } else {
        body_top + body_h + 4.0
    };
    let toggle_rect = D2D_RECT_F {
        left: TEXT_LEFT_DIP,
        top: toggle_top,
        right: TEXT_LEFT_DIP + EXPAND_BTN_W_DIP,
        bottom: toggle_top + EXPAND_BTN_H_DIP,
    };
    let close_rect = D2D_RECT_F {
        left: w - 28.0,
        top: 8.0,
        right: w - 8.0,
        bottom: 28.0,
    };

    ToastMetrics {
        card_h,
        title_top,
        title_h,
        body_top,
        body_h,
        full_body_h,
        scroll_max,
        is_truncated,
        show_toggle,
        toggle_rect,
        close_rect,
    }
}

fn slide_offset_px(pos: NotificationPosition, tween_val: f32, dpi: u32) -> i32 {
    let t = tween_val.clamp(0.0, 1.0);
    if t >= 0.999 {
        return 0;
    }
    let dir = match pos {
        NotificationPosition::BottomLeft
        | NotificationPosition::BottomCenter
        | NotificationPosition::BottomRight => 1.0_f32,
        _ => -1.0_f32,
    };
    (dir * (1.0 - t) * dip_to_px(14, dpi) as f32).round() as i32
}

fn layout_toast_slots(st: &mut ToastState, mon: &MonitorInfo) -> Vec<SlotWindowUpdate> {
    let count = st.toasts.len().min(st.slots.len());
    let w_px = dip_to_px(TOAST_W_DIP.ceil() as i32, mon.dpi).max(1);
    let gap_px = dip_to_px(TOAST_GAP_DIP.ceil() as i32, mon.dpi).max(1);

    let mut heights_dip = Vec::with_capacity(count);
    let mut heights_px = Vec::with_capacity(count);
    for i in 0..count {
        let m = measure_toast_metrics(st, &st.toasts[i], TOAST_W_DIP);
        st.toasts[i].scroll_y = st.toasts[i].scroll_y.clamp(0.0, m.scroll_max);
        heights_dip.push(m.card_h);
        heights_px.push(dip_to_px(m.card_h.ceil() as i32, mon.dpi).max(1));
    }

    let total_h_px: i32 = if count == 0 {
        0
    } else {
        heights_px.iter().sum::<i32>() + (count as i32 - 1) * gap_px
    };

    let margin_x = dip_to_px(TOAST_MARGIN_DIP, mon.dpi);
    let top_inset = dip_to_px(st.topbar_h_dip + TOAST_MARGIN_DIP, mon.dpi);
    let bottom_inset = dip_to_px(st.dock_h_dip + 22, mon.dpi);

    let left = match st.position {
        NotificationPosition::TopLeft
        | NotificationPosition::MiddleLeft
        | NotificationPosition::BottomLeft => mon.bounds.left + margin_x,
        NotificationPosition::TopCenter
        | NotificationPosition::Center
        | NotificationPosition::BottomCenter => mon.bounds.left + (mon.bounds.width() - w_px) / 2,
        NotificationPosition::TopRight
        | NotificationPosition::MiddleRight
        | NotificationPosition::BottomRight => mon.bounds.right - w_px - margin_x,
    };

    let stack_top = match st.position {
        NotificationPosition::TopLeft
        | NotificationPosition::TopCenter
        | NotificationPosition::TopRight => mon.bounds.top + top_inset,
        NotificationPosition::MiddleLeft
        | NotificationPosition::Center
        | NotificationPosition::MiddleRight => {
            mon.bounds.top + (mon.bounds.height() - total_h_px) / 2
        }
        NotificationPosition::BottomLeft
        | NotificationPosition::BottomCenter
        | NotificationPosition::BottomRight => {
            (mon.bounds.bottom - bottom_inset - total_h_px).max(mon.bounds.top + top_inset)
        }
    };

    let mut updates = Vec::with_capacity(st.slots.len());
    let mut cur_y = stack_top;

    for (i, slot) in st.slots.iter_mut().enumerate() {
        if i < count {
            let h_dip = heights_dip[i];
            let h_px = heights_px[i];
            let size_changed = slot.dpi != mon.dpi
                || slot.width_px != w_px as u32
                || slot.height_px != h_px as u32;
            slot.dpi = mon.dpi;
            slot.width_px = w_px as u32;
            slot.height_px = h_px as u32;
            slot.width_dip = TOAST_W_DIP;
            slot.height_dip = h_dip;
            slot.target_left_px = left;
            slot.target_top_px = cur_y;
            slot.visible = true;

            if size_changed {
                if let Some(rt) = slot.target.as_ref() {
                    unsafe {
                        rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: slot.width_px,
                            height: slot.height_px,
                        });
                    }
                }
            }

            let slide_y = slide_offset_px(st.position, slot.enter_tween.value(), mon.dpi);
            updates.push(SlotWindowUpdate {
                hwnd: slot.hwnd,
                show: true,
                left,
                top: cur_y + slide_y,
                width: w_px,
                height: h_px,
            });
            cur_y += h_px + gap_px;
        } else {
            let was_visible = slot.visible;
            slot.visible = false;
            slot.mouse_inside = false;
            slot.hovered_close = false;
            slot.hovered_expand = false;
            if was_visible {
                updates.push(SlotWindowUpdate {
                    hwnd: slot.hwnd,
                    show: false,
                    left: 0,
                    top: 0,
                    width: 0,
                    height: 0,
                });
            }
        }
    }

    updates
}

fn apply_slot_updates(updates: &[SlotWindowUpdate]) {
    for u in updates {
        unsafe {
            if u.show {
                let _ = SetWindowPos(
                    u.hwnd,
                    HWND_TOPMOST,
                    u.left,
                    u.top,
                    u.width,
                    u.height,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(u.hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(u.hwnd, None, false);
            } else {
                let _ = ShowWindow(u.hwnd, SW_HIDE);
            }
        }
    }
}

fn pt_in_rect(x: f32, y: f32, r: D2D_RECT_F) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

unsafe extern "system" fn toast_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETCURSOR => {
            let over = TOAST_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .and_then(|s| s.slot_index_for_hwnd(hwnd).map(|i| s.slots[i].visible))
                    .unwrap_or(false)
            });
            let cursor = unsafe {
                LoadCursorW(None, if over { IDC_HAND } else { IDC_ARROW }).unwrap_or_default()
            };
            unsafe {
                SetCursor(cursor);
            }
            LRESULT(1)
        }
        WM_TIMER if wparam.0 == TOAST_TICK_TIMER_ID => {
            enum TickAction {
                HideAll(Option<HWND>, Vec<HWND>),
                Relayout(Vec<SlotWindowUpdate>),
                UpdateSlidesAndPaint(Vec<(HWND, i32, i32)>, Vec<HWND>),
            }

            let action = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let now = Instant::now();
                let dt_ms = now
                    .saturating_duration_since(st.last_tick)
                    .min(Duration::from_millis(200))
                    .as_millis() as u64;
                st.last_tick = now;

                let dt_s = st.anim_clock.tick_dt();
                let mut slides = Vec::new();
                for slot in &mut st.slots {
                    if !slot.visible {
                        continue;
                    }
                    let active = slot.enter_tween.step(dt_s);
                    if active || slot.enter_tween.value() < 1.0 {
                        let off = slide_offset_px(st.position, slot.enter_tween.value(), slot.dpi);
                        slides.push((slot.hwnd, slot.target_left_px, slot.target_top_px + off));
                    }
                }

                let paused_by_hover = st.any_mouse_inside();
                if !paused_by_hover {
                    for t in &mut st.toasts {
                        if !t.expanded {
                            t.elapsed_ms = t.elapsed_ms.saturating_add(dt_ms);
                        }
                    }
                    let before = st.toasts.len();
                    st.toasts.retain(|t| t.expanded || t.elapsed_ms < t.timeout_ms);
                    if st.toasts.is_empty() {
                        let timer_hwnd = st.timer_hwnd();
                        st.timer_running = false;
                        let mut to_hide = Vec::new();
                        for slot in &mut st.slots {
                            slot.mouse_inside = false;
                            slot.hovered_close = false;
                            slot.hovered_expand = false;
                            if slot.visible {
                                slot.visible = false;
                                to_hide.push(slot.hwnd);
                            }
                        }
                        return Some(TickAction::HideAll(timer_hwnd, to_hide));
                    }
                    if st.toasts.len() != before {
                        if let Some(mon) = st.monitor.clone() {
                            let updates = layout_toast_slots(st, &mon);
                            return Some(TickAction::Relayout(updates));
                        }
                    }
                }

                let visible_hwnds: Vec<HWND> = st
                    .slots
                    .iter()
                    .filter(|s| s.visible)
                    .map(|s| s.hwnd)
                    .collect();
                Some(TickAction::UpdateSlidesAndPaint(slides, visible_hwnds))
            });

            if let Some(act) = action {
                match act {
                    TickAction::HideAll(timer_hwnd, hwnds) => unsafe {
                        if let Some(th) = timer_hwnd {
                            let _ = KillTimer(th, TOAST_TICK_TIMER_ID);
                        }
                        for h in hwnds {
                            let _ = ShowWindow(h, SW_HIDE);
                        }
                    },
                    TickAction::Relayout(updates) => {
                        apply_slot_updates(&updates);
                    }
                    TickAction::UpdateSlidesAndPaint(slides, hwnds) => unsafe {
                        for (h, lx, ty) in slides {
                            let _ = SetWindowPos(
                                h,
                                HWND::default(),
                                lx,
                                ty,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                        for h in hwnds {
                            let _ = InvalidateRect(h, None, false);
                        }
                    },
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let (need_track, repaint) = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return (false, false);
                };
                let Some(idx) = st.slot_index_for_hwnd(hwnd) else {
                    return (false, false);
                };
                if idx >= st.toasts.len() {
                    return (false, false);
                }

                let dpi = st.slots[idx].dpi.max(96);
                let w = st.slots[idx].width_dip;
                let metrics = measure_toast_metrics(st, &st.toasts[idx], w);

                let scale = 96.0 / (dpi as f32);
                let x = x_px * scale;
                let y = y_px * scale;

                let h_close = pt_in_rect(x, y, metrics.close_rect);
                let h_expand = metrics.show_toggle && pt_in_rect(x, y, metrics.toggle_rect);

                let slot = &mut st.slots[idx];
                let need_track = !slot.tracking_mouse;
                let was_inside = slot.mouse_inside;
                slot.tracking_mouse = true;
                slot.mouse_inside = true;
                let changed = !was_inside
                    || h_close != slot.hovered_close
                    || h_expand != slot.hovered_expand;
                slot.hovered_close = h_close;
                slot.hovered_expand = h_expand;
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
            let repaint = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                let Some(idx) = st.slot_index_for_hwnd(hwnd) else {
                    return false;
                };
                st.last_tick = Instant::now();
                let slot = &mut st.slots[idx];
                slot.tracking_mouse = false;
                let had = slot.mouse_inside || slot.hovered_close || slot.hovered_expand;
                slot.mouse_inside = false;
                slot.hovered_close = false;
                slot.hovered_expand = false;
                had
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let repaint = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                let Some(idx) = st.slot_index_for_hwnd(hwnd) else {
                    return false;
                };
                if idx >= st.toasts.len() || !st.toasts[idx].expanded {
                    return false;
                }
                let w = st.slots[idx].width_dip;
                let metrics = measure_toast_metrics(st, &st.toasts[idx], w);
                if metrics.scroll_max <= 0.5 {
                    return false;
                }
                let step = -(delta / 120.0) * 32.0;
                let prev = st.toasts[idx].scroll_y;
                st.toasts[idx].scroll_y = (prev + step).clamp(0.0, metrics.scroll_max);
                (st.toasts[idx].scroll_y - prev).abs() > 0.1
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            let updates = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let idx = st.slot_index_for_hwnd(hwnd)?;
                if idx >= st.toasts.len() {
                    return None;
                }
                let w = st.slots[idx].width_dip;
                let metrics = measure_toast_metrics(st, &st.toasts[idx], w);
                if !metrics.show_toggle {
                    return None;
                }
                st.toasts[idx].expanded = !st.toasts[idx].expanded;
                st.toasts[idx].scroll_y = 0.0;
                let mon = st.monitor.clone()?;
                Some(layout_toast_slots(st, &mon))
            });
            if let Some(u) = updates {
                apply_slot_updates(&u);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            enum ClickRes {
                None,
                Relayout(Vec<SlotWindowUpdate>, Option<(EventBus, UiAction)>),
                HideAll(Option<HWND>, Vec<HWND>, Option<(EventBus, UiAction)>),
            }

            let res = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return ClickRes::None;
                };
                let Some(idx) = st.slot_index_for_hwnd(hwnd) else {
                    return ClickRes::None;
                };
                if idx >= st.toasts.len() {
                    return ClickRes::None;
                }

                let dpi = st.slots[idx].dpi.max(96);
                let w = st.slots[idx].width_dip;
                let metrics = measure_toast_metrics(st, &st.toasts[idx], w);
                let scale = 96.0 / (dpi as f32);
                let x = x_px * scale;
                let y = y_px * scale;

                // Toggle expand/collapse without dismissing or activating
                if metrics.show_toggle && pt_in_rect(x, y, metrics.toggle_rect) {
                    st.toasts[idx].expanded = !st.toasts[idx].expanded;
                    st.toasts[idx].scroll_y = 0.0;
                    if let Some(mon) = st.monitor.clone() {
                        let updates = layout_toast_slots(st, &mon);
                        return ClickRes::Relayout(updates, None);
                    }
                    return ClickRes::None;
                }

                let in_close = pt_in_rect(x, y, metrics.close_rect);
                let removed = st.toasts.remove(idx);
                let action = if in_close {
                    if removed.is_preview {
                        None
                    } else {
                        Some((
                            st.bus.clone(),
                            UiAction::DismissNotification(removed.item.id),
                        ))
                    }
                } else if removed.is_preview {
                    None
                } else {
                    Some((
                        st.bus.clone(),
                        UiAction::ActivateNotification {
                            id: removed.item.id,
                            primary_id: removed.item.primary_id,
                            app_name: removed.item.app_name,
                            launch_args: removed.item.launch_args,
                            activation_type: removed.item.activation_type,
                        },
                    ))
                };

                if st.toasts.is_empty() {
                    let timer_hwnd = st.timer_hwnd();
                    st.timer_running = false;
                    let mut to_hide = Vec::new();
                    for slot in &mut st.slots {
                        slot.mouse_inside = false;
                        slot.hovered_close = false;
                        slot.hovered_expand = false;
                        if slot.visible {
                            slot.visible = false;
                            to_hide.push(slot.hwnd);
                        }
                    }
                    return ClickRes::HideAll(timer_hwnd, to_hide, action);
                }

                if let Some(mon) = st.monitor.clone() {
                    let updates = layout_toast_slots(st, &mon);
                    return ClickRes::Relayout(updates, action);
                }
                ClickRes::None
            });

            match res {
                ClickRes::HideAll(timer_hwnd, hwnds, act) => {
                    unsafe {
                        if let Some(th) = timer_hwnd {
                            let _ = KillTimer(th, TOAST_TICK_TIMER_ID);
                        }
                        for h in hwnds {
                            let _ = ShowWindow(h, SW_HIDE);
                        }
                    }
                    if let Some((bus, a)) = act {
                        bus.emit(ShellEvent::Ui(a));
                    }
                }
                ClickRes::Relayout(updates, act) => {
                    apply_slot_updates(&updates);
                    if let Some((bus, a)) = act {
                        bus.emit(ShellEvent::Ui(a));
                    }
                }
                ClickRes::None => {}
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_toast_slot(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn create_wrapped_layout(
    d2d: &D2dContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_w: f32,
    max_h: f32,
    with_ellipsis: bool,
) -> Option<IDWriteTextLayout> {
    let u16s: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let layout = d2d
            .dwrite_factory
            .CreateTextLayout(&u16s, fmt, max_w.max(24.0), max_h.max(16.0))
            .ok()?;
        if with_ellipsis {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = d2d.dwrite_factory.CreateEllipsisTrimmingSign(fmt) {
                let _ = layout.SetTrimming(&trimming, Some(&sign));
            } else {
                let _ = layout.SetTrimming(&trimming, None);
            }
        }
        Some(layout)
    }
}

fn paint_toast_slot(hwnd: HWND) {
    TOAST_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };
        let Some(idx) = st.slot_index_for_hwnd(hwnd) else {
            return;
        };
        if !st.slots[idx].visible || idx >= st.toasts.len() {
            return;
        }

        if st.slots[idx].target.is_none() {
            match st.d2d.create_hwnd_target(
                hwnd,
                st.slots[idx].width_px,
                st.slots[idx].height_px,
                st.slots[idx].dpi,
            ) {
                Ok(rt) => st.slots[idx].target = Some(rt),
                Err(err) => {
                    warn!(error = %err, "failed to create Toast D2D render target");
                    return;
                }
            }
        }
        let Some(rt) = st.slots[idx].target.clone() else {
            return;
        };

        let w = st.slots[idx].width_dip;
        let h = st.slots[idx].height_dip;
        let hovered = st.slots[idx].mouse_inside;
        let hovered_close = st.slots[idx].hovered_close;
        let hovered_expand = st.slots[idx].hovered_expand;
        let toast = st.toasts[idx].clone();
        let metrics = measure_toast_metrics(st, &toast, w);
        let tokens = st.tokens;
        let eff_backdrop = match st.backdrop {
            BackdropMode::Mica => BackdropMode::Acrylic,
            other => other,
        };

        let matched_key =
            find_toast_icon_key(&st.icon_cache, &toast.item.app_name, &toast.item.primary_id);
        let icon_bmp = matched_key.and_then(|key| unsafe {
            get_or_create_toast_bitmap(&rt, &st.icon_cache, &mut st.slots[idx].icon_bitmaps, &key)
        });

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(eff_backdrop),
            )));
            paint_glass_frame(&rt, w, h, RADIUS_WINDOW, tokens);
            paint_ambient_glow(
                &rt,
                w,
                h,
                34.0,
                34.0,
                tokens.accent,
                if hovered { 0.24 } else { 0.18 },
                tokens.is_dark,
            );

            // Subtle full-pill hover lift without any nested card container
            if hovered {
                let lift = if tokens.is_dark {
                    ColorRgba {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.045,
                    }
                } else {
                    ColorRgba {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.14,
                    }
                };
                if let Ok(lb) = rt.CreateSolidColorBrush(&to_d2d_color(lift), None) {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: w,
                            bottom: h,
                        },
                        &lb,
                    );
                }
            }

            let tp = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let ts = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                .ok();
            let body_b = rt
                .CreateSolidColorBrush(
                    &to_d2d_color(tokens.text_primary.with_alpha(if tokens.is_dark {
                        0.82
                    } else {
                        0.80
                    })),
                    None,
                )
                .ok();
            let accent = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent), None)
                .ok();
            let hover_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.card_bg_elevated), None)
                .ok();
            let border_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.card_border), None)
                .ok();

            // Icon badge on left (anchored near top so expanded messages stay visually balanced)
            let icon_t = if metrics.card_h <= TOAST_MIN_H_DIP + 4.0 {
                (h - ICON_SIZE_DIP) * 0.5
            } else {
                ICON_TOP_DIP
            };
            let icon_r = D2D_RECT_F {
                left: ICON_LEFT_DIP,
                top: icon_t,
                right: ICON_LEFT_DIP + ICON_SIZE_DIP,
                bottom: icon_t + ICON_SIZE_DIP,
            };
            if let Some(bmp) = icon_bmp.as_ref() {
                rt.DrawBitmap(
                    bmp,
                    Some(&icon_r),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            } else {
                let (glyph, tint) = toast_category_icon(
                    &toast.item.app_name,
                    &toast.item.title,
                    &toast.item.primary_id,
                );
                let badge_bg = rt
                    .CreateSolidColorBrush(
                        &to_d2d_color(ColorRgba {
                            r: tint.r,
                            g: tint.g,
                            b: tint.b,
                            a: if tokens.is_dark { 0.25 } else { 0.16 },
                        }),
                        None,
                    )
                    .ok();
                let glyph_fg = rt.CreateSolidColorBrush(&to_d2d_color(tint), None).ok();
                let rr = D2D1_ROUNDED_RECT {
                    rect: icon_r,
                    radiusX: 10.0,
                    radiusY: 10.0,
                };
                if let Some(bg) = badge_bg.as_ref() {
                    rt.FillRoundedRectangle(&rr, bg);
                }
                if let Some(bd) = border_b.as_ref() {
                    rt.DrawRoundedRectangle(&rr, bd, 1.0, None);
                }
                if let Some(fg) = glyph_fg.as_ref().or(accent.as_ref()).or(tp.as_ref()) {
                    draw_fluent_glyph(&rt, &st.icon_fmt, fg, glyph, icon_r);
                }
            }

            let time_right = if hovered || toast.expanded {
                w - 32.0
            } else {
                w - TEXT_RIGHT_PAD_DIP
            };

            // App name
            if let Some(sb) = ts.as_ref() {
                let u16s: Vec<u16> = toast.item.app_name.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    &st.app_fmt,
                    &D2D_RECT_F {
                        left: TEXT_LEFT_DIP,
                        top: 10.0,
                        right: (time_right - 48.0).max(TEXT_LEFT_DIP + 40.0),
                        bottom: 24.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Relative time
            if let Some(sb) = ts.as_ref() {
                let lbl = if toast.is_preview {
                    "preview"
                } else if toast.item.time_label.is_empty() {
                    "now"
                } else {
                    toast.item.time_label.as_str()
                };
                let u16s: Vec<u16> = lbl.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    &st.time_fmt,
                    &D2D_RECT_F {
                        left: time_right - 52.0,
                        top: 10.0,
                        right: time_right,
                        bottom: 24.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Dismiss X — visible on hover or while expanded
            if hovered || toast.expanded {
                if hovered_close {
                    if let Some(hb) = hover_b.as_ref() {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: metrics.close_rect,
                            radiusX: 10.0,
                            radiusY: 10.0,
                        };
                        rt.FillRoundedRectangle(&rr, hb);
                    }
                }
                if let Some(cb) = if hovered_close {
                    tp.as_ref()
                } else {
                    ts.as_ref()
                } {
                    draw_fluent_glyph(&rt, &st.icon_sm_fmt, cb, '\u{E711}', metrics.close_rect);
                }
            }

            let text_w = (w - TEXT_LEFT_DIP - TEXT_RIGHT_PAD_DIP).max(80.0);

            // Wrapped title
            let title_text = if toast.item.title.is_empty() {
                toast.item.app_name.as_str()
            } else {
                toast.item.title.as_str()
            };
            if let Some(pb) = tp.as_ref() {
                let clip_title = !toast.expanded && metrics.is_truncated;
                if let Some(layout) = create_wrapped_layout(
                    &st.d2d,
                    &st.title_wrap_fmt,
                    title_text,
                    text_w,
                    metrics.title_h,
                    clip_title,
                ) {
                    let clip_r = D2D_RECT_F {
                        left: TEXT_LEFT_DIP,
                        top: metrics.title_top,
                        right: w - TEXT_RIGHT_PAD_DIP,
                        bottom: metrics.title_top + metrics.title_h + 2.0,
                    };
                    rt.PushAxisAlignedClip(&clip_r, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    rt.DrawTextLayout(
                        D2D_POINT_2F {
                            x: TEXT_LEFT_DIP,
                            y: metrics.title_top,
                        },
                        &layout,
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                    rt.PopAxisAlignedClip();
                }
            }

            // Wrapped body (with ellipsis when collapsed, or full scrollable text when expanded)
            if !toast.item.body.is_empty() && metrics.body_h > 0.0 {
                if let Some(bb) = body_b.as_ref().or(ts.as_ref()) {
                    let body_clip = D2D_RECT_F {
                        left: TEXT_LEFT_DIP,
                        top: metrics.body_top,
                        right: if metrics.scroll_max > 0.5 {
                            w - TEXT_RIGHT_PAD_DIP - 8.0
                        } else {
                            w - TEXT_RIGHT_PAD_DIP
                        },
                        bottom: metrics.body_top + metrics.body_h + 2.0,
                    };
                    let layout_w = (body_clip.right - body_clip.left).max(60.0);
                    let layout_h = if toast.expanded {
                        metrics.full_body_h.max(metrics.body_h) + 8.0
                    } else {
                        metrics.body_h
                    };
                    let use_ellipsis = !toast.expanded && metrics.is_truncated;
                    if let Some(layout) = create_wrapped_layout(
                        &st.d2d,
                        &st.body_wrap_fmt,
                        &toast.item.body,
                        layout_w,
                        layout_h,
                        use_ellipsis,
                    ) {
                        rt.PushAxisAlignedClip(&body_clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                        rt.DrawTextLayout(
                            D2D_POINT_2F {
                                x: TEXT_LEFT_DIP,
                                y: metrics.body_top - if toast.expanded { toast.scroll_y } else { 0.0 },
                            },
                            &layout,
                            bb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        );
                        rt.PopAxisAlignedClip();
                    }

                    // Subtle scrollbar when expanded message exceeds max toast height
                    if toast.expanded && metrics.scroll_max > 0.5 {
                        let track_top = metrics.body_top + 2.0;
                        let track_h = (metrics.body_h - 4.0).max(20.0);
                        let thumb_h =
                            (track_h * (metrics.body_h / metrics.full_body_h.max(1.0))).max(18.0);
                        let frac = (toast.scroll_y / metrics.scroll_max).clamp(0.0, 1.0);
                        let thumb_top = track_top + frac * (track_h - thumb_h);
                        if let Some(sb) = ts.as_ref() {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: w - 12.0,
                                    top: thumb_top,
                                    right: w - 9.0,
                                    bottom: thumb_top + thumb_h,
                                },
                                radiusX: 1.5,
                                radiusY: 1.5,
                            };
                            rt.FillRoundedRectangle(&rr, sb);
                        }
                    }
                }
            }

            // "Show more" / "Show less" pill button when message is long
            if metrics.show_toggle {
                let tr = metrics.toggle_rect;
                let pill_bg = if hovered_expand {
                    tokens.accent.with_alpha(if tokens.is_dark { 0.24 } else { 0.16 })
                } else if tokens.is_dark {
                    ColorRgba {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 0.08,
                    }
                } else {
                    ColorRgba {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.06,
                    }
                };
                if let Ok(bg) = rt.CreateSolidColorBrush(&to_d2d_color(pill_bg), None) {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: tr,
                        radiusX: 10.0,
                        radiusY: 10.0,
                    };
                    rt.FillRoundedRectangle(&rr, &bg);
                }
                let fg = if hovered_expand {
                    accent.as_ref().or(tp.as_ref())
                } else {
                    accent.as_ref().or(ts.as_ref())
                };
                if let Some(fg_b) = fg {
                    let label = if toast.expanded { "Show less" } else { "Show more" };
                    let u16s: Vec<u16> = label.encode_utf16().collect();
                    rt.DrawText(
                        &u16s,
                        &st.btn_fmt,
                        &D2D_RECT_F {
                            left: tr.left + 8.0,
                            top: tr.top,
                            right: tr.right - 18.0,
                            bottom: tr.bottom,
                        },
                        fg_b,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let chevron = if toast.expanded { '\u{E70E}' } else { '\u{E70D}' };
                    draw_fluent_glyph(
                        &rt,
                        &st.icon_sm_fmt,
                        fg_b,
                        chevron,
                        D2D_RECT_F {
                            left: tr.right - 20.0,
                            top: tr.top,
                            right: tr.right - 4.0,
                            bottom: tr.bottom,
                        },
                    );
                }
            }

            // Subtle 2px auto-dismiss progress hairline along bottom edge (paused while expanded)
            if toast.timeout_ms > 0 {
                let remaining = (1.0 - (toast.elapsed_ms as f32 / toast.timeout_ms as f32))
                    .clamp(0.0, 1.0);
                let bar_l = 16.0;
                let bar_r = w - 16.0;
                let fill_w = ((bar_r - bar_l) * remaining).max(0.0);
                if fill_w > 1.0 {
                    let bar_col = tokens.accent.with_alpha(if hovered || toast.expanded {
                        0.72
                    } else {
                        0.42
                    });
                    if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(bar_col), None) {
                        let prog_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bar_l,
                                top: h - 5.0,
                                right: bar_l + fill_w,
                                bottom: h - 3.0,
                            },
                            radiusX: 1.0,
                            radiusY: 1.0,
                        };
                        rt.FillRoundedRectangle(&prog_rr, &pb);
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Toast D2D target lost; recreating");
                    st.slots[idx].target = None;
                    st.slots[idx].icon_bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

unsafe fn get_or_create_toast_bitmap(
    rt: &ID2D1HwndRenderTarget,
    icon_cache: &HashMap<String, IconData>,
    bitmaps: &mut HashMap<String, ID2D1Bitmap>,
    app_key: &str,
) -> Option<ID2D1Bitmap> {
    if let Some(existing) = bitmaps.get(app_key) {
        return Some(existing.clone());
    }
    let data = icon_cache.get(app_key)?;
    if data.width == 0
        || data.height == 0
        || data.bgra.len() < (data.width * data.height * 4) as usize
    {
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
    bitmaps.insert(app_key.to_string(), bmp.clone());
    Some(bmp)
}

fn find_toast_icon_key(
    cache: &HashMap<String, IconData>,
    app_name: &str,
    primary_id: &str,
) -> Option<String> {
    super::flyouts::find_notification_icon_key(cache, app_name, primary_id)
}

fn toast_category_icon(app_name: &str, title: &str, primary_id: &str) -> (char, ColorRgba) {
    let hay = format!(
        "{} {} {}",
        app_name.to_ascii_lowercase(),
        title.to_ascii_lowercase(),
        primary_id.to_ascii_lowercase()
    );
    let rgb = |r: f32, g: f32, b: f32| ColorRgba { r, g, b, a: 1.0 };
    if hay.contains("mail") || hay.contains("outlook") || hay.contains("gmail") {
        ('\u{E715}', rgb(0.24, 0.56, 0.96))
    } else if hay.contains("discord")
        || hay.contains("slack")
        || hay.contains("teams")
        || hay.contains("telegram")
        || hay.contains("whatsapp")
        || hay.contains("chat")
    {
        ('\u{E8BD}', rgb(0.45, 0.42, 0.96))
    } else if hay.contains("calendar") || hay.contains("reminder") {
        ('\u{E787}', rgb(0.95, 0.48, 0.25))
    } else if hay.contains("security") || hay.contains("defender") {
        ('\u{EA18}', rgb(0.20, 0.78, 0.48))
    } else if hay.contains("chrome") || hay.contains("edge") || hay.contains("firefox") {
        ('\u{E774}', rgb(0.20, 0.68, 0.92))
    } else if hay.contains("spotify") || hay.contains("music") {
        ('\u{E8D6}', rgb(0.18, 0.80, 0.44))
    } else if hay.contains("settings") || hay.contains("update") {
        ('\u{E713}', rgb(0.58, 0.62, 0.70))
    } else if hay.contains("phone") {
        ('\u{E8EA}', rgb(0.28, 0.66, 0.96))
    } else {
        ('\u{EA8F}', rgb(0.30, 0.62, 0.96))
    }
}
