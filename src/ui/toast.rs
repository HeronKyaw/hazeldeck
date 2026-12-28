use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer,
    LoadCursorW, MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetTimer, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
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
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_WINDOW, apply_dwm_surface_style,
    paint_ambient_glow, paint_elevated_card, paint_glass_frame,
};

const TOAST_TICK_TIMER_ID: usize = 71;
const WM_MOUSELEAVE: u32 = 0x02A3;
const TOAST_W_DIP: f32 = 348.0;
const TOAST_CARD_H_DIP: f32 = 82.0;
const TOAST_GAP_DIP: f32 = 8.0;
const TOAST_MARGIN_DIP: i32 = 14;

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
}

struct ToastState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    app_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    body_fmt: IDWriteTextFormat,
    time_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    icon_cache: HashMap<String, IconData>,
    icon_bitmaps: HashMap<String, ID2D1Bitmap>,
    toasts: Vec<ActiveToast>,
    position: NotificationPosition,
    monitor: Option<MonitorInfo>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    visible: bool,
    hovered_card: Option<usize>,
    hovered_close: Option<usize>,
    mouse_inside: bool,
    tracking_mouse: bool,
    last_tick: Instant,
    enter_tween: Tween,
    anim_clock: AnimClock,
    target_left_px: i32,
    target_top_px: i32,
}

thread_local! {
    static TOAST_STATE: RefCell<Option<ToastState>> = const { RefCell::new(None) };
}

/// Native HazelDeck floating Fluent toast notification overlay with 3x3 screen positioning.
pub struct ToastSurface;

