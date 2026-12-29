mod model;
mod paint;
mod tab_appearance;
mod tab_calendar;
mod tab_daily_log;
mod tab_dock;
mod tab_general;
mod tab_notifications;
mod tab_overlays_search;
mod tab_taskbar;
mod tab_topbar;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Once;

use crossbeam_channel::bounded;
use tracing::{info, warn};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;
use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap, ID2D1HwndRenderTarget};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, ReleaseCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK,
    VK_CONTROL, VK_DELETE, VK_ESCAPE, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowRect, HICON, HTBOTTOM, HTBOTTOMLEFT,
    HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT, ICON_BIG,
    ICON_SMALL, IDC_ARROW, IDC_HAND, IDC_IBEAM, IMAGE_ICON, KillTimer, LR_DEFAULTSIZE, LR_SHARED,
    LoadCursorW, LoadImageW, MINMAXINFO, RegisterClassW, SW_SHOW, SWP_NOACTIVATE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SendMessageW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_CLOSE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCHITTEST, WM_NCLBUTTONDOWN, WM_NCPAINT, WM_PAINT,
    WM_SETCURSOR, WM_SETICON, WM_SIZE, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSW, WS_EX_APPWINDOW,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
};
use windows::core::{PCWSTR, w};

use crate::config::{BackdropMode, Config, NotificationPosition};
use crate::ipc::{EventBus, ShellEvent, UiAction, WindowEvent};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::resolve_active_monitor;
use crate::platform::win_events::launch_path;
use crate::state::ShellState;

use super::anim::{AnimClock, Spring};
use super::d2d::D2dContext;
use super::theme::{FluentTokens, apply_dwm_surface_style};

use model::{
    ActionKind, SettingControl, SettingsTab, find_row_by_key, reset_tab_defaults, sidebar_tab_top,
};
use paint::paint_settings;
use tab_calendar::{
    CAL_PRESET_COLORS, CalFormField, CalTestState, CalendarFormState, CalendarProvider,
    delete_prev_word, infer_calendar_provider, read_clipboard_text, submit_calendar_form,
    write_clipboard_text,
};

const SETTINGS_W_DIP: i32 = 820;
const SETTINGS_H_DIP: i32 = 620;
const SETTINGS_MIN_W_DIP: i32 = 680;
const SETTINGS_MIN_H_DIP: i32 = 520;
const RESIZE_BORDER_DIP: i32 = 7;
const SIDEBAR_W_DIP: f32 = 216.0;
const HEADER_H_DIP: f32 = 68.0;
const FOOTER_H_DIP: f32 = 46.0;
const CONTENT_PAD_X: f32 = 24.0;
const SETTINGS_ANIM_TIMER_ID: usize = 81;
const WM_MOUSELEAVE: u32 = 0x02A3;

static REGISTER_CLASS_ONCE: Once = Once::new();

