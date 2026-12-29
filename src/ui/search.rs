use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use tracing::warn;
use windows::Win32::Foundation::{BOOL, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_HIT_TEST_METRICS, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat, IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL, VK_DELETE, VK_DOWN, VK_END,
    VK_ESCAPE, VK_HOME, VK_LEFT, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, KillTimer,
    LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer,
    SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::index::{SearchItem, SearchItemKind, SystemActionKind, execute_system_action};
use crate::ipc::{EventBus, IconData, ShellEvent, UiAction};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::platform::win_events::{
    activate_window, copy_text_to_clipboard, launch_path, read_text_from_clipboard,
};
use crate::state::ShellState;
use crate::state::icons::dpi_to_bucket;

use super::anim::{AnimClock, Spring};
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::icons_vec::draw_search_icon;
use super::theme::{
    FluentTokens, RADIUS_WINDOW, apply_dwm_surface_style, paint_ambient_glow, paint_badge_pill,
    paint_glass_frame,
};

const SEARCH_WIDTH_DIP: i32 = 640;
const SEARCH_INPUT_H_DIP: i32 = 58;
const SEARCH_ROW_H_DIP: i32 = 50;
const SEARCH_FOOTER_H_DIP: i32 = 30;
const SEARCH_PAD_BOTTOM_DIP: i32 = 6;
const INPUT_LEFT_DIP: f32 = 50.0;
const INPUT_RIGHT_PAD_DIP: f32 = 22.0;
const SEARCH_CARET_TIMER_ID: usize = 77;
const SEARCH_ANIM_TIMER_ID: usize = 78;

struct SearchState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    input_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    icons_bgra: HashMap<String, IconData>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    monitor: Option<MonitorInfo>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    visible: bool,
    query: String,
    caret_idx: usize,
    sel_anchor: usize,
    caret_visible: bool,
    selecting_text: bool,
    last_input_click: Option<Instant>,
    query_seq: u64,
    results: Vec<SearchItem>,
    selected_idx: usize,
    sel_y: Spring,
    anim_clock: AnimClock,
    anim_running: bool,
}

thread_local! {
    static SEARCH_STATE: RefCell<Option<SearchState>> = const { RefCell::new(None) };
}

/// Pre-warmed Fluent Spotlight Search overlay (`Alt+Space`).
pub struct SearchSurface;