impl ToastSurface {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let app_fmt = d2d.create_text_format_weighted(11.5, true)?;
        let title_fmt = d2d.create_text_format_weighted(13.0, true)?;
        let body_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let time_fmt = d2d.create_text_format_weighted(10.5, false)?;
        let icon_fmt = d2d.create_icon_format(15.0)?;
        d2d.set_single_line_ellipsis(&app_fmt);
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&body_fmt);
        unsafe {
            let _ = app_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = app_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = body_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = body_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = time_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = time_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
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

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                w!("HazelDeck_Toast"),
                w!("HazelDeck Notification"),
                WS_POPUP,
                0,
                0,
                TOAST_W_DIP as i32,
                TOAST_CARD_H_DIP as i32,
                HWND::default(),
                None,
                hinstance,
                None,
            )?
        };

        let eff_backdrop = match state.config.general.backdrop {
            BackdropMode::Mica => BackdropMode::Acrylic,
            other => other,
        };
        apply_dwm_surface_style(hwnd, state.tokens.is_dark, eff_backdrop);

        set_suppress_windows_banners(
            state.config.notifications.banner_mode == NotificationBannerMode::Hazeldeck,
        );

        TOAST_STATE.with(|cell| {
            *cell.borrow_mut() = Some(ToastState {
                hwnd,
                d2d,
                bus,
                app_fmt,
                title_fmt,
                body_fmt,
                time_fmt,
                icon_fmt,
                target: None,
                icon_cache: HashMap::new(),
                icon_bitmaps: HashMap::new(),
                toasts: Vec::new(),
                position: state.config.notifications.position,
                monitor: None,
                dpi: 96,
                width_px: TOAST_W_DIP as u32,
                height_px: TOAST_CARD_H_DIP as u32,
                width_dip: TOAST_W_DIP,
                height_dip: TOAST_CARD_H_DIP,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                visible: false,
                hovered_card: None,
                hovered_close: None,
                mouse_inside: false,
                tracking_mouse: false,
                last_tick: Instant::now(),
                enter_tween: Tween::settled(1.0),
                anim_clock: AnimClock::new(),
                target_left_px: 0,
                target_top_px: 0,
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
        let max_vis = state.config.notifications.max_visible.clamp(1, 5);
        let topbar_h_dip = state.config.monitors.topbar_height_dip as i32;
        let dock_h_dip = state.config.monitors.dock_height_dip as i32;

        let show_info = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;

            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            st.position = pos;
            st.monitor = Some(mon.clone());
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
                },
            );
            st.toasts.truncate(max_vis);
            st.last_tick = Instant::now();

            let eff_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);

            let (left, top, w_px, h_px) =
                compute_toast_rect(st, &mon, topbar_h_dip, dock_h_dip);
            st.target_left_px = left;
            st.target_top_px = top;
            st.enter_tween.start(0.0, 1.0, 0.18);
            st.anim_clock.reset();
            let slide_y = match pos {
                NotificationPosition::BottomLeft
                | NotificationPosition::BottomCenter
                | NotificationPosition::BottomRight => dip_to_px(14, st.dpi),
                _ => -dip_to_px(14, st.dpi),
            };
            st.visible = true;
            Some((st.hwnd, left, top + slide_y, w_px, h_px))
        });

        if let Some((hwnd, left, top, w_px, h_px)) = show_info {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    left,
                    top,
                    w_px,
                    h_px,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = SetTimer(hwnd, TOAST_TICK_TIMER_ID, 16, None);
                let _ = InvalidateRect(hwnd, None, false);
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
        TOAST_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.tokens = state.tokens;
                st.backdrop = state.config.general.backdrop;
                st.position = state.config.notifications.position;
                if st.visible {
                    st.icon_cache = state.icons.snapshot_by_key();
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        });
    }

    pub fn hide() {
        let hwnd_opt = TOAST_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            st.toasts.clear();
            st.hovered_card = None;
            st.hovered_close = None;
            st.mouse_inside = false;
            if !st.visible {
                return None;
            }
            st.visible = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hwnd_opt {
            unsafe {
                let _ = KillTimer(hwnd, TOAST_TICK_TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }

    pub fn reset_gpu_target() {
        TOAST_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.target = None;
                st.icon_bitmaps.clear();
                if st.visible {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        });
    }
}

impl Drop for ToastSurface {
    fn drop(&mut self) {
        TOAST_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = KillTimer(st.hwnd, TOAST_TICK_TIMER_ID);
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn compute_toast_rect(
    st: &mut ToastState,
    mon: &MonitorInfo,
    topbar_h_dip: i32,
    dock_h_dip: i32,
) -> (i32, i32, i32, i32) {
    let count = st.toasts.len().max(1);
    let h_dip = (count as f32) * TOAST_CARD_H_DIP + ((count - 1) as f32) * TOAST_GAP_DIP;
    let w_px = dip_to_px(TOAST_W_DIP.ceil() as i32, mon.dpi).max(1);
    let h_px = dip_to_px(h_dip.ceil() as i32, mon.dpi).max(1);

    let size_changed =
        st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
    st.dpi = mon.dpi;
    st.width_px = w_px as u32;
    st.height_px = h_px as u32;
    st.width_dip = TOAST_W_DIP;
    st.height_dip = h_dip;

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

    let margin_x = dip_to_px(TOAST_MARGIN_DIP, mon.dpi);
    let top_inset = dip_to_px(topbar_h_dip + TOAST_MARGIN_DIP, mon.dpi);
    let bottom_inset = dip_to_px(dock_h_dip + 22, mon.dpi);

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

    let top = match st.position {
        NotificationPosition::TopLeft
        | NotificationPosition::TopCenter
        | NotificationPosition::TopRight => mon.bounds.top + top_inset,
        NotificationPosition::MiddleLeft
        | NotificationPosition::Center
        | NotificationPosition::MiddleRight => mon.bounds.top + (mon.bounds.height() - h_px) / 2,
        NotificationPosition::BottomLeft
        | NotificationPosition::BottomCenter
        | NotificationPosition::BottomRight => {
            (mon.bounds.bottom - bottom_inset - h_px).max(mon.bounds.top + top_inset)
        }
    };

    (left, top, w_px, h_px)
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
                    .map(|s| s.hovered_card.is_some())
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
                let enter_active = st.enter_tween.step(dt_s);
                let slide_pos = if enter_active || st.enter_tween.value() < 1.0 {
                    let t = st.enter_tween.value().clamp(0.0, 1.0);
                    let dir = match st.position {
                        NotificationPosition::BottomLeft
                        | NotificationPosition::BottomCenter
                        | NotificationPosition::BottomRight => 1.0_f32,
                        _ => -1.0_f32,
                    };
                    let offset = (dir * (1.0 - t) * dip_to_px(14, st.dpi) as f32).round() as i32;
                    Some((st.target_left_px, st.target_top_px + offset))
                } else {
                    None
                };

                if !st.mouse_inside {
                    for t in &mut st.toasts {
                        t.elapsed_ms = t.elapsed_ms.saturating_add(dt_ms);
                    }
                    let before = st.toasts.len();
                    st.toasts.retain(|t| t.elapsed_ms < t.timeout_ms);
                    if st.toasts.is_empty() {
                        st.visible = false;
                        return Some((true, None, None));
                    }
                    if st.toasts.len() != before {
                        if let Some(mon) = st.monitor.clone() {
                            let rect = compute_toast_rect(st, &mon, 32, 56);
                            st.target_left_px = rect.0;
                            st.target_top_px = rect.1;
                            return Some((false, Some(rect), None));
                        }
                    }
                }
                Some((false, None, slide_pos))
            });

            if let Some((should_hide, resize_rect, slide_pos)) = action {
                if should_hide {
                    unsafe {
                        let _ = KillTimer(hwnd, TOAST_TICK_TIMER_ID);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                } else {
                    if let Some((l, t, w, h)) = resize_rect {
                        unsafe {
                            let _ = SetWindowPos(
                                hwnd,
                                HWND_TOPMOST,
                                l,
                                t,
                                w,
                                h,
                                SWP_NOACTIVATE | SWP_SHOWWINDOW,
                            );
                        }
                    } else if let Some((lx, ty)) = slide_pos {
                        unsafe {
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
                    }
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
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
                let need_track = !st.tracking_mouse;
                st.tracking_mouse = true;
                st.mouse_inside = true;

                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                let (hc, hcl) = hit_test_toasts(st, x, y);
                let changed = hc != st.hovered_card || hcl != st.hovered_close;
                st.hovered_card = hc;
                st.hovered_close = hcl;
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
                st.tracking_mouse = false;
                st.mouse_inside = false;
                st.last_tick = Instant::now();
                let had = st.hovered_card.take().is_some() || st.hovered_close.take().is_some();
                had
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
            enum ClickRes {
                None,
                Hide(Option<(EventBus, UiAction)>),
                Resize((i32, i32, i32, i32), Option<(EventBus, UiAction)>),
            }

            let res = TOAST_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return ClickRes::None;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                let (hc, hcl) = hit_test_toasts(st, x, y);
                let idx = hcl.or(hc);
                let Some(i) = idx else {
                    return ClickRes::None;
                };
                if i >= st.toasts.len() {
                    return ClickRes::None;
                }
                let removed = st.toasts.remove(i);
                let action = if hcl.is_some() {
                    if removed.is_preview {
                        None
                    } else {
                        Some((st.bus.clone(), UiAction::DismissNotification(removed.item.id)))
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
                            launch_url: removed.item.launch_url,
                        },
                    ))
                };

                if st.toasts.is_empty() {
                    st.visible = false;
                    return ClickRes::Hide(action);
                }
                if let Some(mon) = st.monitor.clone() {
                    let rect = compute_toast_rect(st, &mon, 32, 56);
                    return ClickRes::Resize(rect, action);
                }
                ClickRes::None
            });

            match res {
                ClickRes::Hide(act) => {
                    unsafe {
                        let _ = KillTimer(hwnd, TOAST_TICK_TIMER_ID);
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    if let Some((bus, a)) = act {
                        bus.emit(ShellEvent::Ui(a));
                    }
                }
                ClickRes::Resize((l, t, w, h), act) => {
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            l,
                            t,
                            w,
                            h,
                            SWP_NOACTIVATE | SWP_SHOWWINDOW,
                        );
                        let _ = InvalidateRect(hwnd, None, false);
                    }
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
            paint_toasts(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn hit_test_toasts(st: &ToastState, x: f32, y: f32) -> (Option<usize>, Option<usize>) {
    for i in 0..st.toasts.len() {
        let top = (i as f32) * (TOAST_CARD_H_DIP + TOAST_GAP_DIP);
        let bot = top + TOAST_CARD_H_DIP;
        if x >= 0.0 && x <= st.width_dip && y >= top && y <= bot {
            let in_close = x >= st.width_dip - 28.0 && x <= st.width_dip - 6.0 && y >= top + 6.0 && y <= top + 26.0;
            return (Some(i), if in_close { Some(i) } else { None });
        }
    }
    (None, None)
}

fn paint_toasts(hwnd: HWND) {
    TOAST_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };
        if !st.visible || st.toasts.is_empty() {
            return;
        }
        if st.target.is_none() {
            match st
                .d2d
                .create_hwnd_target(hwnd, st.width_px, st.height_px, st.dpi)
            {
                Ok(rt) => st.target = Some(rt),
                Err(err) => {
                    warn!(error = %err, "failed to create Toast D2D render target");
                    return;
                }
            }
        }
        let Some(rt) = st.target.clone() else {
            return;
        };

        let eff_backdrop = match st.backdrop {
            BackdropMode::Mica => BackdropMode::Acrylic,
            other => other,
        };

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                st.tokens.backdrop_clear_color(eff_backdrop),
            )));
            paint_glass_frame(&rt, st.width_dip, st.height_dip, RADIUS_WINDOW, st.tokens);
            paint_ambient_glow(
                &rt,
                st.width_dip,
                st.height_dip,
                34.0,
                34.0,
                st.tokens.accent,
                0.20,
                st.tokens.is_dark,
            );

            let tp = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.text_primary), None)
                .ok();
            let ts = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.text_secondary), None)
                .ok();
            let accent = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.accent), None)
                .ok();
            let hover_b = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.card_bg_elevated), None)
                .ok();
            let border_b = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.card_border), None)
                .ok();
            let card_b = rt
                .CreateSolidColorBrush(&to_d2d_color(st.tokens.card_bg), None)
                .ok();
            let _ = card_b.as_ref();

            let count = st.toasts.len();
            let toasts_snapshot: Vec<ActiveToast> = st.toasts.clone();

            for (i, toast) in toasts_snapshot.iter().enumerate() {
                let top = (i as f32) * (TOAST_CARD_H_DIP + TOAST_GAP_DIP);
                let bot = top + TOAST_CARD_H_DIP;
                let w = st.width_dip;

                if count > 1 || st.hovered_card == Some(i) {
                    let fill = if st.hovered_card == Some(i) {
                        st.tokens.card_bg_elevated
                    } else {
                        st.tokens.card_bg
                    };
                    paint_elevated_card(
                        &rt,
                        D2D_RECT_F {
                            left: 2.0,
                            top: top + 2.0,
                            right: w - 2.0,
                            bottom: bot - 2.0,
                        },
                        RADIUS_CARD,
                        fill,
                        st.tokens.card_border,
                        st.tokens,
                    );
                }

                // Icon badge on left
                let icon_s = 36.0;
                let icon_l = 12.0;
                let icon_t = top + (TOAST_CARD_H_DIP - icon_s) * 0.5;
                let icon_r = D2D_RECT_F {
                    left: icon_l,
                    top: icon_t,
                    right: icon_l + icon_s,
                    bottom: icon_t + icon_s,
                };
                let matched_key = find_toast_icon_key(
                    &st.icon_cache,
                    &toast.item.app_name,
                    &toast.item.primary_id,
                );
                let mut drew_bmp = false;
                if let Some(key) = matched_key {
                    if let Some(bmp) = get_or_create_toast_bitmap(&rt, st, &key) {
                        rt.DrawBitmap(
                            &bmp,
                            Some(&icon_r),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                        drew_bmp = true;
                    }
                }
                if !drew_bmp {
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
                                a: if st.tokens.is_dark { 0.25 } else { 0.16 },
                            }),
                            None,
                        )
                        .ok();
                    let glyph_fg = rt.CreateSolidColorBrush(&to_d2d_color(tint), None).ok();
                    if let Some(bg) = badge_bg.as_ref() {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: icon_r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        rt.FillRoundedRectangle(&rr, bg);
                    }
                    if let Some(bd) = border_b.as_ref() {
                        let rr = D2D1_ROUNDED_RECT {
                            rect: icon_r,
                            radiusX: 8.0,
                            radiusY: 8.0,
                        };
                        rt.DrawRoundedRectangle(&rr, bd, 1.0, None);
                    }
                    if let Some(fg) = glyph_fg.as_ref().or(accent.as_ref()).or(tp.as_ref()) {
                        draw_fluent_glyph(&rt, &st.icon_fmt, fg, glyph, icon_r);
                    }
                }

                let text_l = icon_l + icon_s + 12.0;
                let card_hovered = st.hovered_card == Some(i);
                let time_right = if card_hovered { w - 30.0 } else { w - 14.0 };

                // Subtle secondary app name (clean macOS/Fluent hierarchy instead of neon accent)
                if let Some(sb) = ts.as_ref() {
                    let u16s: Vec<u16> = toast.item.app_name.encode_utf16().collect();
                    rt.DrawText(
                        &u16s,
                        &st.app_fmt,
                        &D2D_RECT_F {
                            left: text_l,
                            top: top + 10.0,
                            right: time_right - 48.0,
                            bottom: top + 24.0,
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
                            top: top + 10.0,
                            right: time_right,
                            bottom: top + 24.0,
                        },
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Dismiss X — only shown cleanly on hover (zero clutter at rest)
                if card_hovered {
                    let close_r = D2D_RECT_F {
                        left: w - 26.0,
                        top: top + 7.0,
                        right: w - 6.0,
                        bottom: top + 27.0,
                    };
                    if st.hovered_close == Some(i) {
                        if let Some(hb) = hover_b.as_ref() {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: close_r,
                                radiusX: 10.0,
                                radiusY: 10.0,
                            };
                            rt.FillRoundedRectangle(&rr, hb);
                        }
                    }
                    if let Some(cb) = if st.hovered_close == Some(i) {
                        tp.as_ref()
                    } else {
                        ts.as_ref()
                    } {
                        draw_fluent_glyph(&rt, &st.icon_fmt, cb, '\u{E711}', close_r);
                    }
                }

                // Bold crisp title
                let title_text = if toast.item.title.is_empty() {
                    toast.item.app_name.as_str()
                } else {
                    toast.item.title.as_str()
                };
                if let Some(pb) = tp.as_ref() {
                    let u16s: Vec<u16> = title_text.encode_utf16().collect();
                    rt.DrawText(
                        &u16s,
                        &st.title_fmt,
                        &D2D_RECT_F {
                            left: text_l,
                            top: top + 26.0,
                            right: w - 14.0,
                            bottom: top + 46.0,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Body preview
                if !toast.item.body.is_empty() {
                    if let Some(sb) = ts.as_ref() {
                        let u16s: Vec<u16> = toast.item.body.encode_utf16().collect();
                        rt.DrawText(
                            &u16s,
                            &st.body_fmt,
                            &D2D_RECT_F {
                                left: text_l,
                                top: top + 47.0,
                                right: w - 14.0,
                                bottom: bot - 10.0,
                            },
                            sb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }

                // Subtle 2px auto-dismiss progress hairline along bottom edge
                if toast.timeout_ms > 0 {
                    let remaining = (1.0
                        - (toast.elapsed_ms as f32 / toast.timeout_ms as f32))
                        .clamp(0.0, 1.0);
                    let bar_l = 14.0;
                    let bar_r = w - 14.0;
                    let fill_w = ((bar_r - bar_l) * remaining).max(0.0);
                    if fill_w > 1.0 {
                        let bar_col = st.tokens.accent.with_alpha(if card_hovered {
                            0.72
                        } else {
                            0.42
                        });
                        if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(bar_col), None) {
                            let prog_rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: bar_l,
                                    top: bot - 5.0,
                                    right: bar_l + fill_w,
                                    bottom: bot - 3.0,
                                },
                                radiusX: 1.0,
                                radiusY: 1.0,
                            };
                            rt.FillRoundedRectangle(&prog_rr, &pb);
                        }
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Toast D2D target lost; recreating");
                    st.target = None;
                    st.icon_bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

unsafe fn get_or_create_toast_bitmap(
    rt: &ID2D1HwndRenderTarget,
    st: &mut ToastState,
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

fn find_toast_icon_key(
    cache: &HashMap<String, IconData>,
    app_name: &str,
    primary_id: &str,
) -> Option<String> {
    let lower_app = app_name.to_ascii_lowercase();
    let lower_id = primary_id.to_ascii_lowercase();
    let compact_app = lower_app.replace([' ', '-', '_'], "");
    for key in cache.keys() {
        let stem = key.trim_end_matches(".exe").to_ascii_lowercase();
        let compact_stem = stem.replace([' ', '-', '_'], "");
        if (!compact_app.is_empty()
            && (compact_stem == compact_app
                || compact_app.contains(&compact_stem)
                || compact_stem.contains(&compact_app)))
            || (!stem.is_empty() && stem.len() >= 3 && lower_id.contains(&stem))
        {
            return Some(key.clone());
        }
    }
    None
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
    } else {
        ('\u{EA8F}', rgb(0.30, 0.62, 0.96))
    }
}