#[derive(Debug, Clone)]
struct OpenDropdown {
    key: &'static str,
    anchor: (f32, f32, f32, f32),
    options: &'static [&'static str],
    selected_idx: usize,
    anim: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HitAction {
    Close,
    FocusSearch,
    ClearSearch,
    ResetActiveTab,
    Tab(SettingsTab),
    Toggle(&'static str),
    Segment(&'static str, usize),
    DropdownTrigger(&'static str),
    DropdownOption(&'static str, usize),
    StepperDec(&'static str),
    StepperInc(&'static str),
    HotkeyRecord(&'static str),
    HotkeyClear(&'static str),
    ActionBtn(ActionKind),
    SetNotifPosition(NotificationPosition),
    CalStartAdd(CalendarProvider),
    CalStartEdit(usize),
    CalFocusField(CalFormField),
    CalSelectColor(usize),
    CalPasteUrl,
    CalTestUrl,
    CalSubmitAdd,
    CalCancelAdd,
    CalRefreshMinus,
    CalRefreshPlus,
    CalSyncNow,
    CalToggleFeed(usize),
    CalCycleFeedColor(usize),
    CalRemoveFeed(usize),
    OpenToml,
}

#[derive(Debug, Clone)]
struct HitRegion {
    rect: (f32, f32, f32, f32),
    action: HitAction,
}

struct SettingsState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    config_path: PathBuf,
    brand_fmt: IDWriteTextFormat,
    heading_fmt: IDWriteTextFormat,
    section_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    nav_fmt: IDWriteTextFormat,
    label_fmt: IDWriteTextFormat,
    value_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    icon_sm_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    brand_icon: Option<ID2D1Bitmap>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    config: Config,
    active_tab: SettingsTab,
    search_query: String,
    search_focused: bool,
    scroll_y: f32,
    scroll_target_y: f32,
    content_height: f32,
    cal: CalendarFormState,
    status_note: Option<String>,
    hit_regions: Vec<HitRegion>,
    dropdown_hits: Vec<HitRegion>,
    hovered_action: Option<HitAction>,
    tracking_mouse: bool,
    anim_clock: AnimClock,
    timer_running: bool,
    switch_anim: HashMap<&'static str, f32>,
    sidebar_pill_y: Spring,
    open_dropdown: Option<OpenDropdown>,
    recording_hotkey: Option<&'static str>,
    save_flash_secs: f32,
}

thread_local! {
    static SETTINGS_STATE: RefCell<Option<SettingsState>> = const { RefCell::new(None) };
}

/// Strictly lazy-allocated Settings window: zero HWND / D2D / heap state when closed.
pub struct SettingsWindow;

impl SettingsWindow {
    pub fn is_open() -> bool {
        SETTINGS_STATE.with(|cell| cell.borrow().is_some())
    }

    pub fn open(d2d: D2dContext, bus: EventBus, state: &ShellState, config_path: PathBuf) {
        Self::open_with_tab(d2d, bus, state, config_path, SettingsTab::General);
    }

    pub fn open_calendar(d2d: D2dContext, bus: EventBus, state: &ShellState, config_path: PathBuf) {
        Self::open_with_tab(d2d, bus, state, config_path, SettingsTab::Calendar);
    }

    pub fn open_daily_log(d2d: D2dContext, bus: EventBus, state: &ShellState, config_path: PathBuf) {
        Self::open_with_tab(d2d, bus, state, config_path, SettingsTab::DailyLog);
    }

    fn open_with_tab(
        d2d: D2dContext,
        bus: EventBus,
        state: &ShellState,
        config_path: PathBuf,
        initial_tab: SettingsTab,
    ) {
        let existing_hwnd: Option<HWND> = SETTINGS_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            st.active_tab = initial_tab;
            st.search_query.clear();
            st.search_focused = false;
            st.sidebar_pill_y.set_target(sidebar_tab_top(initial_tab));
            st.scroll_y = 0.0;
            st.scroll_target_y = 0.0;
            st.open_dropdown = None;
            st.status_note = None;
            ensure_anim_timer(st);
            Some(st.hwnd)
        });
        if let Some(hwnd) = existing_hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            return;
        }

        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        let Ok(brand_fmt) = d2d.create_text_format_weighted(14.5, true) else {
            return;
        };
        let Ok(heading_fmt) = d2d.create_text_format_weighted(20.0, true) else {
            return;
        };
        let Ok(section_fmt) = d2d.create_text_format_weighted(10.0, true) else {
            return;
        };
        let Ok(sub_fmt) = d2d.create_text_format_weighted(11.5, false) else {
            return;
        };
        let Ok(nav_fmt) = d2d.create_text_format_weighted(12.2, true) else {
            return;
        };
        let Ok(label_fmt) = d2d.create_text_format_weighted(13.0, true) else {
            return;
        };
        let Ok(value_fmt) = d2d.create_text_format_weighted(12.0, true) else {
            return;
        };
        let Ok(badge_fmt) = d2d.create_text_format_weighted(10.5, true) else {
            return;
        };
        let Ok(icon_fmt) = d2d.create_icon_format(13.5) else {
            return;
        };
        let Ok(icon_sm_fmt) = d2d.create_icon_format(12.0) else {
            return;
        };
        d2d.set_single_line_ellipsis(&label_fmt);
        d2d.set_single_line_ellipsis(&value_fmt);
        d2d.set_single_line_ellipsis(&sub_fmt);
        d2d.set_single_line_ellipsis(&section_fmt);

        unsafe {
            let _ = brand_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = brand_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = heading_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = heading_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = section_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = section_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = nav_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = nav_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = value_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = value_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };

        REGISTER_CLASS_ONCE.call_once(|| {
            let hicon = unsafe {
                LoadImageW(
                    hinstance,
                    PCWSTR(1 as *const u16),
                    IMAGE_ICON,
                    0,
                    0,
                    LR_DEFAULTSIZE | LR_SHARED,
                )
                .map(|h| HICON(h.0))
                .unwrap_or_default()
            };
            let wc = WNDCLASSW {
                lpfnWndProc: Some(settings_wndproc),
                hInstance: hinstance.into(),
                hIcon: hicon,
                hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
                lpszClassName: w!("HazelDeck_Settings"),
                ..Default::default()
            };
            unsafe {
                RegisterClassW(&wc);
            }
        });

        let w_px = dip_to_px(SETTINGS_W_DIP, mon.dpi).max(1);
        let h_px = dip_to_px(SETTINGS_H_DIP, mon.dpi).max(1);
        let left = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
        let top = mon.work_area.top + (mon.work_area.height() - h_px) / 2;

        let hwnd = match unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                w!("HazelDeck_Settings"),
                w!("HazelDeck Settings"),
                WS_POPUP | WS_THICKFRAME | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_SYSMENU,
                left,
                top,
                w_px,
                h_px,
                HWND::default(),
                None,
                hinstance,
                None,
            )
        } {
            Ok(h) => h,
            Err(err) => {
                warn!(error = %err, "failed to create lazy Settings HWND");
                return;
            }
        };

        unsafe {
            if let Ok(big) = LoadImageW(
                hinstance,
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                48,
                48,
                LR_SHARED,
            ) {
                SendMessageW(hwnd, WM_SETICON, WPARAM(ICON_BIG as usize), LPARAM(big.0 as isize));
            }
            if let Ok(small) = LoadImageW(
                hinstance,
                PCWSTR(1 as *const u16),
                IMAGE_ICON,
                16,
                16,
                LR_SHARED,
            ) {
                SendMessageW(
                    hwnd,
                    WM_SETICON,
                    WPARAM(ICON_SMALL as usize),
                    LPARAM(small.0 as isize),
                );
            }
        }

        let eff_backdrop = effective_popup_backdrop(state.config.general.backdrop);
        apply_dwm_surface_style(hwnd, state.tokens.is_dark, eff_backdrop);

        let init_pill_y = sidebar_tab_top(initial_tab);
        let bus_notify = bus.clone();

        SETTINGS_STATE.with(|cell| {
            *cell.borrow_mut() = Some(SettingsState {
                hwnd,
                d2d,
                bus,
                config_path,
                brand_fmt,
                heading_fmt,
                section_fmt,
                sub_fmt,
                nav_fmt,
                label_fmt,
                value_fmt,
                badge_fmt,
                icon_fmt,
                icon_sm_fmt,
                target: None,
                brand_icon: None,
                dpi: mon.dpi,
                width_px: w_px as u32,
                height_px: h_px as u32,
                width_dip: SETTINGS_W_DIP as f32,
                height_dip: SETTINGS_H_DIP as f32,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                config: state.config.clone(),
                active_tab: initial_tab,
                search_query: String::new(),
                search_focused: false,
                scroll_y: 0.0,
                scroll_target_y: 0.0,
                content_height: 0.0,
                cal: CalendarFormState::default(),
                status_note: None,
                hit_regions: Vec::new(),
                dropdown_hits: Vec::new(),
                hovered_action: None,
                tracking_mouse: false,
                anim_clock: AnimClock::new(),
                timer_running: false,
                switch_anim: HashMap::new(),
                sidebar_pill_y: Spring::snappy(init_pill_y),
                open_dropdown: None,
                recording_hotkey: None,
                save_flash_secs: 0.0,
            });
        });

        unsafe {
            let _ = SetWindowPos(hwnd, HWND::default(), left, top, w_px, h_px, SWP_SHOWWINDOW);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = SetFocus(hwnd);
            let _ = InvalidateRect(hwnd, None, false);
        }
        bus_notify.emit(ShellEvent::Window(WindowEvent::CreatedOrShown {
            hwnd: hwnd.0 as isize,
        }));
        bus_notify.emit(ShellEvent::Window(WindowEvent::Focused {
            hwnd: hwnd.0 as isize,
        }));
        info!("opened lazy Settings UI");
    }

    pub fn sync_state(state: &ShellState) {
        let repaint: Option<HWND> = SETTINGS_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let prev_dark = st.tokens.is_dark;
            let prev_backdrop = st.backdrop;
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            st.config = state.config.clone();
            if prev_dark != st.tokens.is_dark || prev_backdrop != st.backdrop {
                let eff_backdrop = effective_popup_backdrop(st.backdrop);
                apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);
            }
            Some(st.hwnd)
        });
        if let Some(hwnd) = repaint {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn reset_gpu_target() {
        SETTINGS_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.target = None;
                st.brand_icon = None;
                unsafe {
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
            }
        });
    }

    pub fn close() {
        let hwnd_opt = SETTINGS_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.hwnd));
        if let Some(hwnd) = hwnd_opt {
            unsafe {
                let _ = KillTimer(hwnd, SETTINGS_ANIM_TIMER_ID);
                let _ = DestroyWindow(hwnd);
            }
        }
        SETTINGS_STATE.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
    }
}

#[inline]
fn effective_popup_backdrop(b: BackdropMode) -> BackdropMode {
    match b {
        BackdropMode::Mica => BackdropMode::Acrylic,
        other => other,
    }
}

#[inline]
fn body_viewport(height_dip: f32) -> (f32, f32) {
    (
        HEADER_H_DIP + 4.0,
        (height_dip - FOOTER_H_DIP).max(HEADER_H_DIP + 40.0),
    )
}

#[inline]
fn clamp_scroll(target: f32, content_height: f32, viewport_h: f32) -> f32 {
    let max_scroll = (content_height - viewport_h).max(0.0);
    target.clamp(0.0, max_scroll)
}