impl SearchSurface {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let input_fmt = d2d.create_text_format_weighted(18.0, false)?;
        let title_fmt = d2d.create_text_format_weighted(13.5, true)?;
        let sub_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let badge_fmt = d2d.create_text_format_weighted(10.5, true)?;
        let icon_fmt = d2d.create_icon_format(16.0)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&sub_fmt);
        d2d.set_single_line_ellipsis(&badge_fmt);

        unsafe {
            let _ = input_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = input_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetTextAlignment(
                windows::Win32::Graphics::DirectWrite::DWRITE_TEXT_ALIGNMENT_CENTER,
            );
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(search_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Search"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Search"),
                w!("HazelDeck Search"),
                WS_POPUP,
                0,
                0,
                SEARCH_WIDTH_DIP,
                SEARCH_INPUT_H_DIP,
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

        SEARCH_STATE.with(|cell| {
            *cell.borrow_mut() = Some(SearchState {
                hwnd,
                d2d,
                bus,
                input_fmt,
                title_fmt,
                sub_fmt,
                badge_fmt,
                icon_fmt,
                target: None,
                icons_bgra: HashMap::new(),
                bitmaps: HashMap::new(),
                monitor: None,
                dpi: 96,
                width_px: SEARCH_WIDTH_DIP as u32,
                height_px: SEARCH_INPUT_H_DIP as u32,
                height_dip: SEARCH_INPUT_H_DIP as f32,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                visible: false,
                query: String::new(),
                caret_idx: 0,
                sel_anchor: 0,
                caret_visible: true,
                selecting_text: false,
                last_input_click: None,
                query_seq: 0,
                results: Vec::new(),
                selected_idx: 0,
                sel_y: Spring::snappy(SEARCH_INPUT_H_DIP as f32),
                anim_clock: AnimClock::new(),
                anim_running: false,
            });
        });

        Ok(Self)
    }

    pub fn toggle(&self, state: &ShellState) {
        let is_vis = SEARCH_STATE.with(|cell| {
            cell.borrow().as_ref().map(|s| s.visible).unwrap_or(false)
        });
        if is_vis {
            Self::hide();
        } else {
            self.show(state);
        }
    }

    pub fn show(&self, state: &ShellState) {
        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        let show_info: Option<(HWND, i32, i32, i32, i32, EventBus, u64)> =
            SEARCH_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;

                st.monitor = Some(mon.clone());
                st.tokens = state.tokens;
                st.backdrop = state.config.general.backdrop;
                st.query.clear();
                st.caret_idx = 0;
                st.sel_anchor = 0;
                st.caret_visible = true;
                st.selecting_text = false;
                st.selected_idx = 0;
                st.sel_y.snap(SEARCH_INPUT_H_DIP as f32);
                st.anim_running = false;
                st.query_seq += 1;
                st.visible = true;

                let eff_backdrop = match st.backdrop {
                    BackdropMode::Mica => BackdropMode::Acrylic,
                    other => other,
                };
                apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);
                let (left, top, w_px, h_px) = compute_and_resize_search_target(st)?;
                Some((
                    st.hwnd,
                    left,
                    top,
                    w_px,
                    h_px,
                    st.bus.clone(),
                    st.query_seq,
                ))
            });

        if let Some((hwnd, left, top, w_px, h_px, bus, seq)) = show_info {
            unsafe {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, left, top, w_px, h_px, SWP_SHOWWINDOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = SetTimer(hwnd, SEARCH_CARET_TIMER_ID, 530, None);
                let _ = InvalidateRect(hwnd, None, false);
            }
            bus.emit(ShellEvent::Ui(UiAction::SearchQueryChanged {
                query_id: seq,
                text: String::new(),
            }));
        }
    }

    pub fn apply_results(&self, query_id: u64, results: Vec<SearchItem>, state: &ShellState) {
        let pos_info: Option<(HWND, i32, i32, i32, i32, EventBus, Vec<String>)> =
            SEARCH_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                if !st.visible || query_id != st.query_seq {
                    return None;
                }
                st.results = results;
                st.selected_idx = 0;
                st.sel_y.snap(SEARCH_INPUT_H_DIP as f32);
                let (_, missing) = pull_icons_for_results(st, state);
                let (left, top, w_px, h_px) = compute_and_resize_search_target(st)?;
                Some((st.hwnd, left, top, w_px, h_px, st.bus.clone(), missing))
            });
        if let Some((hwnd, left, top, w_px, h_px, bus, missing)) = pos_info {
            unsafe {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, left, top, w_px, h_px, SWP_SHOWWINDOW);
                let _ = InvalidateRect(hwnd, None, false);
            }
            if !missing.is_empty() {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
        }
    }

    pub fn sync_icons(&self, state: &ShellState) {
        let repaint_hwnd: Option<HWND> = SEARCH_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible || st.results.is_empty() {
                return None;
            }
            let (updated, _) = pull_icons_for_results(st, state);
            if updated { Some(st.hwnd) } else { None }
        });
        if let Some(hwnd) = repaint_hwnd {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn sync_theme(&self, state: &ShellState) {
        let repaint_hwnd: Option<HWND> = SEARCH_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let prev_dark = st.tokens.is_dark;
            let prev_backdrop = st.backdrop;
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            if prev_dark != st.tokens.is_dark || prev_backdrop != st.backdrop {
                let eff_backdrop = match st.backdrop {
                    BackdropMode::Mica => BackdropMode::Acrylic,
                    other => other,
                };
                apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);
            }
            if st.visible { Some(st.hwnd) } else { None }
        });
        if let Some(hwnd) = repaint_hwnd {
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn reset_gpu_target(&self) {
        SEARCH_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.target = None;
                st.bitmaps.clear();
                if st.visible {
                    unsafe {
                        let _ = InvalidateRect(st.hwnd, None, false);
                    }
                }
            }
        });
    }

    pub fn hide() {
        let hide_hwnd: Option<HWND> = SEARCH_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = KillTimer(hwnd, SEARCH_CARET_TIMER_ID);
                let _ = KillTimer(hwnd, SEARCH_ANIM_TIMER_ID);
                let _ = ReleaseCapture();
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for SearchSurface {
    fn drop(&mut self) {
        SEARCH_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = KillTimer(st.hwnd, SEARCH_CARET_TIMER_ID);
                    let _ = KillTimer(st.hwnd, SEARCH_ANIM_TIMER_ID);
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn compute_and_resize_search_target(st: &mut SearchState) -> Option<(i32, i32, i32, i32)> {
    let mon = st.monitor.as_ref()?;

    let rows_h = if st.results.is_empty() {
        0
    } else {
        (st.results.len() as i32) * SEARCH_ROW_H_DIP + SEARCH_PAD_BOTTOM_DIP + SEARCH_FOOTER_H_DIP
    };
    let h_dip = SEARCH_INPUT_H_DIP + rows_h;
    let w_px = dip_to_px(SEARCH_WIDTH_DIP, mon.dpi).max(1);
    let h_px = dip_to_px(h_dip, mon.dpi).max(1);

    let left = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
    let top = mon.work_area.top + ((mon.work_area.height() as f32) * 0.20) as i32;

    let size_changed =
        st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
    st.dpi = mon.dpi;
    st.width_px = w_px as u32;
    st.height_px = h_px as u32;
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

fn execute_selected_item() {
    let chosen: Option<(SearchItem, EventBus)> = SEARCH_STATE.with(|cell| {
        let borrow = cell.borrow();
        let st = borrow.as_ref()?;
        Some((st.results.get(st.selected_idx)?.clone(), st.bus.clone()))
    });
    SearchSurface::hide();

    if let Some((item, bus)) = chosen {
        match item.kind {
            SearchItemKind::App | SearchItemKind::File => {
                if !item.target_path.is_empty() {
                    launch_path(&item.target_path);
                }
            }
            SearchItemKind::Math { result } => {
                copy_text_to_clipboard(&result);
            }
            SearchItemKind::Clipboard { text, .. } => {
                if !text.is_empty() {
                    copy_text_to_clipboard(&text);
                }
            }
            SearchItemKind::ClipboardImage { id, .. } => {
                if let Some(dib) = crate::index::clipboard::get_clipboard_dib(id) {
                    crate::index::clipboard::write_dib_to_clipboard(&dib);
                }
            }
            SearchItemKind::Emoji { glyph } => {
                if !glyph.is_empty() {
                    copy_text_to_clipboard(&glyph);
                }
            }
            SearchItemKind::SwitchWindow { hwnd } => {
                activate_window(hwnd);
            }
            SearchItemKind::WebSearch { url } => {
                if !url.is_empty() {
                    launch_path(&url);
                }
            }
            SearchItemKind::ShellCommand { command } => {
                if !command.is_empty() {
                    let _ = std::process::Command::new("powershell.exe")
                        .args(["-NoExit", "-Command", &command])
                        .spawn();
                }
            }
            SearchItemKind::AddTodo { title } => {
                bus.emit(ShellEvent::Ui(UiAction::TodoAdd {
                    title,
                    priority: crate::todo::TodoPriority::Normal,
                    due_date: None,
                }));
            }
            SearchItemKind::SystemAction(SystemActionKind::HazelDeckSettings) => {
                bus.emit(ShellEvent::Ui(UiAction::OpenSettings));
            }
            SearchItemKind::SystemAction(SystemActionKind::ScreenshotSelection) => {
                bus.emit(ShellEvent::Ui(UiAction::TakeScreenshotRegion));
            }
            SearchItemKind::SystemAction(SystemActionKind::ScreenshotFull) => {
                bus.emit(ShellEvent::Ui(UiAction::TakeScreenshotFull));
            }
            SearchItemKind::SystemAction(SystemActionKind::ScreenshotToolbar) => {
                bus.emit(ShellEvent::Ui(UiAction::ToggleScreenshotToolbar));
            }
            SearchItemKind::SystemAction(kind) => {
                execute_system_action(kind);
            }
        }
    }
}

unsafe extern "system" fn search_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            if wparam.0 == SEARCH_CARET_TIMER_ID {
                SEARCH_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if st.visible {
                            st.caret_visible = !st.caret_visible;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                });
            } else if wparam.0 == SEARCH_ANIM_TIMER_ID {
                let keep = SEARCH_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.visible {
                            st.anim_running = false;
                            return false;
                        }
                        let dt = st.anim_clock.tick_dt();
                        let moving = st.sel_y.step(dt);
                        if !moving {
                            st.anim_running = false;
                        }
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        moving
                    } else {
                        false
                    }
                });
                if !keep {
                    unsafe {
                        let _ = KillTimer(hwnd, SEARCH_ANIM_TIMER_ID);
                    }
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                SearchSurface::hide();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                SearchSurface::hide();
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                execute_selected_item();
                return LRESULT(0);
            }
            let shift_down =
                unsafe { (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
            let ctrl_down =
                unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };

            if vk == VK_DOWN.0 || vk == VK_UP.0 {
                SEARCH_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.results.is_empty() {
                            if vk == VK_DOWN.0 {
                                st.selected_idx = (st.selected_idx + 1) % st.results.len();
                            } else {
                                st.selected_idx = if st.selected_idx == 0 {
                                    st.results.len() - 1
                                } else {
                                    st.selected_idx - 1
                                };
                            }
                            let target_y = SEARCH_INPUT_H_DIP as f32
                                + (st.selected_idx as f32) * SEARCH_ROW_H_DIP as f32;
                            st.sel_y.set_target(target_y);
                            if !st.anim_running {
                                st.anim_running = true;
                                st.anim_clock.reset();
                                unsafe {
                                    let _ = SetTimer(hwnd, SEARCH_ANIM_TIMER_ID, 16, None);
                                }
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                });
                return LRESULT(0);
            }

            if vk == VK_LEFT.0 || vk == VK_RIGHT.0 || vk == VK_HOME.0 || vk == VK_END.0 {
                SEARCH_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        let len = st.query.chars().count();
                        if !shift_down && st.sel_anchor != st.caret_idx && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
                            let (lo, hi) = selection_range(st);
                            st.caret_idx = if vk == VK_LEFT.0 { lo } else { hi };
                            st.sel_anchor = st.caret_idx;
                        } else {
                            if vk == VK_LEFT.0 {
                                st.caret_idx = st.caret_idx.saturating_sub(1);
                            } else if vk == VK_RIGHT.0 {
                                st.caret_idx = (st.caret_idx + 1).min(len);
                            } else if vk == VK_HOME.0 {
                                st.caret_idx = 0;
                            } else if vk == VK_END.0 {
                                st.caret_idx = len;
                            }
                            if !shift_down {
                                st.sel_anchor = st.caret_idx;
                            }
                        }
                        reset_caret_blink(st, hwnd);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
                return LRESULT(0);
            }

            if vk == VK_DELETE.0 {
                SEARCH_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        let mut changed = false;
                        if delete_selection(st) {
                            changed = true;
                        } else {
                            let len = st.query.chars().count();
                            if st.caret_idx < len {
                                let start_b = char_idx_to_byte(&st.query, st.caret_idx);
                                let end_b = char_idx_to_byte(&st.query, st.caret_idx + 1);
                                st.query.replace_range(start_b..end_b, "");
                                changed = true;
                            }
                        }
                        if changed {
                            emit_query_changed(st, hwnd);
                        }
                    }
                });
                return LRESULT(0);
            }

            if ctrl_down {
                let ch = vk as u8 as char;
                if ch == 'A' {
                    SEARCH_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.sel_anchor = 0;
                            st.caret_idx = st.query.chars().count();
                            reset_caret_blink(st, hwnd);
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    });
                } else if ch == 'C' || ch == 'X' {
                    let copied = SEARCH_STATE.with(|cell| {
                        let mut borrow = cell.borrow_mut();
                        let st = borrow.as_mut()?;
                        let (lo, hi) = selection_range(st);
                        if lo == hi {
                            return None;
                        }
                        let sb = char_idx_to_byte(&st.query, lo);
                        let eb = char_idx_to_byte(&st.query, hi);
                        let text = st.query[sb..eb].to_string();
                        if ch == 'X' {
                            delete_selection(st);
                            emit_query_changed(st, hwnd);
                        }
                        Some(text)
                    });
                    if let Some(t) = copied {
                        copy_text_to_clipboard(&t);
                    }
                } else if ch == 'P' {
                    // Toggle pin on the currently selected Clipboard History item
                    SEARCH_STATE.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            if let Some(item) = st.results.get(st.selected_idx) {
                                let clip_id = match item.kind {
                                    SearchItemKind::Clipboard { id, .. }
                                    | SearchItemKind::ClipboardImage { id, .. }
                                        if id > 0 =>
                                    {
                                        Some(id)
                                    }
                                    _ => None,
                                };
                                if let Some(id) = clip_id {
                                    crate::index::clipboard::toggle_pin_clipboard(id);
                                    emit_query_changed(st, hwnd);
                                }
                            }
                        }
                    });
                } else if ch == 'V' {
                    if let Some(clip) = read_text_from_clipboard() {
                        let clean: String = clip.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            SEARCH_STATE.with(|cell| {
                                if let Some(st) = cell.borrow_mut().as_mut() {
                                    delete_selection(st);
                                    let room = 128usize.saturating_sub(st.query.chars().count());
                                    let ins: String = clean.chars().take(room).collect();
                                    if !ins.is_empty() {
                                        let b = char_idx_to_byte(&st.query, st.caret_idx);
                                        st.query.insert_str(b, &ins);
                                        st.caret_idx += ins.chars().count();
                                        st.sel_anchor = st.caret_idx;
                                        emit_query_changed(st, hwnd);
                                    }
                                }
                            });
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch_u32 = wparam.0 as u32;
            let ctrl_down =
                unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };

            SEARCH_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return;
                };
                if !st.visible {
                    return;
                }

                let mut changed = false;
                if ch_u32 == 127 || (ch_u32 == 8 && ctrl_down) {
                    // Ctrl+Backspace
                    if delete_selection(st) {
                        changed = true;
                    } else if st.caret_idx > 0 {
                        let b = char_idx_to_byte(&st.query, st.caret_idx);
                        let prefix = &st.query[..b];
                        let trimmed = prefix.trim_end();
                        let cut_b = trimmed.rfind(' ').map(|i| i + 1).unwrap_or(0);
                        let new_ci = st.query[..cut_b].chars().count();
                        st.query.replace_range(cut_b..b, "");
                        st.caret_idx = new_ci;
                        st.sel_anchor = new_ci;
                        changed = true;
                    }
                } else if ch_u32 == 8 {
                    // Plain Backspace
                    if delete_selection(st) {
                        changed = true;
                    } else if st.caret_idx > 0 {
                        let end_b = char_idx_to_byte(&st.query, st.caret_idx);
                        let start_b = char_idx_to_byte(&st.query, st.caret_idx - 1);
                        st.query.replace_range(start_b..end_b, "");
                        st.caret_idx -= 1;
                        st.sel_anchor = st.caret_idx;
                        changed = true;
                    }
                } else if ch_u32 == 21 {
                    // Ctrl+U clear
                    if !st.query.is_empty() {
                        st.query.clear();
                        st.caret_idx = 0;
                        st.sel_anchor = 0;
                        changed = true;
                    }
                } else if ch_u32 >= 32 && !ctrl_down {
                    if let Some(c) = char::from_u32(ch_u32) {
                        delete_selection(st);
                        if st.query.chars().count() < 128 {
                            let b = char_idx_to_byte(&st.query, st.caret_idx);
                            st.query.insert(b, c);
                            st.caret_idx += 1;
                            st.sel_anchor = st.caret_idx;
                            changed = true;
                        }
                    }
                }

                if changed {
                    emit_query_changed(st, hwnd);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            SEARCH_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let scale = 96.0 / (st.dpi.max(96) as f32);
                    let x_dip = x_px * scale;
                    let y_dip = y_px * scale;
                    if st.selecting_text {
                        let ci = char_idx_at_x(st, x_dip);
                        if ci != st.caret_idx {
                            st.caret_idx = ci;
                            st.caret_visible = true;
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    } else if y_dip >= SEARCH_INPUT_H_DIP as f32 {
                        let idx =
                            ((y_dip - SEARCH_INPUT_H_DIP as f32) / SEARCH_ROW_H_DIP as f32) as usize;
                        if idx < st.results.len() && idx != st.selected_idx {
                            st.selected_idx = idx;
                            let target_y = SEARCH_INPUT_H_DIP as f32
                                + (st.selected_idx as f32) * SEARCH_ROW_H_DIP as f32;
                            st.sel_y.set_target(target_y);
                            if !st.anim_running {
                                st.anim_running = true;
                                st.anim_clock.reset();
                                unsafe {
                                    let _ = SetTimer(hwnd, SEARCH_ANIM_TIMER_ID, 16, None);
                                }
                            }
                            unsafe {
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            enum ClickRes {
                None,
                ExecuteRow,
                CaptureInput,
            }
            let res = SEARCH_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return ClickRes::None;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x_dip = x_px * scale;
                let y_dip = y_px * scale;
                if y_dip < SEARCH_INPUT_H_DIP as f32 {
                    let now = Instant::now();
                    let is_double = st
                        .last_input_click
                        .map(|t| now.duration_since(t).as_millis() < 400)
                        .unwrap_or(false);
                    st.last_input_click = Some(now);
                    if is_double && !st.query.is_empty() {
                        st.sel_anchor = 0;
                        st.caret_idx = st.query.chars().count();
                        st.selecting_text = false;
                    } else {
                        let ci = char_idx_at_x(st, x_dip);
                        st.caret_idx = ci;
                        st.sel_anchor = ci;
                        st.selecting_text = true;
                    }
                    reset_caret_blink(st, hwnd);
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    return if st.selecting_text {
                        ClickRes::CaptureInput
                    } else {
                        ClickRes::None
                    };
                }
                let idx = ((y_dip - SEARCH_INPUT_H_DIP as f32) / SEARCH_ROW_H_DIP as f32) as usize;
                if idx < st.results.len() {
                    st.selected_idx = idx;
                    return ClickRes::ExecuteRow;
                }
                ClickRes::None
            });
            match res {
                ClickRes::ExecuteRow => execute_selected_item(),
                ClickRes::CaptureInput => unsafe {
                    let _ = SetCapture(hwnd);
                },
                ClickRes::None => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let was_sel = SEARCH_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let s = st.selecting_text;
                    st.selecting_text = false;
                    s
                } else {
                    false
                }
            });
            if was_sel {
                unsafe {
                    let _ = ReleaseCapture();
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_search(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_search(hwnd: HWND) {
    SEARCH_STATE.with(|cell| {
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
        let Some(rt) = st.target.as_ref() else {
            return;
        };

        let w = SEARCH_WIDTH_DIP as f32;
        let h = st.height_dip;
        let tokens = st.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(st.backdrop),
            )));
            paint_glass_frame(rt, w, h, RADIUS_WINDOW, tokens);
            paint_ambient_glow(rt, w, h, 28.0, 26.0, tokens.accent, 0.20, tokens.is_dark);

            let border_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                .ok();
            let text_primary = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let text_secondary = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                .ok();
            let accent_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent), None)
                .ok();
            let track_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None)
                .ok();

            if let Some(ab) = accent_brush.as_ref() {
                draw_search_icon(rt, ab, 26.0, SEARCH_INPUT_H_DIP as f32 * 0.5, 16.0);
            }

            // Input text, selection highlight, and blinking caret
            let input_rect = D2D_RECT_F {
                left: INPUT_LEFT_DIP,
                top: 4.0,
                right: w - INPUT_RIGHT_PAD_DIP,
                bottom: SEARCH_INPUT_H_DIP as f32 - 4.0,
            };
            if st.query.is_empty() {
                if let Some(ts) = text_secondary.as_ref() {
                    let ph: Vec<u16> = "Search apps, files, math, or actions..."
                        .encode_utf16()
                        .collect();
                    rt.DrawText(
                        &ph,
                        &st.input_fmt,
                        &input_rect,
                        ts,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                if st.caret_visible {
                    if let Some(ab) = accent_brush.as_ref() {
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x: INPUT_LEFT_DIP + 1.0,
                                y: 14.0,
                            },
                            D2D_POINT_2F {
                                x: INPUT_LEFT_DIP + 1.0,
                                y: SEARCH_INPUT_H_DIP as f32 - 14.0,
                            },
                            ab,
                            1.8,
                            None,
                        );
                    }
                }
            } else if let Some(layout) = create_query_layout(st) {
                let (sel_lo, sel_hi) = selection_range(st);
                if sel_lo != sel_hi {
                    let x0 = INPUT_LEFT_DIP + x_for_char_idx(&layout, &st.query, sel_lo);
                    let x1 = INPUT_LEFT_DIP + x_for_char_idx(&layout, &st.query, sel_hi);
                    if let Ok(sb) = rt.CreateSolidColorBrush(
                        &to_d2d_color(tokens.accent.with_alpha(0.38)),
                        None,
                    ) {
                        let sel_rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x0.min(x1),
                                top: 13.0,
                                right: x0.max(x1).min(w - INPUT_RIGHT_PAD_DIP),
                                bottom: SEARCH_INPUT_H_DIP as f32 - 13.0,
                            },
                            radiusX: 4.0,
                            radiusY: 4.0,
                        };
                        rt.FillRoundedRectangle(&sel_rr, &sb);
                    }
                }
                if let Some(tp) = text_primary.as_ref() {
                    rt.DrawTextLayout(
                        D2D_POINT_2F {
                            x: INPUT_LEFT_DIP,
                            y: 4.0,
                        },
                        &layout,
                        tp,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                if st.caret_visible {
                    let cx = (INPUT_LEFT_DIP + x_for_char_idx(&layout, &st.query, st.caret_idx))
                        .min(w - INPUT_RIGHT_PAD_DIP);
                    if let Some(ab) = accent_brush.as_ref() {
                        rt.DrawLine(
                            D2D_POINT_2F { x: cx, y: 14.0 },
                            D2D_POINT_2F {
                                x: cx,
                                y: SEARCH_INPUT_H_DIP as f32 - 14.0,
                            },
                            ab,
                            1.8,
                            None,
                        );
                    }
                }
            }

            // Divider & Results list
            if !st.results.is_empty() {
                if let Some(bb) = border_brush.as_ref() {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: 12.0,
                            y: SEARCH_INPUT_H_DIP as f32,
                        },
                        D2D_POINT_2F {
                            x: w - 12.0,
                            y: SEARCH_INPUT_H_DIP as f32,
                        },
                        bb,
                        1.0,
                        None,
                    );
                }

                // Smooth spring-gliding selection highlight pill behind active row
                let sel_top = st.sel_y.value;
                let sel_bot = sel_top + SEARCH_ROW_H_DIP as f32;
                let sel_rect = D2D_RECT_F {
                    left: 8.0,
                    top: sel_top + 3.0,
                    right: w - 8.0,
                    bottom: sel_bot - 3.0,
                };
                paint_badge_pill(
                    rt,
                    sel_rect,
                    9.0,
                    tokens.accent_soft,
                    Some(tokens.accent.with_alpha(0.32)),
                );
                if let Some(ab) = accent_brush.as_ref() {
                    let bar = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 11.0,
                            top: sel_top + 12.0,
                            right: 14.0,
                            bottom: sel_bot - 12.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&bar, ab);
                }

                for (idx, item) in st.results.iter().enumerate() {
                    let row_top = SEARCH_INPUT_H_DIP as f32 + (idx as f32) * SEARCH_ROW_H_DIP as f32;
                    let row_bottom = row_top + SEARCH_ROW_H_DIP as f32;
                    let selected = idx == st.selected_idx;

                    // Real app/file icon or crisp native Fluent glyph
                    let icon_rect = D2D_RECT_F {
                        left: 24.0,
                        top: row_top + 10.0,
                        right: 54.0,
                        bottom: row_top + 40.0,
                    };
                    let mut drew_bitmap = false;
                    if let Some(key) = search_item_icon_key(item) {
                        if !st.bitmaps.contains_key(&key) {
                            if let Some(data) = st.icons_bgra.get(&key) {
                                let props = D2D1_BITMAP_PROPERTIES {
                                    pixelFormat: D2D1_PIXEL_FORMAT {
                                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                                    },
                                    dpiX: 96.0,
                                    dpiY: 96.0,
                                };
                                if let Ok(bmp) = rt.CreateBitmap(
                                    D2D_SIZE_U {
                                        width: data.width,
                                        height: data.height,
                                    },
                                    Some(data.bgra.as_ptr() as *const _),
                                    data.width * 4,
                                    &props,
                                ) {
                                    st.bitmaps.insert(key.clone(), bmp);
                                }
                            }
                        }
                        if let Some(bmp) = st.bitmaps.get(&key) {
                            rt.DrawBitmap(
                                bmp,
                                Some(&icon_rect),
                                1.0,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                            drew_bitmap = true;
                        }
                    }

                    if !drew_bitmap {
                        let glyph = match item.kind {
                            SearchItemKind::App => '\u{E737}',
                            SearchItemKind::File => '\u{E8A5}',
                            SearchItemKind::Math { .. } => '\u{E8EF}',
                            SearchItemKind::SystemAction(_) => '\u{E713}',
                            SearchItemKind::Clipboard { .. } => '\u{E77F}',
                            SearchItemKind::ClipboardImage { .. } => '\u{EB9F}',
                            SearchItemKind::Emoji { .. } => '\u{E76E}',
                            SearchItemKind::SwitchWindow { .. } => '\u{E737}',
                            SearchItemKind::WebSearch { .. } => '\u{E774}',
                            SearchItemKind::ShellCommand { .. } => '\u{E756}',
                            SearchItemKind::AddTodo { .. } => '\u{E73A}',
                        };
                        paint_badge_pill(
                            rt,
                            icon_rect,
                            8.0,
                            if selected {
                                tokens.card_bg_elevated
                            } else {
                                tokens.card_bg
                            },
                            Some(tokens.card_border),
                        );
                        let glyph_brush = if selected {
                            accent_brush.as_ref()
                        } else {
                            text_secondary.as_ref()
                        };
                        if let Some(gb) = glyph_brush {
                            draw_fluent_glyph(rt, &st.icon_fmt, gb, glyph, icon_rect);
                        }
                    }

                    // Trailing action / category pill badge (Raycast-style)
                    let badge_label = if selected {
                        match item.kind {
                            SearchItemKind::App | SearchItemKind::File | SearchItemKind::WebSearch { .. } => "↵ Open",
                            SearchItemKind::Math { .. }
                            | SearchItemKind::Clipboard { .. }
                            | SearchItemKind::ClipboardImage { .. }
                            | SearchItemKind::Emoji { .. } => "↵ Copy",
                            SearchItemKind::SwitchWindow { .. } => "↵ Focus",
                            SearchItemKind::SystemAction(_) | SearchItemKind::ShellCommand { .. } => "↵ Run",
                            SearchItemKind::AddTodo { .. } => "↵ Add",
                        }
                    } else {
                        match item.kind {
                            SearchItemKind::App => "App",
                            SearchItemKind::File => "File",
                            SearchItemKind::Math { .. } => "Calc",
                            SearchItemKind::SystemAction(_) => "Action",
                            SearchItemKind::Clipboard { .. } => "Clip",
                            SearchItemKind::ClipboardImage { .. } => "Image",
                            SearchItemKind::Emoji { .. } => "Emoji",
                            SearchItemKind::SwitchWindow { .. } => "Window",
                            SearchItemKind::WebSearch { .. } => "Web",
                            SearchItemKind::ShellCommand { .. } => "Shell",
                            SearchItemKind::AddTodo { .. } => "To-Do",
                        }
                    };
                    let badge_w = if selected { 62.0 } else { 48.0 };
                    let badge_rect = D2D_RECT_F {
                        left: w - 18.0 - badge_w,
                        top: row_top + 14.0,
                        right: w - 18.0,
                        bottom: row_bottom - 14.0,
                    };
                    paint_badge_pill(
                        rt,
                        badge_rect,
                        6.0,
                        if selected {
                            tokens.accent.with_alpha(0.24)
                        } else {
                            tokens.kbd_bg
                        },
                        Some(if selected {
                            tokens.accent.with_alpha(0.55)
                        } else {
                            tokens.kbd_border
                        }),
                    );
                    let badge_text_brush = if selected {
                        text_primary.as_ref()
                    } else {
                        text_secondary.as_ref()
                    };
                    if let Some(btb) = badge_text_brush {
                        let b_u16: Vec<u16> = badge_label.encode_utf16().collect();
                        rt.DrawText(
                            &b_u16,
                            &st.badge_fmt,
                            &badge_rect,
                            btb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }

                    // Title + subtitle
                    let text_right = badge_rect.left - 12.0;
                    if let Some(tp) = text_primary.as_ref() {
                        let title_w: Vec<u16> = item.title.encode_utf16().collect();
                        let title_rect = D2D_RECT_F {
                            left: 66.0,
                            top: row_top + 6.0,
                            right: text_right,
                            bottom: row_top + 26.0,
                        };
                        rt.DrawText(
                            &title_w,
                            &st.title_fmt,
                            &title_rect,
                            tp,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    if let Some(ts) = text_secondary.as_ref() {
                        let sub_w: Vec<u16> = item.subtitle.encode_utf16().collect();
                        let sub_rect = D2D_RECT_F {
                            left: 66.0,
                            top: row_top + 26.0,
                            right: text_right,
                            bottom: row_bottom - 5.0,
                        };
                        rt.DrawText(
                            &sub_w,
                            &st.sub_fmt,
                            &sub_rect,
                            ts,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }

                // Sleek Raycast-style keyboard hint footer bar
                let footer_top = h - SEARCH_FOOTER_H_DIP as f32;
                if let Some(bb) = border_brush.as_ref() {
                    rt.DrawLine(
                        D2D_POINT_2F { x: 12.0, y: footer_top },
                        D2D_POINT_2F { x: w - 12.0, y: footer_top },
                        bb,
                        0.8,
                        None,
                    );
                }
                if let Some(ts) = text_secondary.as_ref() {
                    let hint: Vec<u16> = "↑↓ Navigate   ·   ↵ Open   ·   Esc Close"
                        .encode_utf16()
                        .collect();
                    let hint_rect = D2D_RECT_F {
                        left: 16.0,
                        top: footer_top,
                        right: w - 16.0,
                        bottom: h,
                    };
                    rt.DrawText(
                        &hint,
                        &st.sub_fmt,
                        &hint_rect,
                        ts,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                let _ = track_brush.as_ref();
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Search D2D target lost; recreating immediately");
                    st.target = None;
                    st.bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

fn search_item_icon_key(item: &SearchItem) -> Option<String> {
    match item.kind {
        SearchItemKind::App | SearchItemKind::File => {
            if item.target_path.is_empty() || item.target_path.starts_with("steam://") {
                return None;
            }
            let key = Path::new(&item.target_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|| item.target_path.to_ascii_lowercase());
            Some(key)
        }
        _ => None,
    }
}

fn pull_icons_for_results(st: &mut SearchState, state: &ShellState) -> (bool, Vec<String>) {
    let bucket = dpi_to_bucket(st.dpi);
    let primary_bucket = state
        .monitors
        .iter()
        .find(|m| m.is_primary)
        .map(|m| dpi_to_bucket(m.dpi))
        .unwrap_or(bucket);

    let mut updated = false;
    let mut missing = Vec::new();
    for item in &st.results {
        if let Some(key) = search_item_icon_key(item) {
            if st.icons_bgra.contains_key(&key) {
                continue;
            }
            if let Some(icon) = state
                .icons
                .get(&key, bucket)
                .or_else(|| state.icons.get(&key, primary_bucket))
            {
                st.icons_bgra.insert(key.clone(), icon.clone());
                st.bitmaps.remove(&key);
                updated = true;
            } else {
                missing.push(item.target_path.clone());
            }
        }
    }
    (updated, missing)
}

fn selection_range(st: &SearchState) -> (usize, usize) {
    let len = st.query.chars().count();
    let a = st.sel_anchor.min(len);
    let b = st.caret_idx.min(len);
    if a <= b { (a, b) } else { (b, a) }
}

fn delete_selection(st: &mut SearchState) -> bool {
    let (lo, hi) = selection_range(st);
    if lo == hi {
        return false;
    }
    let sb = char_idx_to_byte(&st.query, lo);
    let eb = char_idx_to_byte(&st.query, hi);
    st.query.replace_range(sb..eb, "");
    st.caret_idx = lo;
    st.sel_anchor = lo;
    true
}

fn char_idx_to_byte(s: &str, ci: usize) -> usize {
    s.char_indices().nth(ci).map(|(b, _)| b).unwrap_or(s.len())
}

fn char_idx_to_utf16(s: &str, ci: usize) -> u32 {
    s.chars().take(ci).map(|c| c.len_utf16() as u32).sum()
}

fn utf16_to_char_idx(s: &str, u16_pos: u32) -> usize {
    let mut acc = 0u32;
    for (ci, c) in s.chars().enumerate() {
        if acc >= u16_pos {
            return ci;
        }
        acc += c.len_utf16() as u32;
    }
    s.chars().count()
}

fn reset_caret_blink(st: &mut SearchState, hwnd: HWND) {
    st.caret_visible = true;
    unsafe {
        let _ = SetTimer(hwnd, SEARCH_CARET_TIMER_ID, 530, None);
    }
}

fn emit_query_changed(st: &mut SearchState, hwnd: HWND) {
    st.query_seq += 1;
    let text = st.query.clone();
    let qid = st.query_seq;
    reset_caret_blink(st, hwnd);
    st.bus.emit(ShellEvent::Ui(UiAction::SearchQueryChanged {
        query_id: qid,
        text,
    }));
    unsafe {
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn create_query_layout(st: &SearchState) -> Option<IDWriteTextLayout> {
    let wide: Vec<u16> = st.query.encode_utf16().collect();
    let max_w = (SEARCH_WIDTH_DIP as f32 - INPUT_LEFT_DIP - INPUT_RIGHT_PAD_DIP).max(100.0);
    let max_h = (SEARCH_INPUT_H_DIP as f32 - 8.0).max(20.0);
    unsafe {
        st.d2d
            .dwrite_factory
            .CreateTextLayout(&wide, &st.input_fmt, max_w, max_h)
            .ok()
    }
}

fn x_for_char_idx(layout: &IDWriteTextLayout, query: &str, ci: usize) -> f32 {
    let pos = char_idx_to_utf16(query, ci);
    let mut px = 0.0f32;
    let mut py = 0.0f32;
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    if unsafe { layout.HitTestTextPosition(pos, false, &mut px, &mut py, &mut metrics) }.is_ok() {
        px
    } else {
        0.0
    }
}

fn char_idx_at_x(st: &SearchState, x_dip: f32) -> usize {
    if st.query.is_empty() {
        return 0;
    }
    let Some(layout) = create_query_layout(st) else {
        return st.query.chars().count();
    };
    let rel_x = (x_dip - INPUT_LEFT_DIP).max(0.0);
    let mut is_trailing = BOOL::from(false);
    let mut is_inside = BOOL::from(false);
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    if unsafe {
        layout.HitTestPoint(rel_x, 18.0, &mut is_trailing, &mut is_inside, &mut metrics)
    }
    .is_ok()
    {
        let u16_pos = metrics.textPosition + if is_trailing.as_bool() { metrics.length } else { 0 };
        utf16_to_char_idx(&st.query, u16_pos)
    } else {
        st.query.chars().count()
    }
}