fn ensure_anim_timer(st: &mut SettingsState) {
    if !st.timer_running {
        st.timer_running = true;
        st.anim_clock.reset();
        unsafe {
            let _ = SetTimer(st.hwnd, SETTINGS_ANIM_TIMER_ID, 16, None);
        }
    }
}

fn commit_instant_save(st: &mut SettingsState, note: Option<String>) -> (EventBus, Config) {
    let _ = st.config.validate_and_normalize();
    st.status_note = note;
    st.save_flash_secs = 1.6;
    ensure_anim_timer(st);
    (st.bus.clone(), st.config.clone())
}

fn in_rect(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

fn push_clipped_hit(
    hits: &mut Vec<HitRegion>,
    rect: (f32, f32, f32, f32),
    clip_top: f32,
    clip_bot: f32,
    action: HitAction,
) {
    let t = rect.1.max(clip_top);
    let b = rect.3.min(clip_bot);
    if b > t + 1.0 {
        hits.push(HitRegion {
            rect: (rect.0, t, rect.2, b),
            action,
        });
    }
}

unsafe extern "system" fn settings_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_NCACTIVATE => LRESULT(1),
        WM_NCPAINT => LRESULT(0),
        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_GETMINMAXINFO => {
            let dpi = SETTINGS_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.dpi).unwrap_or(96));
            let mmi = lparam.0 as *mut MINMAXINFO;
            if !mmi.is_null() {
                unsafe {
                    (*mmi).ptMinTrackSize.x = dip_to_px(SETTINGS_MIN_W_DIP, dpi);
                    (*mmi).ptMinTrackSize.y = dip_to_px(SETTINGS_MIN_H_DIP, dpi);
                }
            }
            LRESULT(0)
        }
        WM_NCHITTEST => {
            let x_scr = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_scr = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(hwnd, &mut wr) }.is_ok() {
                let dpi =
                    SETTINGS_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.dpi).unwrap_or(96));
                let b = dip_to_px(RESIZE_BORDER_DIP, dpi).max(5);
                let on_l = x_scr >= wr.left && x_scr < wr.left + b;
                let on_r = x_scr <= wr.right && x_scr > wr.right - b;
                let on_t = y_scr >= wr.top && y_scr < wr.top + b;
                let on_b = y_scr <= wr.bottom && y_scr > wr.bottom - b;

                let hit = match (on_l, on_r, on_t, on_b) {
                    (true, _, true, _) => HTTOPLEFT,
                    (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT,
                    (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, _, _, _) => HTLEFT,
                    (_, true, _, _) => HTRIGHT,
                    (_, _, true, _) => HTTOP,
                    (_, _, _, true) => HTBOTTOM,
                    _ => HTCLIENT,
                };
                return LRESULT(hit as isize);
            }
            LRESULT(HTCLIENT as isize)
        }
        WM_SIZE => {
            let new_w = ((lparam.0 & 0xFFFF) as u32).max(1);
            let new_h = (((lparam.0 >> 16) & 0xFFFF) as u32).max(1);
            let resized = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                st.width_px = new_w;
                st.height_px = new_h;
                let scale = 96.0 / (st.dpi.max(96) as f32);
                st.width_dip = (new_w as f32) * scale;
                st.height_dip = (new_h as f32) * scale;
                st.open_dropdown = None;
                let (v_top, v_bot) = body_viewport(st.height_dip);
                let view_h = (v_bot - v_top).max(1.0);
                st.scroll_y = clamp_scroll(st.scroll_y, st.content_height, view_h);
                st.scroll_target_y = clamp_scroll(st.scroll_target_y, st.content_height, view_h);
                if let Some(rt) = st.target.as_ref() {
                    let _ = unsafe {
                        rt.Resize(&D2D_SIZE_U {
                            width: new_w,
                            height: new_h,
                        })
                    };
                }
                true
            });
            if resized {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
            let suggested = lparam.0 as *const RECT;
            if !suggested.is_null() {
                let r = unsafe { *suggested };
                let w_px = (r.right - r.left).max(1);
                let h_px = (r.bottom - r.top).max(1);
                SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.dpi = new_dpi;
                        st.width_px = w_px as u32;
                        st.height_px = h_px as u32;
                        let scale = 96.0 / (new_dpi as f32);
                        st.width_dip = (w_px as f32) * scale;
                        st.height_dip = (h_px as f32) * scale;
                        if let Some(rt) = st.target.as_ref() {
                            unsafe {
                                rt.SetDpi(new_dpi as f32, new_dpi as f32);
                                let _ = rt.Resize(&D2D_SIZE_U {
                                    width: st.width_px,
                                    height: st.height_px,
                                });
                            }
                        }
                    }
                });
                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        r.left,
                        r.top,
                        w_px,
                        h_px,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE {
                let bus_opt =
                    SETTINGS_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.bus.clone()));
                if let Some(bus) = bus_opt {
                    bus.emit(ShellEvent::Window(WindowEvent::Focused {
                        hwnd: hwnd.0 as isize,
                    }));
                }
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == 1 {
                let cursor_id = SETTINGS_STATE.with(|cell| {
                    match cell.borrow().as_ref().and_then(|s| s.hovered_action) {
                        Some(HitAction::FocusSearch | HitAction::CalFocusField(_)) => IDC_IBEAM,
                        Some(_) => IDC_HAND,
                        None => IDC_ARROW,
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
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as f32;
            let repaint = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if st.open_dropdown.is_some() {
                    st.open_dropdown = None;
                }
                let (v_top, v_bot) = body_viewport(st.height_dip);
                let view_h = (v_bot - v_top).max(1.0);
                let step = -(delta / 120.0) * 56.0;
                let next = clamp_scroll(st.scroll_target_y + step, st.content_height, view_h);
                if (next - st.scroll_target_y).abs() > 0.1 {
                    st.scroll_target_y = next;
                    ensure_anim_timer(st);
                    true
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
        WM_TIMER => {
            if wparam.0 == SETTINGS_ANIM_TIMER_ID {
                let (keep, repaint) = SETTINGS_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return (false, false);
                    };
                    let dt = st.anim_clock.tick_dt();
                    let mut any_active = false;

                    // 1. Animate all toggle switches smoothly toward their current config value
                    let step = (dt * 12.0).min(1.0);
                    let cfg_snap = st.config.clone();
                    for (&key, pos) in st.switch_anim.iter_mut() {
                        if let Some(row) = find_row_by_key(key, &cfg_snap) {
                            if let SettingControl::Switch { get, .. } = row.control {
                                let target = if get(&cfg_snap) { 1.0 } else { 0.0 };
                                let diff = target - *pos;
                                if diff.abs() > 0.008 {
                                    *pos += diff * (1.0 - (-step * 1.4).exp()).max(step * 0.65);
                                    any_active = true;
                                } else {
                                    *pos = target;
                                }
                            }
                        }
                    }

                    // 2. Spring-glide sidebar active tab pill
                    if st.sidebar_pill_y.step(dt) {
                        any_active = true;
                    }

                    // 3. Smooth damped vertical scroll
                    let scroll_diff = st.scroll_target_y - st.scroll_y;
                    if scroll_diff.abs() > 0.35 {
                        st.scroll_y += scroll_diff * (1.0 - (-dt * 16.0).exp());
                        any_active = true;
                    } else if scroll_diff.abs() > 0.0 {
                        st.scroll_y = st.scroll_target_y;
                    }

                    // 4. Animate open dropdown expand
                    if let Some(dd) = st.open_dropdown.as_mut() {
                        if dd.anim < 0.995 {
                            dd.anim = (dd.anim + dt * 10.0).min(1.0);
                            any_active = true;
                        } else {
                            dd.anim = 1.0;
                        }
                    }

                    // 5. Animate Saved confirmation flash
                    if st.save_flash_secs > 0.0 {
                        st.save_flash_secs = (st.save_flash_secs - dt).max(0.0);
                        any_active = true;
                    }

                    // 6. Poll non-blocking background calendar feed test
                    if let Some(rx) = st.cal.test_rx.as_ref() {
                        match rx.try_recv() {
                            Ok(Ok(count)) => {
                                st.cal.test_rx = None;
                                st.cal.test_state = CalTestState::Ok(if count == 0 {
                                    "Connected — valid .ics feed (0 events in window)".to_string()
                                } else if count == 1 {
                                    "Connected — 1 event found in calendar window".to_string()
                                } else {
                                    format!("Connected — {count} events found in calendar window")
                                });
                            }
                            Ok(Err(err)) => {
                                st.cal.test_rx = None;
                                st.cal.test_state = CalTestState::Err(err);
                            }
                            Err(crossbeam_channel::TryRecvError::Empty) => {
                                any_active = true;
                            }
                            Err(crossbeam_channel::TryRecvError::Disconnected) => {
                                st.cal.test_rx = None;
                                st.cal.test_state =
                                    CalTestState::Err("Calendar test cancelled".to_string());
                            }
                        }
                    }

                    if !any_active {
                        st.timer_running = false;
                    }
                    (any_active, true)
                });
                unsafe {
                    if !keep {
                        let _ = KillTimer(hwnd, SETTINGS_ANIM_TIMER_ID);
                    }
                    if repaint {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let vk = wparam.0 as u16;
            let ctrl_down = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
            let alt_down = unsafe { (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
            let shift_down = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
            let win_down = unsafe {
                ((GetKeyState(VK_LWIN.0 as i32) as u16 & 0x8000) != 0)
                    || ((GetKeyState(VK_RWIN.0 as i32) as u16 & 0x8000) != 0)
            };

            // If currently recording a hotkey binding, capture the combo here before normal shortcuts.
            let rec_save: Option<(bool, Option<(EventBus, Config)>)> = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let key = st.recording_hotkey?;
                if vk == VK_ESCAPE.0 {
                    st.recording_hotkey = None;
                    st.status_note = Some("Hotkey recording cancelled".to_string());
                    return Some((true, None));
                }
                if (vk == VK_BACK.0 || vk == VK_DELETE.0)
                    && !ctrl_down
                    && !alt_down
                    && !shift_down
                    && !win_down
                {
                    if key == "hotkeys.recovery" {
                        st.status_note = Some("Recovery hotkey cannot be cleared".to_string());
                        st.recording_hotkey = None;
                        return Some((true, None));
                    }
                    if let Some(row) = find_row_by_key(key, &st.config) {
                        if let SettingControl::Hotkey { set, .. } = row.control {
                            set(&mut st.config, String::new());
                            st.recording_hotkey = None;
                            let saved = commit_instant_save(st, Some("Hotkey unbound".to_string()));
                            return Some((true, Some(saved)));
                        }
                    }
                    st.recording_hotkey = None;
                    return Some((true, None));
                }
                if let Some(formatted) = crate::platform::hotkey::format_hotkey_from_vk(
                    ctrl_down,
                    alt_down,
                    shift_down,
                    win_down,
                    vk as u32,
                ) {
                    let all_bindings = model::all_hotkey_bindings(&st.config);
                    if let Some(conflict) = crate::platform::hotkey::check_hotkey_conflict(
                        key,
                        &formatted,
                        &all_bindings,
                    ) {
                        st.status_note = Some(format!("{formatted}: {conflict}"));
                        return Some((true, None));
                    }
                    if let Some(row) = find_row_by_key(key, &st.config) {
                        if let SettingControl::Hotkey { set, .. } = row.control {
                            set(&mut st.config, formatted.clone());
                            st.recording_hotkey = None;
                            let saved = commit_instant_save(
                                st,
                                Some(format!("Hotkey set to {formatted}")),
                            );
                            return Some((true, Some(saved)));
                        }
                    }
                    st.recording_hotkey = None;
                    return Some((true, None));
                }
                // Bare modifier pressed while recording — swallow without exiting recording mode.
                Some((false, None))
            });
            if let Some((repaint, to_save)) = rec_save {
                if let Some((bus, cfg)) = to_save {
                    bus.emit(ShellEvent::Ui(UiAction::SaveConfig(Box::new(cfg))));
                }
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }
            if msg == WM_SYSKEYDOWN {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }

            if ctrl_down && vk == b'F' as u16 {
                let repaint = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        st.search_focused = true;
                        st.open_dropdown = None;
                        return true;
                    }
                    false
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                return LRESULT(0);
            }

            if vk == VK_ESCAPE.0 {
                let handled = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.open_dropdown.is_some() {
                            st.open_dropdown = None;
                            return true;
                        }
                        if st.search_focused || !st.search_query.is_empty() {
                            st.search_query.clear();
                            st.search_focused = false;
                            st.scroll_y = 0.0;
                            st.scroll_target_y = 0.0;
                            return true;
                        }
                        if st.active_tab == SettingsTab::Calendar && st.cal.open {
                            st.cal.open = false;
                            st.cal.select_all = false;
                            st.status_note = None;
                            return true;
                        }
                    }
                    false
                });
                if handled {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else {
                    SettingsWindow::close();
                }
                return LRESULT(0);
            } else if vk == VK_TAB.0 {
                let repaint = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.search_focused && st.active_tab == SettingsTab::Calendar && st.cal.open {
                            st.cal.focus = match st.cal.focus {
                                CalFormField::Name => CalFormField::Url,
                                CalFormField::Url => CalFormField::Name,
                            };
                            st.cal.select_all = false;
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
            } else if vk == VK_RETURN.0 {
                let save_emit: Option<(EventBus, Config)> = SETTINGS_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let st = borrow.as_mut()?;
                    if !st.search_focused && st.active_tab == SettingsTab::Calendar && st.cal.open {
                        return submit_calendar_form(st);
                    }
                    None
                });
                if let Some((bus, cfg)) = save_emit {
                    bus.emit(ShellEvent::Ui(UiAction::SaveConfig(Box::new(cfg))));
                    bus.emit(ShellEvent::Ui(UiAction::RefreshCalendar));
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else if ctrl_down && vk == b'A' as u16 {
                let repaint = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.search_focused && st.active_tab == SettingsTab::Calendar && st.cal.open {
                            let non_empty = match st.cal.focus {
                                CalFormField::Name => !st.cal.name.is_empty(),
                                CalFormField::Url => !st.cal.url.is_empty(),
                            };
                            st.cal.select_all = non_empty;
                            return non_empty;
                        }
                    }
                    false
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if ctrl_down && (vk == b'C' as u16 || vk == b'X' as u16) {
                let is_cut = vk == b'X' as u16;
                let repaint = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.search_focused && st.active_tab == SettingsTab::Calendar && st.cal.open {
                            let buf = match st.cal.focus {
                                CalFormField::Name => &mut st.cal.name,
                                CalFormField::Url => &mut st.cal.url,
                            };
                            if !buf.is_empty() {
                                let _ = write_clipboard_text(buf);
                                if is_cut {
                                    buf.clear();
                                    st.cal.select_all = false;
                                    return true;
                                }
                            }
                        }
                    }
                    false
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            } else if (ctrl_down && vk == VK_BACK.0) || vk == VK_DELETE.0 {
                let is_delete = vk == VK_DELETE.0;
                let repaint = SETTINGS_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.search_focused {
                            if !is_delete {
                                let changed = delete_prev_word(&mut st.search_query);
                                if changed {
                                    st.scroll_y = 0.0;
                                    st.scroll_target_y = 0.0;
                                }
                                return changed;
                            }
                        } else if st.active_tab == SettingsTab::Calendar && st.cal.open {
                            let buf = match st.cal.focus {
                                CalFormField::Name => &mut st.cal.name,
                                CalFormField::Url => &mut st.cal.url,
                            };
                            if st.cal.select_all {
                                buf.clear();
                                st.cal.select_all = false;
                                return true;
                            } else if !is_delete {
                                return delete_prev_word(buf);
                            }
                        }
                    }
                    false
                });
                if repaint {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch = wparam.0 as u32;
            let repaint = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if matches!(ch, 1 | 3 | 6 | 24 | 127) {
                    return false;
                }

                // Route typing to Search bar when focused
                if st.search_focused {
                    let changed = if ch == 8 {
                        st.search_query.pop().is_some()
                    } else if ch == 22 {
                        if let Some(clip) = read_clipboard_text() {
                            let clean: String = clip
                                .chars()
                                .filter(|c| !c.is_control())
                                .take(48usize.saturating_sub(st.search_query.len()))
                                .collect();
                            if !clean.is_empty() {
                                st.search_query.push_str(&clean);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else if ch >= 32 {
                        if let Some(c) = char::from_u32(ch) {
                            if st.search_query.len() < 48 {
                                st.search_query.push(c);
                                true
                            } else {
                                false
                            }
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if changed {
                        st.scroll_y = 0.0;
                        st.scroll_target_y = 0.0;
                        st.open_dropdown = None;
                    }
                    return changed;
                }

                // Route typing to Calendar inline form when open
                if st.active_tab != SettingsTab::Calendar || !st.cal.open {
                    return false;
                }
                st.cal.error = None;
                if st.cal.focus == CalFormField::Url {
                    st.cal.test_state = CalTestState::Idle;
                    st.cal.test_rx = None;
                }
                let select_all = st.cal.select_all;
                let (buf, max_len) = match st.cal.focus {
                    CalFormField::Name => (&mut st.cal.name, 48usize),
                    CalFormField::Url => (&mut st.cal.url, 512usize),
                };
                if ch == 8 {
                    if select_all {
                        buf.clear();
                        st.cal.select_all = false;
                        true
                    } else {
                        buf.pop().is_some()
                    }
                } else if ch == 22 {
                    if let Some(clip) = read_clipboard_text() {
                        if select_all {
                            buf.clear();
                            st.cal.select_all = false;
                        }
                        let clean: String = clip
                            .chars()
                            .filter(|c| !c.is_control())
                            .take(max_len.saturating_sub(buf.len()))
                            .collect();
                        if !clean.is_empty() {
                            buf.push_str(&clean);
                            return true;
                        }
                    }
                    false
                } else if ch >= 32 {
                    if let Some(c) = char::from_u32(ch) {
                        if select_all {
                            buf.clear();
                            st.cal.select_all = false;
                        }
                        if buf.len() < max_len {
                            buf.push(c);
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
        WM_CLOSE => {
            SettingsWindow::close();
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe {
                let _ = KillTimer(hwnd, SETTINGS_ANIM_TIMER_ID);
            }
            let bus_opt = SETTINGS_STATE.with(|cell| cell.borrow_mut().take().map(|s| s.bus));
            if let Some(bus) = bus_opt {
                bus.emit(ShellEvent::Window(WindowEvent::DestroyedOrHidden {
                    hwnd: hwnd.0 as isize,
                }));
            }
            info!("destroyed lazy Settings UI and released resources");
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let (need_track, repaint) = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return (false, false);
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;
                let need_track = !st.tracking_mouse;
                st.tracking_mouse = true;

                // Reverse-search so overlapping clear buttons inside inputs win
                let new_hover = if st.open_dropdown.is_some() {
                    st.dropdown_hits
                        .iter()
                        .rev()
                        .find(|r| in_rect(x, y, r.rect))
                        .map(|r| r.action)
                } else {
                    st.hit_regions
                        .iter()
                        .rev()
                        .find(|r| in_rect(x, y, r.rect))
                        .map(|r| r.action)
                };

                let changed = new_hover != st.hovered_action;
                st.hovered_action = new_hover;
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
            let repaint = SETTINGS_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    return st.hovered_action.take().is_some();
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
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

            enum PostClick {
                None,
                Close,
                DragTitlebar,
                OpenToml(PathBuf),
                Save(EventBus, Config),
                SaveAndPreview(EventBus, Config, NotificationPosition),
                SaveAndRefreshCalendar(EventBus, Config),
                RefreshCalendar(EventBus),
                RestoreTaskbar(EventBus),
                PreviewToast(EventBus, NotificationPosition),
            }

            let outcome = SETTINGS_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return PostClick::None;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x = x_px * scale;
                let y = y_px * scale;

                // 1. Intercept clicks for open dropdown first
                if st.open_dropdown.is_some() {
                    if let Some(HitAction::DropdownOption(key, opt_idx)) = st
                        .dropdown_hits
                        .iter()
                        .rev()
                        .find(|r| in_rect(x, y, r.rect))
                        .map(|r| r.action)
                    {
                        if let Some(row) = find_row_by_key(key, &st.config) {
                            if let SettingControl::Dropdown { set, .. } = row.control {
                                set(&mut st.config, opt_idx);
                            }
                        }
                        st.open_dropdown = None;
                        let (bus, cfg) = commit_instant_save(st, None);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return PostClick::Save(bus, cfg);
                    }
                    st.open_dropdown = None;
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return PostClick::None;
                }

                // 2. Hit-test (reverse order so nested buttons like ClearSearch win)
                let hit = st
                    .hit_regions
                    .iter()
                    .rev()
                    .find(|r| in_rect(x, y, r.rect))
                    .map(|r| (r.rect, r.action));

                // Clicking anywhere outside the search box unfocuses it
                if !matches!(hit, Some((_, HitAction::FocusSearch))) && st.search_focused {
                    st.search_focused = false;
                }

                if let Some((rect, action)) = hit {
                    match action {
                        HitAction::Close => return PostClick::Close,
                        HitAction::FocusSearch => {
                            st.search_focused = true;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::ClearSearch => {
                            st.search_query.clear();
                            st.search_focused = false;
                            st.scroll_y = 0.0;
                            st.scroll_target_y = 0.0;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::ResetActiveTab => {
                            let note = reset_tab_defaults(st.active_tab, &mut st.config);
                            let (bus, cfg) = commit_instant_save(st, Some(note.to_string()));
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::Save(bus, cfg);
                        }
                        HitAction::Tab(tab) => {
                            st.active_tab = tab;
                            st.search_query.clear();
                            st.search_focused = false;
                            st.sidebar_pill_y.set_target(sidebar_tab_top(tab));
                            st.scroll_y = 0.0;
                            st.scroll_target_y = 0.0;
                            st.open_dropdown = None;
                            st.status_note = None;
                            ensure_anim_timer(st);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::Toggle(key) => {
                            if let Some(row) = find_row_by_key(key, &st.config) {
                                if let SettingControl::Switch { get, toggle } = row.control {
                                    let cur = get(&st.config);
                                    st.switch_anim
                                        .entry(key)
                                        .or_insert(if cur { 1.0 } else { 0.0 });
                                    toggle(&mut st.config);
                                    let (bus, cfg) = commit_instant_save(st, None);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return PostClick::Save(bus, cfg);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::Segment(key, idx) => {
                            if let Some(row) = find_row_by_key(key, &st.config) {
                                if let SettingControl::Segmented { set, .. } = row.control {
                                    set(&mut st.config, idx);
                                    let (bus, cfg) = commit_instant_save(st, None);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return PostClick::Save(bus, cfg);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::DropdownTrigger(key) => {
                            if let Some(row) = find_row_by_key(key, &st.config) {
                                if let SettingControl::Dropdown { options, get, .. } = row.control {
                                    st.open_dropdown = Some(OpenDropdown {
                                        key,
                                        anchor: rect,
                                        options,
                                        selected_idx: get(&st.config),
                                        anim: 0.05,
                                    });
                                    ensure_anim_timer(st);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::DropdownOption(_, _) => return PostClick::None,
                        HitAction::StepperDec(key) => {
                            if let Some(row) = find_row_by_key(key, &st.config) {
                                if let SettingControl::Stepper { dec, .. } = row.control {
                                    dec(&mut st.config);
                                    let (bus, cfg) = commit_instant_save(st, None);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return PostClick::Save(bus, cfg);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::StepperInc(key) => {
                            if let Some(row) = find_row_by_key(key, &st.config) {
                                if let SettingControl::Stepper { inc, .. } = row.control {
                                    inc(&mut st.config);
                                    let (bus, cfg) = commit_instant_save(st, None);
                                    unsafe {
                                        let _ = InvalidateRect(hwnd, None, false);
                                    }
                                    return PostClick::Save(bus, cfg);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::HotkeyRecord(key) => {
                            st.search_focused = false;
                            st.open_dropdown = None;
                            if st.recording_hotkey == Some(key) {
                                st.recording_hotkey = None;
                                st.status_note = None;
                            } else {
                                st.recording_hotkey = Some(key);
                                st.status_note = Some(
                                    "Press a new shortcut (Backspace to unbind, Esc to cancel)"
                                        .to_string(),
                                );
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::HotkeyClear(key) => {
                            if key != "hotkeys.recovery" {
                                if let Some(row) = find_row_by_key(key, &st.config) {
                                    if let SettingControl::Hotkey { set, .. } = row.control {
                                        set(&mut st.config, String::new());
                                        if st.recording_hotkey == Some(key) {
                                            st.recording_hotkey = None;
                                        }
                                        let (bus, cfg) = commit_instant_save(
                                            st,
                                            Some("Hotkey unbound".to_string()),
                                        );
                                        unsafe {
                                            let _ = InvalidateRect(hwnd, None, false);
                                        }
                                        return PostClick::Save(bus, cfg);
                                    }
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::RestoreTaskbarNow) => {
                            st.status_note = Some("Stock Windows taskbar restored".to_string());
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::RestoreTaskbar(st.bus.clone());
                        }
                        HitAction::ActionBtn(ActionKind::PreviewNotificationToast) => {
                            let pos = st.config.notifications.position;
                            st.status_note = Some(format!("Previewing toast at {}", pos.label()));
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::PreviewToast(st.bus.clone(), pos);
                        }
                        HitAction::ActionBtn(ActionKind::OpenConfigFile) => {
                            if let Ok(paths) = crate::config::ConfigPaths::resolve() {
                                crate::platform::win_events::launch_path(
                                    &paths.config_file.to_string_lossy(),
                                );
                                st.status_note = Some("Opened config.toml".to_string());
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::OpenDailyLogFile) => {
                            let dlog_path =
                                crate::daily_log::daily_log_path_for_config(&st.config_path);
                            if !dlog_path.exists() {
                                let _ = crate::daily_log::DailyLogStore::default()
                                    .save_atomic(&dlog_path);
                            }
                            crate::platform::win_events::launch_path(&dlog_path.to_string_lossy());
                            st.status_note = Some("Opened daily_log.toml".to_string());
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::OpenLogsFolder) => {
                            if let Ok(paths) = crate::config::ConfigPaths::resolve() {
                                let _ = std::fs::create_dir_all(&paths.log_dir);
                                let _ = std::process::Command::new("explorer.exe")
                                    .arg(&paths.log_dir)
                                    .spawn();
                                st.status_note = Some("Opened logs folder".to_string());
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::CheckForUpdates) => {
                            st.status_note = Some("Checking GitHub Releases...".to_string());
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            std::thread::spawn(|| {
                                match crate::platform::updater::check_for_updates(env!(
                                    "CARGO_PKG_VERSION"
                                )) {
                                    Ok(crate::platform::updater::UpdateCheckResult::UpdateAvailable {
                                        latest,
                                        url,
                                    }) => {
                                        tracing::info!(%latest, %url, "HazelDeck update available");
                                        crate::platform::win_events::launch_path(&url);
                                    }
                                    Ok(crate::platform::updater::UpdateCheckResult::UpToDate {
                                        current,
                                    }) => {
                                        tracing::info!(%current, "HazelDeck is up to date");
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "update check failed");
                                        crate::platform::win_events::launch_path(
                                            crate::platform::updater::RELEASES_WEB_URL,
                                        );
                                    }
                                }
                            });
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::ExportDiagnostics) => {
                            if let Ok(paths) = crate::config::ConfigPaths::resolve() {
                                let monitors = crate::platform::monitors::enumerate_monitors();
                                match crate::platform::diagnostics::export_diagnostics_bundle(
                                    &paths.log_dir,
                                    &st.config,
                                    &monitors,
                                ) {
                                    Ok(out_path) => {
                                        let _ = std::process::Command::new("explorer.exe")
                                            .arg(format!("/select,{}", out_path.display()))
                                            .spawn();
                                        st.status_note =
                                            Some("Exported hazeldeck-diagnostics.txt".to_string());
                                    }
                                    Err(err) => {
                                        st.status_note =
                                            Some(format!("Diagnostics failed: {err}"));
                                    }
                                }
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::BackupConfig) => {
                            let backup_path = st.config_path.with_extension("backup.toml");
                            match crate::config::write_atomic(&backup_path, &st.config) {
                                Ok(()) => {
                                    let _ = std::process::Command::new("explorer.exe")
                                        .arg(format!("/select,{}", backup_path.display()))
                                        .spawn();
                                    st.status_note =
                                        Some("Saved config.backup.toml".to_string());
                                }
                                Err(err) => {
                                    st.status_note = Some(format!("Backup failed: {err}"));
                                }
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::ShowWelcomeGuide) => {
                            st.bus.emit(ShellEvent::Ui(UiAction::ShowOnboarding));
                            st.status_note = Some("Opened Welcome Guide".to_string());
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::ActionBtn(ActionKind::ResetAllSettings) => {
                            let pinned = st.config.dock.pinned_apps.clone();
                            let folders = st.config.dock.pinned_folders.clone();
                            let mut fresh = Config::default();
                            fresh.dock.pinned_apps = pinned;
                            fresh.dock.pinned_folders = folders;
                            fresh.general.onboarding_completed = true;
                            st.config = fresh;
                            let (bus, cfg) = commit_instant_save(
                                st,
                                Some("All settings reset to defaults (pins kept)".to_string()),
                            );
                            return PostClick::Save(bus, cfg);
                        }
                        HitAction::SetNotifPosition(pos) => {
                            st.config.notifications.position = pos;
                            let (bus, cfg) = commit_instant_save(
                                st,
                                Some(format!("Moved banners to {}", pos.label())),
                            );
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::SaveAndPreview(bus, cfg, pos);
                        }
                        HitAction::CalRefreshMinus => {
                            st.config.calendar.refresh_interval_minutes = st
                                .config
                                .calendar
                                .refresh_interval_minutes
                                .saturating_sub(5)
                                .max(5);
                            let (bus, cfg) = commit_instant_save(st, None);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::Save(bus, cfg);
                        }
                        HitAction::CalRefreshPlus => {
                            st.config.calendar.refresh_interval_minutes =
                                (st.config.calendar.refresh_interval_minutes + 5).min(120);
                            let (bus, cfg) = commit_instant_save(st, None);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::Save(bus, cfg);
                        }
                        HitAction::CalStartAdd(provider) => {
                            if st.cal.open
                                && st.cal.edit_idx.is_none()
                                && st.cal.provider == provider
                            {
                                st.cal.open = false;
                                st.cal.error = None;
                                st.cal.test_state = CalTestState::Idle;
                                st.cal.test_rx = None;
                            } else {
                                st.cal.open = true;
                                st.cal.edit_idx = None;
                                st.cal.provider = provider;
                                st.cal.name = provider.default_name().to_string();
                                st.cal.url.clear();
                                st.cal.color_idx = provider.default_color_idx();
                                st.cal.focus = CalFormField::Url;
                                st.cal.select_all = false;
                                st.cal.error = None;
                                st.cal.test_state = CalTestState::Idle;
                                st.cal.test_rx = None;
                            }
                            st.status_note = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalStartEdit(idx) => {
                            if let Some(feed) = st.config.calendar.feeds.get(idx).cloned() {
                                st.cal.open = true;
                                st.cal.edit_idx = Some(idx);
                                st.cal.provider = infer_calendar_provider(&feed.url);
                                st.cal.name = feed.name;
                                st.cal.url = feed.url;
                                st.cal.color_idx = feed
                                    .color
                                    .as_deref()
                                    .and_then(|c| {
                                        CAL_PRESET_COLORS
                                            .iter()
                                            .position(|p| p.eq_ignore_ascii_case(c))
                                    })
                                    .unwrap_or(idx % CAL_PRESET_COLORS.len());
                                st.cal.focus = CalFormField::Url;
                                st.cal.select_all = false;
                                st.cal.error = None;
                                st.cal.test_state = CalTestState::Idle;
                                st.cal.test_rx = None;
                                st.scroll_target_y = 0.0;
                                ensure_anim_timer(st);
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                            }
                            return PostClick::None;
                        }
                        HitAction::CalFocusField(field) => {
                            let now = std::time::Instant::now();
                            let is_dbl = st
                                .cal
                                .last_field_click
                                .map(|(prev_f, prev_t)| {
                                    prev_f == field && now.duration_since(prev_t).as_millis() <= 400
                                })
                                .unwrap_or(false);
                            st.cal.last_field_click = Some((field, now));
                            st.cal.focus = field;
                            if is_dbl {
                                let non_empty = match field {
                                    CalFormField::Name => !st.cal.name.is_empty(),
                                    CalFormField::Url => !st.cal.url.is_empty(),
                                };
                                st.cal.select_all = non_empty;
                            } else {
                                st.cal.select_all = false;
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalSelectColor(idx) => {
                            st.cal.color_idx = idx % CAL_PRESET_COLORS.len();
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalPasteUrl => {
                            st.cal.focus = CalFormField::Url;
                            st.cal.select_all = false;
                            st.cal.error = None;
                            st.cal.test_state = CalTestState::Idle;
                            st.cal.test_rx = None;
                            if let Some(clip) = read_clipboard_text() {
                                let clean: String = clip
                                    .trim()
                                    .trim_matches('"')
                                    .chars()
                                    .filter(|c| !c.is_control())
                                    .take(512)
                                    .collect();
                                if !clean.is_empty() {
                                    st.cal.url = clean;
                                    st.status_note = Some("Pasted URL from clipboard".to_string());
                                } else {
                                    st.cal.error = Some(
                                        "Clipboard is empty — copy your .ics link first"
                                            .to_string(),
                                    );
                                }
                            } else {
                                st.cal.error = Some("Clipboard has no text to paste".to_string());
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalTestUrl => {
                            let url = st.cal.url.trim().trim_matches('"').to_string();
                            if url.is_empty() {
                                st.cal.error = Some(
                                    "Paste an https://, webcal://, or local .ics path to test"
                                        .to_string(),
                                );
                            } else {
                                st.cal.error = None;
                                st.cal.test_state = CalTestState::Testing;
                                let (tx, rx) = bounded(1);
                                st.cal.test_rx = Some(rx);
                                ensure_anim_timer(st);
                                std::thread::Builder::new()
                                    .name("hazeldeck-cal-test".to_string())
                                    .spawn(move || {
                                        let res =
                                            crate::platform::calendar::test_calendar_feed(&url);
                                        let _ = tx.send(res);
                                    })
                                    .ok();
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalSubmitAdd => {
                            let out = submit_calendar_form(st);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            if let Some((bus, cfg)) = out {
                                return PostClick::SaveAndRefreshCalendar(bus, cfg);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalCancelAdd => {
                            st.cal.open = false;
                            st.cal.edit_idx = None;
                            st.cal.error = None;
                            st.cal.test_state = CalTestState::Idle;
                            st.cal.test_rx = None;
                            st.status_note = None;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalSyncNow => {
                            st.status_note = Some("Syncing connected calendars…".to_string());
                            st.save_flash_secs = 1.6;
                            ensure_anim_timer(st);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                            return PostClick::RefreshCalendar(st.bus.clone());
                        }
                        HitAction::CalToggleFeed(idx) => {
                            if let Some(feed) = st.config.calendar.feeds.get_mut(idx) {
                                feed.enabled = !feed.enabled;
                                let (bus, cfg) = commit_instant_save(st, None);
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return PostClick::SaveAndRefreshCalendar(bus, cfg);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalCycleFeedColor(idx) => {
                            if let Some(feed) = st.config.calendar.feeds.get_mut(idx) {
                                let cur = feed
                                    .color
                                    .as_deref()
                                    .and_then(|c| {
                                        CAL_PRESET_COLORS
                                            .iter()
                                            .position(|p| p.eq_ignore_ascii_case(c))
                                    })
                                    .unwrap_or(0);
                                let next = (cur + 1) % CAL_PRESET_COLORS.len();
                                feed.color = Some(CAL_PRESET_COLORS[next].to_string());
                                let (bus, cfg) = commit_instant_save(st, None);
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return PostClick::Save(bus, cfg);
                            }
                            return PostClick::None;
                        }
                        HitAction::CalRemoveFeed(idx) => {
                            if idx < st.config.calendar.feeds.len() {
                                st.config.calendar.feeds.remove(idx);
                                if st.cal.edit_idx == Some(idx) {
                                    st.cal.open = false;
                                    st.cal.edit_idx = None;
                                } else if let Some(edit_i) = st.cal.edit_idx {
                                    if idx < edit_i {
                                        st.cal.edit_idx = Some(edit_i - 1);
                                    }
                                }
                                let (bus, cfg) = commit_instant_save(
                                    st,
                                    Some("Calendar removed".to_string()),
                                );
                                unsafe {
                                    let _ = InvalidateRect(hwnd, None, false);
                                }
                                return PostClick::SaveAndRefreshCalendar(bus, cfg);
                            }
                            return PostClick::None;
                        }
                        HitAction::OpenToml => return PostClick::OpenToml(st.config_path.clone()),
                    }
                }

                if y <= HEADER_H_DIP {
                    return PostClick::DragTitlebar;
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                PostClick::None
            });

            match outcome {
                PostClick::Close => SettingsWindow::close(),
                PostClick::DragTitlebar => unsafe {
                    let _ = ReleaseCapture();
                    let _ = SendMessageW(
                        hwnd,
                        WM_NCLBUTTONDOWN,
                        WPARAM(HTCAPTION as usize),
                        LPARAM(0),
                    );
                },
                PostClick::OpenToml(path) => {
                    if std::process::Command::new("notepad.exe")
                        .arg(&path)
                        .spawn()
                        .is_err()
                    {
                        launch_path(&path.to_string_lossy());
                    }
                }
                PostClick::Save(bus, cfg) => {
                    bus.emit(ShellEvent::Ui(UiAction::SaveConfig(Box::new(cfg))));
                }
                PostClick::SaveAndPreview(bus, cfg, pos) => {
                    bus.emit(ShellEvent::Ui(UiAction::SaveConfig(Box::new(cfg))));
                    bus.emit(ShellEvent::Ui(UiAction::PreviewNotificationToast(pos)));
                }
                PostClick::SaveAndRefreshCalendar(bus, cfg) => {
                    bus.emit(ShellEvent::Ui(UiAction::SaveConfig(Box::new(cfg))));
                    bus.emit(ShellEvent::Ui(UiAction::RefreshCalendar));
                }
                PostClick::RefreshCalendar(bus) => {
                    bus.emit(ShellEvent::Ui(UiAction::RefreshCalendar));
                }
                PostClick::RestoreTaskbar(bus) => {
                    bus.emit(ShellEvent::Ui(UiAction::RestoreTaskbarNow));
                }
                PostClick::PreviewToast(bus, pos) => {
                    bus.emit(ShellEvent::Ui(UiAction::PreviewNotificationToast(pos)));
                }
                PostClick::None => {}
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_settings(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::model::{
        SettingsTab, build_tab_sections, measure_sections_height, reset_tab_defaults,
        search_all_sections,
    };
    use super::*;
    use crate::config::ThemePreset;
    use crate::ui::theme::apply_theme_preset;

    #[test]
    fn all_setting_keys_are_unique() {
        let cfg = Config::default();
        let mut seen = HashSet::new();
        for &tab in &SettingsTab::ALL {
            for sec in build_tab_sections(tab, &cfg) {
                for row in sec.rows {
                    assert!(
                        seen.insert(row.key),
                        "duplicate setting key detected: {}",
                        row.key
                    );
                }
            }
        }
        assert!(seen.len() >= 35, "expected at least 35 declarative settings");
    }

    #[test]
    fn cross_tab_search_finds_settings_by_label_and_keyword() {
        let cfg = Config::default();
        let opacity_hits = search_all_sections("opacity", &cfg);
        assert_eq!(opacity_hits.len(), 1);
        assert_eq!(opacity_hits[0].title, "APPEARANCE");

        let intellihide_hits = search_all_sections("intellihide", &cfg);
        assert_eq!(intellihide_hits.len(), 1);
        assert_eq!(intellihide_hits[0].title, "DOCK");

        let empty_hits = search_all_sections("zzzz_nonexistent", &cfg);
        assert!(empty_hits.is_empty());
    }

    #[test]
    fn theme_preset_is_decoupled_from_dock_and_topbar_dimensions() {
        let mut cfg = Config::default();
        cfg.monitors.topbar_height_dip = 40;
        cfg.dock.icon_size_dip = 52;
        cfg.dock.magnification = false;
        cfg.theme.dock_spacing_dip = 16.0;

        apply_theme_preset(&mut cfg, ThemePreset::MacosFloatingPill);

        assert_eq!(cfg.theme.preset, ThemePreset::MacosFloatingPill);
        assert!(cfg.theme.topbar_floating);
        // Layout & behavior settings must remain untouched
        assert_eq!(cfg.monitors.topbar_height_dip, 40);
        assert_eq!(cfg.dock.icon_size_dip, 52);
        assert!(!cfg.dock.magnification);
        assert_eq!(cfg.theme.dock_spacing_dip, 16.0);
    }

    #[test]
    fn dock_reset_preserves_pinned_apps() {
        let mut cfg = Config::default();
        cfg.dock.pinned_apps.push("code.exe".to_string());
        cfg.dock.icon_size_dip = 64;
        cfg.dock.auto_hide = true;

        reset_tab_defaults(SettingsTab::Dock, &mut cfg);

        assert_eq!(cfg.dock.pinned_apps, vec!["code.exe".to_string()]);
        assert_eq!(cfg.dock.icon_size_dip, Config::default().dock.icon_size_dip);
        assert_eq!(cfg.dock.auto_hide, Config::default().dock.auto_hide);
    }

    #[test]
    fn topbar_scroll_clamps_cleanly() {
        let cfg = Config::default();
        let sections = build_tab_sections(SettingsTab::TopBar, &cfg);
        let content_h = measure_sections_height(&sections);
        let (v_top, v_bot) = body_viewport(SETTINGS_H_DIP as f32);
        let view_h = v_bot - v_top;
        assert!(
            content_h > view_h,
            "Top Bar content ({content_h}) should exceed viewport ({view_h}) and be scrollable"
        );
        assert_eq!(clamp_scroll(-20.0, content_h, view_h), 0.0);
        let max_s = content_h - view_h;
        assert!((clamp_scroll(9999.0, content_h, view_h) - max_s).abs() < 0.01);
    }
}
