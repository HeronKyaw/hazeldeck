pub mod capture;
pub mod markup;
pub mod record;

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use tracing::{info, warn};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_ESCAPE, VK_RETURN,
    VK_SPACE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_CROSS, IDC_HAND,
    KillTimer, LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetTimer,
    SetWindowDisplayAffinity, SetWindowPos, ShowWindow, WDA_EXCLUDEFROMCAPTURE, WM_ERASEBKGND,
    WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR,
    WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, ScreenshotConfig, ScreenshotFormat};
use crate::platform::dpi::{dip_to_px, px_to_dip};
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::platform::win_events::launch_path;
use crate::state::ShellState;

use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::theme::{
    ColorRgba, FluentTokens, RADIUS_CONTROL, RADIUS_WINDOW, apply_dwm_surface_style,
    paint_glass_frame,
};
use capture::{
    CapturableWindow, CapturedImage, apply_macos_window_shadow, build_screenshot_path,
    capture_screen_rect, copy_image_to_clipboard, crop_captured_image,
    enumerate_capturable_windows, open_folder_in_explorer, resolve_save_dir, reveal_in_explorer,
    save_captured_image, virtual_screen_rect,
};
use record::ScreenRecorder;

const WM_MOUSELEAVE: u32 = 0x02A3;
const THUMB_TIMER_ID: usize = 81;
const TOOLBAR_DELAY_TIMER_ID: usize = 82;
const TOOLBAR_ANIM_TIMER_ID: usize = 83;
const THUMB_ANIM_TIMER_ID: usize = 84;
const REC_TICK_TIMER_ID: usize = 85;
const OVERLAY_ANIM_TIMER_ID: usize = 86;

const THUMB_W_DIP: f32 = 256.0;
const THUMB_H_DIP: f32 = 166.0;
const THUMB_MARGIN_DIP: f32 = 18.0;

const TOOLBAR_W_DIP: f32 = 576.0;
const TOOLBAR_H_DIP: f32 = 66.0;

const REC_PILL_W_DIP: f32 = 248.0;
const REC_PILL_H_DIP: f32 = 44.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayMode {
    Region,
    Window,
    RecordRegion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelayedAction {
    FullScreen,
    Region,
    Window,
    RecordScreen,
    RecordRegion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarBtn {
    EntireScreen,
    Window,
    Selection,
    RecordScreen,
    RecordArea,
    TimerCycle,
    ToggleCursor,
    ToggleShadow,
    ToggleClipboard,
    OpenFolder,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThumbAction {
    Copy,
    Markup,
    Reveal,
    Delete,
    ConfirmDeleteYes,
    ConfirmDeleteCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecPillHit {
    Stop,
    OpenFolder,
    Play,
    Close,
}

struct OverlayState {
    hwnd: HWND,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    bar_icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    bg_bitmap: Option<ID2D1Bitmap>,
    virtual_rect: RECT,
    snapshot: CapturedImage,
    windows: Vec<CapturableWindow>,
    mode: OverlayMode,
    dragging: bool,
    start_px: (i32, i32),
    cur_px: (i32, i32),
    hovered_window_idx: Option<usize>,
    win_highlight_rect: Option<D2D_RECT_F>,
    hovered_bar_btn: Option<ToolbarBtn>,
    bar_weights: [f32; 9],
    enter_t: f32,
    bar_hits: Vec<(D2D_RECT_F, ToolbarBtn)>,
    tokens: FluentTokens,
    config: ScreenshotConfig,
    topbar_height_dip: u32,
    active_monitor: MonitorInfo,
    backdrop: BackdropMode,
}

struct ToolbarState {
    hwnd: HWND,
    d2d: D2dContext,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    dpi: u32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    config: ScreenshotConfig,
    topbar_height_dip: u32,
    monitor: MonitorInfo,
    visible: bool,
    delay_secs: u8,
    countdown_remaining: u8,
    pending_action: Option<DelayedAction>,
    hovered_btn: Option<ToolbarBtn>,
    btn_weights: [f32; 11],
    enter_t: f32,
    target_left_px: i32,
    target_top_px: i32,
    hits: Vec<(D2D_RECT_F, ToolbarBtn)>,
}

struct ThumbState {
    hwnd: HWND,
    d2d: D2dContext,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    bitmap: Option<ID2D1Bitmap>,
    dpi: u32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    monitor: MonitorInfo,
    image: Option<CapturedImage>,
    saved_path: Option<PathBuf>,
    save_dir: PathBuf,
    format: ScreenshotFormat,
    visible: bool,
    hovered: bool,
    tracking_mouse: bool,
    hovered_action: Option<ThumbAction>,
    action_weights: [f32; 4],
    enter_t: f32,
    flash_alpha: f32,
    target_left_px: i32,
    target_top_px: i32,
    confirm_delete: bool,
    action_hits: Vec<(D2D_RECT_F, ThumbAction)>,
    shown_at: Instant,
    timeout_ms: u32,
    copied_flash: bool,
}

struct RecordingPillState {
    hwnd: HWND,
    d2d: D2dContext,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    dpi: u32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    topbar_height_dip: u32,
    monitor: MonitorInfo,
    recorder: Option<ScreenRecorder>,
    finished_path: Option<PathBuf>,
    finished_at: Option<Instant>,
    pulse_phase: f32,
    enter_t: f32,
    target_left_px: i32,
    target_top_px: i32,
    hovered_hit: Option<RecPillHit>,
    hits: Vec<(D2D_RECT_F, RecPillHit)>,
    visible: bool,
}

thread_local! {
    static OVERLAY_STATE: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    static TOOLBAR_STATE: RefCell<Option<ToolbarState>> = const { RefCell::new(None) };
    static THUMB_STATE: RefCell<Option<ThumbState>> = const { RefCell::new(None) };
    static REC_STATE: RefCell<Option<RecordingPillState>> = const { RefCell::new(None) };
}

/// Manages macOS-style screenshot & screen recording (Ctrl+Shift+3 / 4 / 5), floating toolbar,
/// bottom-right preview thumbnail, live recording pill, and lazy Quick Markup editor.
pub struct ScreenshotSurface {
    d2d: D2dContext,
}

impl ScreenshotSurface {
    pub fn init(d2d: D2dContext, state: &ShellState) -> windows::core::Result<Self> {
        let label_fmt = d2d.create_text_format_weighted(10.5, true)?;
        let icon_fmt = d2d.create_icon_format(16.0)?;
        unsafe {
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let monitor = resolve_active_monitor(
            &state.monitors,
            state.config.monitors.active_overlay_target,
        )
        .cloned()
        .or_else(|| state.monitors.first().cloned())
        .unwrap_or_else(fallback_monitor);

        // Create hidden toolbar window (reused on demand, 0% idle CPU)
        let toolbar_hwnd = create_tool_window(w!("HazelDeck_ScreenshotToolbar"), toolbar_wndproc)?;
        let tb_state = ToolbarState {
            hwnd: toolbar_hwnd,
            d2d: d2d.clone(),
            label_fmt: label_fmt.clone(),
            icon_fmt: icon_fmt.clone(),
            target: None,
            dpi: monitor.dpi.max(96),
            tokens: state.tokens,
            backdrop: state.config.general.backdrop,
            config: state.config.screenshot.clone(),
            topbar_height_dip: state.config.monitors.topbar_height_dip,
            monitor: monitor.clone(),
            visible: false,
            delay_secs: 0,
            countdown_remaining: 0,
            pending_action: None,
            hovered_btn: None,
            btn_weights: [0.0; 11],
            enter_t: 1.0,
            target_left_px: 0,
            target_top_px: 0,
            hits: Vec::new(),
        };
        TOOLBAR_STATE.with(|cell| *cell.borrow_mut() = Some(tb_state));

        // Create hidden bottom-right thumbnail preview window
        let thumb_hwnd = create_tool_window(w!("HazelDeck_ScreenshotThumb"), thumb_wndproc)?;
        let th_state = ThumbState {
            hwnd: thumb_hwnd,
            d2d: d2d.clone(),
            label_fmt: label_fmt.clone(),
            icon_fmt: icon_fmt.clone(),
            target: None,
            bitmap: None,
            dpi: monitor.dpi.max(96),
            tokens: state.tokens,
            backdrop: state.config.general.backdrop,
            monitor: monitor.clone(),
            image: None,
            saved_path: None,
            save_dir: resolve_save_dir(&state.config.screenshot.save_dir),
            format: state.config.screenshot.format,
            visible: false,
            hovered: false,
            tracking_mouse: false,
            hovered_action: None,
            action_weights: [0.0; 4],
            enter_t: 1.0,
            flash_alpha: 0.0,
            target_left_px: 0,
            target_top_px: 0,
            confirm_delete: false,
            action_hits: Vec::new(),
            shown_at: Instant::now(),
            timeout_ms: state.config.screenshot.thumbnail_timeout_ms,
            copied_flash: false,
        };
        THUMB_STATE.with(|cell| *cell.borrow_mut() = Some(th_state));

        // Create hidden floating Recording Pill window (excluded from screen capture!)
        let rec_hwnd = create_tool_window(w!("HazelDeck_ScreenRecorderPill"), rec_pill_wndproc)?;
        unsafe {
            let _ = SetWindowDisplayAffinity(rec_hwnd, WDA_EXCLUDEFROMCAPTURE);
        }
        let rec_state = RecordingPillState {
            hwnd: rec_hwnd,
            d2d: d2d.clone(),
            label_fmt,
            icon_fmt,
            target: None,
            dpi: monitor.dpi.max(96),
            tokens: state.tokens,
            backdrop: state.config.general.backdrop,
            topbar_height_dip: state.config.monitors.topbar_height_dip,
            monitor,
            recorder: None,
            finished_path: None,
            finished_at: None,
            pulse_phase: 0.0,
            enter_t: 1.0,
            target_left_px: 0,
            target_top_px: 0,
            hovered_hit: None,
            hits: Vec::new(),
            visible: false,
        };
        REC_STATE.with(|cell| *cell.borrow_mut() = Some(rec_state));

        Ok(Self { d2d })
    }

    pub fn sync_config(&self, state: &ShellState) {
        TOOLBAR_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.tokens = state.tokens;
                s.backdrop = state.config.general.backdrop;
                s.config = state.config.screenshot.clone();
                s.topbar_height_dip = state.config.monitors.topbar_height_dip;
            }
        });
        THUMB_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.tokens = state.tokens;
                s.backdrop = state.config.general.backdrop;
                s.format = state.config.screenshot.format;
                s.save_dir = resolve_save_dir(&state.config.screenshot.save_dir);
                s.timeout_ms = state.config.screenshot.thumbnail_timeout_ms;
            }
        });
        REC_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.tokens = state.tokens;
                s.backdrop = state.config.general.backdrop;
                s.topbar_height_dip = state.config.monitors.topbar_height_dip;
            }
        });
    }

    /// `Ctrl+Shift+3`: Instant full-screen capture of the active monitor.
    pub fn capture_full_screen(&self, state: &ShellState) {
        if !state.config.screenshot.enabled {
            return;
        }
        hide_toolbar();
        hide_thumbnail();
        let monitor = resolve_active_monitor(
            &state.monitors,
            state.config.monitors.active_overlay_target,
        )
        .cloned()
        .or_else(|| state.monitors.first().cloned())
        .unwrap_or_else(fallback_monitor);

        let b = monitor.bounds;
        if let Some(img) = capture_screen_rect(
            b.left,
            b.top,
            b.width(),
            b.height(),
            state.config.screenshot.include_cursor,
        ) {
            finalize_capture(
                img,
                &state.config.screenshot,
                &monitor,
                state.tokens,
                state.config.general.backdrop,
            );
        }
    }

    /// `Ctrl+Shift+4`: Interactive region/window capture overlay (with live mode-switcher pill).
    pub fn start_region_capture(&self, state: &ShellState) {
        if !state.config.screenshot.enabled {
            return;
        }
        hide_toolbar();
        let monitor = resolve_active_monitor(
            &state.monitors,
            state.config.monitors.active_overlay_target,
        )
        .cloned()
        .or_else(|| state.monitors.first().cloned())
        .unwrap_or_else(fallback_monitor);

        start_capture_overlay(
            self.d2d.clone(),
            OverlayMode::Region,
            state.config.screenshot.clone(),
            state.config.monitors.topbar_height_dip,
            monitor,
            state.tokens,
            state.config.general.backdrop,
        );
    }

    /// `Ctrl+Shift+5`: Toggle the floating macOS-style Screenshot & Recording Toolbar.
    /// If a screen recording is currently active, pressing `Ctrl+Shift+5` stops it immediately.
    pub fn toggle_toolbar(&self, state: &ShellState) {
        if !state.config.screenshot.enabled {
            return;
        }
        if is_recording_active() {
            stop_active_recording();
            return;
        }
        let monitor = resolve_active_monitor(
            &state.monitors,
            state.config.monitors.active_overlay_target,
        )
        .cloned()
        .or_else(|| state.monitors.first().cloned())
        .unwrap_or_else(fallback_monitor);

        TOOLBAR_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(s) = borrow.as_mut() else {
                return;
            };
            if s.visible {
                s.visible = false;
                s.pending_action = None;
                s.countdown_remaining = 0;
                unsafe {
                    let _ = KillTimer(s.hwnd, TOOLBAR_DELAY_TIMER_ID);
                    let _ = KillTimer(s.hwnd, TOOLBAR_ANIM_TIMER_ID);
                    let _ = ShowWindow(s.hwnd, SW_HIDE);
                }
                return;
            }
            s.monitor = monitor.clone();
            s.dpi = monitor.dpi.max(96);
            s.tokens = state.tokens;
            s.backdrop = state.config.general.backdrop;
            s.config = state.config.screenshot.clone();
            s.topbar_height_dip = state.config.monitors.topbar_height_dip;
            s.visible = true;
            s.pending_action = None;
            s.countdown_remaining = 0;
            s.hovered_btn = None;
            s.btn_weights = [0.0; 11];
            s.enter_t = 0.0;

            let w_px = dip_to_px(TOOLBAR_W_DIP as i32, s.dpi);
            let h_px = dip_to_px(TOOLBAR_H_DIP as i32, s.dpi);
            let left_px = monitor.work_area.left + (monitor.work_area.width() - w_px) / 2;
            let top_px = monitor.work_area.bottom - h_px - dip_to_px(28, s.dpi);
            s.target_left_px = left_px;
            s.target_top_px = top_px;
            let start_top_px = top_px + dip_to_px(28, s.dpi);

            apply_dwm_surface_style(s.hwnd, s.tokens.is_dark, s.backdrop);
            s.target = s
                .d2d
                .create_hwnd_target(s.hwnd, w_px as u32, h_px as u32, s.dpi)
                .ok();
            unsafe {
                let _ = SetWindowPos(
                    s.hwnd,
                    HWND_TOPMOST,
                    left_px,
                    start_top_px,
                    w_px,
                    h_px,
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(s.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(s.hwnd);
                let _ = SetTimer(s.hwnd, TOOLBAR_ANIM_TIMER_ID, 16, None);
                let _ = InvalidateRect(s.hwnd, None, false);
            }
        });
    }
}

impl Drop for ScreenshotSurface {
    fn drop(&mut self) {
        close_overlay();
        markup::close_markup_editor();
        REC_STATE.with(|cell| {
            if let Some(mut s) = cell.borrow_mut().take() {
                if let Some(rec) = s.recorder.take() {
                    let _ = rec.stop();
                }
                unsafe {
                    let _ = DestroyWindow(s.hwnd);
                }
            }
        });
        TOOLBAR_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(s.hwnd);
                }
            }
        });
        THUMB_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(s.hwnd);
                }
            }
        });
    }
}

fn fallback_monitor() -> MonitorInfo {
    let vr = virtual_screen_rect();
    let rect = crate::platform::monitors::MonitorRect {
        left: vr.left,
        top: vr.top,
        right: vr.right,
        bottom: vr.bottom,
    };
    MonitorInfo {
        hmonitor: 0,
        id: "PRIMARY".to_string(),
        gdi_name: "\\\\.\\DISPLAY1".to_string(),
        is_primary: true,
        dpi: 96,
        bounds: rect,
        work_area: rect,
    }
}

fn create_tool_window(
    class_name: windows::core::PCWSTR,
    wndproc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> windows::core::Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class_name,
            w!("HazelDeck Screenshot"),
            WS_POPUP,
            0,
            0,
            10,
            10,
            HWND::default(),
            None,
            hinstance,
            None,
        )
    }
}

fn hide_toolbar() {
    TOOLBAR_STATE.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            s.visible = false;
            s.pending_action = None;
            s.countdown_remaining = 0;
            unsafe {
                let _ = KillTimer(s.hwnd, TOOLBAR_DELAY_TIMER_ID);
                let _ = KillTimer(s.hwnd, TOOLBAR_ANIM_TIMER_ID);
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
        }
    });
}

fn hide_thumbnail() {
    THUMB_STATE.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            s.visible = false;
            s.confirm_delete = false;
            unsafe {
                let _ = KillTimer(s.hwnd, THUMB_TIMER_ID);
                let _ = KillTimer(s.hwnd, THUMB_ANIM_TIMER_ID);
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
        }
    });
}

fn close_overlay() {
    let hwnd = OVERLAY_STATE.with(|cell| cell.borrow_mut().take().map(|s| s.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = KillTimer(h, OVERLAY_ANIM_TIMER_ID);
            let _ = ReleaseCapture();
            let _ = DestroyWindow(h);
        }
    }
}

fn is_recording_active() -> bool {
    REC_STATE.with(|cell| {
        cell.borrow()
            .as_ref()
            .map_or(false, |s| s.recorder.is_some())
    })
}

fn start_screen_recording(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
    cfg: &ScreenshotConfig,
    topbar_height_dip: u32,
    monitor: &MonitorInfo,
    tokens: FluentTokens,
    backdrop: BackdropMode,
) {
    hide_toolbar();
    hide_thumbnail();
    close_overlay();

    let save_dir = resolve_save_dir(&cfg.save_dir);
    let recorder = match ScreenRecorder::start(
        left,
        top,
        width,
        height,
        cfg.include_cursor,
        cfg.record_system_audio,
        save_dir,
    ) {
        Ok(r) => r,
        Err(err) => {
            warn!(error = %err, "failed to start screen recording");
            return;
        }
    };

    REC_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(s) = borrow.as_mut() else {
            return;
        };
        if let Some(prev) = s.recorder.take() {
            let _ = prev.stop();
        }
        s.monitor = monitor.clone();
        s.dpi = monitor.dpi.max(96);
        s.tokens = tokens;
        s.backdrop = backdrop;
        s.topbar_height_dip = topbar_height_dip;
        s.recorder = Some(recorder);
        s.finished_path = None;
        s.finished_at = None;
        s.pulse_phase = 0.0;
        s.enter_t = 0.0;
        s.hovered_hit = None;
        s.visible = true;

        let w_px = dip_to_px(REC_PILL_W_DIP as i32, s.dpi);
        let h_px = dip_to_px(REC_PILL_H_DIP as i32, s.dpi);
        let left_px = monitor.bounds.left + (monitor.bounds.width() - w_px) / 2;
        // Always clear the Top Bar cleanly so the Recording Pill is never tucked behind it!
        let min_top_below_bar = monitor.bounds.top + dip_to_px(topbar_height_dip as i32 + 16, s.dpi);
        let top_px = min_top_below_bar.max(monitor.work_area.top + dip_to_px(16, s.dpi));
        s.target_left_px = left_px;
        s.target_top_px = top_px;
        let start_top_px = top_px - dip_to_px(22, s.dpi);

        apply_dwm_surface_style(s.hwnd, s.tokens.is_dark, s.backdrop);
        s.target = s
            .d2d
            .create_hwnd_target(s.hwnd, w_px as u32, h_px as u32, s.dpi)
            .ok();

        unsafe {
            let _ = SetWindowDisplayAffinity(s.hwnd, WDA_EXCLUDEFROMCAPTURE);
            let _ = SetWindowPos(
                s.hwnd,
                HWND_TOPMOST,
                left_px,
                start_top_px,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(s.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(s.hwnd, REC_TICK_TIMER_ID, 33, None);
            let _ = InvalidateRect(s.hwnd, None, false);
        }
    });
}

fn stop_active_recording() {
    let rec_opt = REC_STATE.with(|cell| {
        cell.borrow_mut()
            .as_mut()
            .and_then(|s| s.recorder.take())
    });
    if let Some(rec) = rec_opt {
        let finished = rec.stop().ok();
        REC_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.finished_path = finished;
                s.finished_at = Some(Instant::now());
                s.hovered_hit = None;
                unsafe {
                    let _ = InvalidateRect(s.hwnd, None, false);
                }
            }
        });
    }
}

fn hide_rec_pill() {
    REC_STATE.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            s.visible = false;
            s.finished_path = None;
            s.finished_at = None;
            unsafe {
                let _ = KillTimer(s.hwnd, REC_TICK_TIMER_ID);
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
        }
    });
}

fn start_capture_overlay(
    d2d: D2dContext,
    initial_mode: OverlayMode,
    config: ScreenshotConfig,
    topbar_height_dip: u32,
    active_monitor: MonitorInfo,
    tokens: FluentTokens,
    backdrop: BackdropMode,
) {
    close_overlay();
    hide_toolbar();
    hide_thumbnail();

    let vr = virtual_screen_rect();
    let vw = (vr.right - vr.left).max(1);
    let vh = (vr.bottom - vr.top).max(1);

    let Some(snapshot) = capture_screen_rect(vr.left, vr.top, vw, vh, config.include_cursor) else {
        warn!("failed to capture virtual desktop snapshot for selection overlay");
        return;
    };

    let exclude: Vec<isize> = Vec::new();
    let windows = enumerate_capturable_windows(&exclude);

    let label_fmt = match d2d.create_text_format_weighted(11.0, true) {
        Ok(f) => f,
        Err(_) => return,
    };
    let icon_fmt = match d2d.create_icon_format(24.0) {
        Ok(f) => f,
        Err(_) => return,
    };
    let bar_icon_fmt = match d2d.create_icon_format(16.0) {
        Ok(f) => f,
        Err(_) => return,
    };
    unsafe {
        let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    let hwnd = match unsafe {
        let hinstance = GetModuleHandleW(None).ok();
        let class_name = w!("HazelDeck_ScreenshotOverlay");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overlay_wndproc),
            hInstance: hinstance.unwrap_or_default().into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            class_name,
            w!("HazelDeck Capture"),
            WS_POPUP,
            vr.left,
            vr.top,
            vw,
            vh,
            HWND::default(),
            None,
            hinstance.unwrap_or_default(),
            None,
        )
    } {
        Ok(h) => h,
        Err(err) => {
            warn!(error = %err, "failed to create screenshot overlay HWND");
            return;
        }
    };

    // 96 DPI target so 1 DIP == 1 physical pixel across all monitors on the virtual desktop.
    let target = d2d.create_hwnd_target(hwnd, vw as u32, vh as u32, 96).ok();

    let state = OverlayState {
        hwnd,
        label_fmt,
        icon_fmt,
        bar_icon_fmt,
        target,
        bg_bitmap: None,
        virtual_rect: vr,
        snapshot,
        windows,
        mode: initial_mode,
        dragging: false,
        start_px: (0, 0),
        cur_px: (vw / 2, vh / 2),
        hovered_window_idx: None,
        win_highlight_rect: None,
        hovered_bar_btn: None,
        bar_weights: [0.0; 9],
        enter_t: 0.0,
        bar_hits: Vec::new(),
        tokens,
        config,
        topbar_height_dip,
        active_monitor,
        backdrop,
    };

    OVERLAY_STATE.with(|cell| *cell.borrow_mut() = Some(state));

    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, vr.left, vr.top, vw, vh, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetTimer(hwnd, OVERLAY_ANIM_TIMER_ID, 16, None);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

fn finalize_capture(
    img: CapturedImage,
    cfg: &ScreenshotConfig,
    monitor: &MonitorInfo,
    tokens: FluentTokens,
    backdrop: BackdropMode,
) {
    if cfg.copy_to_clipboard {
        copy_image_to_clipboard(&img);
    }

    let dir = resolve_save_dir(&cfg.save_dir);
    let saved_path = if cfg.auto_save {
        let path = build_screenshot_path(&dir, cfg.format);
        match save_captured_image(&img, &path, cfg.format) {
            Ok(()) => Some(path),
            Err(err) => {
                warn!(error = %err, "failed to auto-save screenshot");
                None
            }
        }
    } else {
        None
    };

    if cfg.show_floating_thumbnail {
        show_thumbnail(img, saved_path, dir, cfg, monitor, tokens, backdrop);
    }
}

fn show_thumbnail(
    img: CapturedImage,
    saved_path: Option<PathBuf>,
    save_dir: PathBuf,
    cfg: &ScreenshotConfig,
    monitor: &MonitorInfo,
    tokens: FluentTokens,
    backdrop: BackdropMode,
) {
    THUMB_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(s) = borrow.as_mut() else {
            return;
        };
        s.monitor = monitor.clone();
        s.dpi = monitor.dpi.max(96);
        s.tokens = tokens;
        s.backdrop = backdrop;
        s.image = Some(img);
        s.saved_path = saved_path;
        s.save_dir = save_dir;
        s.format = cfg.format;
        s.bitmap = None;
        s.visible = true;
        s.hovered = false;
        s.hovered_action = None;
        s.action_weights = [0.0; 4];
        s.enter_t = 0.0;
        s.flash_alpha = 0.72;
        s.confirm_delete = false;
        s.copied_flash = cfg.copy_to_clipboard;
        s.shown_at = Instant::now();
        s.timeout_ms = cfg.thumbnail_timeout_ms;

        let w_px = dip_to_px(THUMB_W_DIP as i32, s.dpi);
        let h_px = dip_to_px(THUMB_H_DIP as i32, s.dpi);
        let margin_px = dip_to_px(THUMB_MARGIN_DIP as i32, s.dpi);
        let left_px = monitor.work_area.right - w_px - margin_px;
        let top_px = monitor.work_area.bottom - h_px - margin_px;
        s.target_left_px = left_px;
        s.target_top_px = top_px;
        let start_left_px = left_px + dip_to_px(48, s.dpi);

        apply_dwm_surface_style(s.hwnd, s.tokens.is_dark, s.backdrop);
        s.target = s
            .d2d
            .create_hwnd_target(s.hwnd, w_px as u32, h_px as u32, s.dpi)
            .ok();

        unsafe {
            let _ = SetWindowPos(
                s.hwnd,
                HWND_TOPMOST,
                start_left_px,
                top_px,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(s.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(s.hwnd, THUMB_TIMER_ID, 50, None);
            let _ = SetTimer(s.hwnd, THUMB_ANIM_TIMER_ID, 16, None);
            let _ = InvalidateRect(s.hwnd, None, false);
        }
    });
}

// ---------------------------------------------------------------------------
// 1. Full-Screen Selection / Window / Record-Area Overlay (with Live Mode Bar)
// ---------------------------------------------------------------------------

impl OverlayState {
    fn ensure_bg_bitmap(&mut self) {
        if self.bg_bitmap.is_some() {
            return;
        }
        if let Some(rt) = &self.target {
            let props = D2D1_BITMAP_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
            };
            let size = D2D_SIZE_U {
                width: self.snapshot.width.max(1),
                height: self.snapshot.height.max(1),
            };
            unsafe {
                if let Ok(bmp) = rt.CreateBitmap(
                    size,
                    Some(self.snapshot.bgra.as_ptr() as *const _),
                    self.snapshot.width * 4,
                    &props,
                ) {
                    self.bg_bitmap = Some(bmp);
                }
            }
        }
    }

    fn update_hovered_window(&mut self, local_x: i32, local_y: i32) {
        let sx = self.virtual_rect.left + local_x;
        let sy = self.virtual_rect.top + local_y;
        self.hovered_window_idx = self.windows.iter().position(|w| {
            sx >= w.rect.left && sx <= w.rect.right && sy >= w.rect.top && sy <= w.rect.bottom
        });
    }

    fn paint(&mut self) {
        self.ensure_bg_bitmap();
        self.bar_hits.clear();
        let Some(rt) = self.target.as_ref() else {
            return;
        };
        let w = self.snapshot.width as f32;
        let h = self.snapshot.height as f32;
        let tokens = self.tokens;

        unsafe {
            rt.BeginDraw();
            let full = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: w,
                bottom: h,
            };

            if let Some(bmp) = &self.bg_bitmap {
                rt.DrawBitmap(
                    bmp,
                    Some(&full),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            let ease = 1.0 - (1.0 - self.enter_t).powi(3);
            let scrim = ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.38 * ease,
            };
            let scrim_brush = rt.CreateSolidColorBrush(&to_d2d_color(scrim), None).ok();

            match self.mode {
                OverlayMode::Region | OverlayMode::RecordRegion => {
                    let is_rec = self.mode == OverlayMode::RecordRegion;
                    if self.dragging {
                        let lx = self.start_px.0.min(self.cur_px.0).max(0) as f32;
                        let ty = self.start_px.1.min(self.cur_px.1).max(0) as f32;
                        let rx = self.start_px.0.max(self.cur_px.0).min(w as i32) as f32;
                        let by = self.start_px.1.max(self.cur_px.1).min(h as i32) as f32;

                        if let Some(sb) = &scrim_brush {
                            rt.FillRectangle(
                                &D2D_RECT_F { left: 0.0, top: 0.0, right: w, bottom: ty },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F { left: 0.0, top: by, right: w, bottom: h },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F { left: 0.0, top: ty, right: lx, bottom: by },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F { left: rx, top: ty, right: w, bottom: by },
                                sb,
                            );
                        }

                        let border_col = if is_rec {
                            tokens.danger
                        } else {
                            ColorRgba { r: 1.0, g: 1.0, b: 1.0, a: 0.94 }
                        };
                        if let Ok(border) = rt.CreateSolidColorBrush(&to_d2d_color(border_col), None)
                        {
                            rt.DrawRectangle(
                                &D2D_RECT_F { left: lx, top: ty, right: rx, bottom: by },
                                &border,
                                if is_rec { 2.0 } else { 1.5 },
                                None,
                            );
                        }

                        let sel_w = (rx - lx).round() as i32;
                        let sel_h = (by - ty).round() as i32;
                        let label = if is_rec {
                            format!("REC {sel_w} × {sel_h}")
                        } else {
                            format!("{sel_w} × {sel_h}")
                        };
                        let pill_w = 112.0;
                        let pill_h = 26.0;
                        let px = (rx + 10.0).min(w - pill_w - 12.0).max(12.0);
                        let py = (by + 10.0).min(h - pill_h - 12.0).max(12.0);
                        self.paint_pill_badge(rt, px, py, pill_w, pill_h, &label);
                    } else {
                        if let Some(sb) = &scrim_brush {
                            rt.FillRectangle(&full, sb);
                        }
                        if self.hovered_bar_btn.is_none() {
                            let cx = self.cur_px.0 as f32;
                            let cy = self.cur_px.1 as f32;
                            let guide_col = if is_rec {
                                tokens.danger.with_alpha(0.55)
                            } else {
                                ColorRgba { r: 1.0, g: 1.0, b: 1.0, a: 0.35 }
                            };
                            if let Ok(guide) =
                                rt.CreateSolidColorBrush(&to_d2d_color(guide_col), None)
                            {
                                rt.DrawLine(
                                    D2D_POINT_2F { x: cx, y: 0.0 },
                                    D2D_POINT_2F { x: cx, y: h },
                                    &guide,
                                    1.0,
                                    None,
                                );
                                rt.DrawLine(
                                    D2D_POINT_2F { x: 0.0, y: cy },
                                    D2D_POINT_2F { x: w, y: cy },
                                    &guide,
                                    1.0,
                                    None,
                                );
                            }
                        }
                    }
                }
                OverlayMode::Window => {
                    if let Some(sb) = &scrim_brush {
                        rt.FillRectangle(&full, sb);
                    }
                    if self.hovered_bar_btn.is_none() {
                        if let Some(r) = self.win_highlight_rect {
                            if let Ok(tint) = rt.CreateSolidColorBrush(
                                &to_d2d_color(tokens.accent.with_alpha(0.24)),
                                None,
                            ) {
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: r,
                                        radiusX: 10.0,
                                        radiusY: 10.0,
                                    },
                                    &tint,
                                );
                            }
                            if let Ok(border) = rt.CreateSolidColorBrush(
                                &to_d2d_color(tokens.accent.with_alpha(0.95)),
                                None,
                            ) {
                                rt.DrawRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: r,
                                        radiusX: 10.0,
                                        radiusY: 10.0,
                                    },
                                    &border,
                                    2.5,
                                    None,
                                );
                            }
                            let cx = (r.left + r.right) * 0.5;
                            let cy = (r.top + r.bottom) * 0.5;
                            let cam_rect = D2D_RECT_F {
                                left: cx - 28.0,
                                top: cy - 28.0,
                                right: cx + 28.0,
                                bottom: cy + 28.0,
                            };
                            if let Ok(bg) = rt.CreateSolidColorBrush(
                                &to_d2d_color(ColorRgba {
                                    r: 0.08,
                                    g: 0.10,
                                    b: 0.14,
                                    a: 0.86,
                                }),
                                None,
                            ) {
                                rt.FillRoundedRectangle(
                                    &D2D1_ROUNDED_RECT {
                                        rect: cam_rect,
                                        radiusX: 28.0,
                                        radiusY: 28.0,
                                    },
                                    &bg,
                                );
                            }
                            if let Ok(fg) = rt.CreateSolidColorBrush(
                                &to_d2d_color(ColorRgba {
                                    r: 1.0,
                                    g: 1.0,
                                    b: 1.0,
                                    a: 0.96,
                                }),
                                None,
                            ) {
                                draw_fluent_glyph(rt, &self.icon_fmt, &fg, '\u{E722}', cam_rect);
                            }
                        }
                    }
                }
            }

            // Interactive bottom mode-switcher glass pill (so user can switch modes freely anytime!)
            if !self.dragging {
                let scale = (self.active_monitor.dpi.max(96) as f32) / 96.0;
                let bar_w = 560.0 * scale;
                let bar_h = 62.0 * scale;
                let mon_cx = ((self.active_monitor.bounds.left + self.active_monitor.bounds.right)
                    / 2
                    - self.virtual_rect.left) as f32;
                let mon_bottom =
                    (self.active_monitor.work_area.bottom - self.virtual_rect.top) as f32;
                let slide_y = (1.0 - ease) * 32.0 * scale;
                let bar_rect = D2D_RECT_F {
                    left: mon_cx - bar_w * 0.5,
                    top: mon_bottom - bar_h - 24.0 * scale + slide_y,
                    right: mon_cx + bar_w * 0.5,
                    bottom: mon_bottom - 24.0 * scale + slide_y,
                };

                if let Ok(bg) = rt.CreateSolidColorBrush(
                    &to_d2d_color(tokens.surface_bg.with_alpha(0.92)),
                    None,
                ) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: bar_rect,
                            radiusX: 16.0 * scale,
                            radiusY: 16.0 * scale,
                        },
                        &bg,
                    );
                }
                if let Ok(border) =
                    rt.CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: bar_rect,
                            radiusX: 16.0 * scale,
                            radiusY: 16.0 * scale,
                        },
                        &border,
                        1.0,
                        None,
                    );
                }

                let items: [(ToolbarBtn, char, &str, bool, bool); 9] = [
                    (ToolbarBtn::EntireScreen, '\u{E7F4}', "Screen", false, false),
                    (
                        ToolbarBtn::Window,
                        '\u{E737}',
                        "Window",
                        self.mode == OverlayMode::Window,
                        false,
                    ),
                    (
                        ToolbarBtn::Selection,
                        '\u{EF20}',
                        "Area",
                        self.mode == OverlayMode::Region,
                        false,
                    ),
                    (ToolbarBtn::RecordScreen, '\u{E7C8}', "Rec All", false, true),
                    (
                        ToolbarBtn::RecordArea,
                        '\u{EA3B}',
                        "Rec Area",
                        self.mode == OverlayMode::RecordRegion,
                        true,
                    ),
                    (
                        ToolbarBtn::ToggleCursor,
                        '\u{E8B0}',
                        "Cursor",
                        self.config.include_cursor,
                        false,
                    ),
                    (
                        ToolbarBtn::ToggleShadow,
                        '\u{E790}',
                        "Shadow",
                        self.config.window_shadow,
                        false,
                    ),
                    (ToolbarBtn::OpenFolder, '\u{E8B7}', "Folder", false, false),
                    (ToolbarBtn::Close, '\u{E8BB}', "Close", false, false),
                ];

                let pad = 10.0 * scale;
                let gap = 4.0 * scale;
                let btn_w = (bar_w - pad * 2.0 - gap * (items.len() as f32 - 1.0))
                    / items.len() as f32;
                let mut bx = bar_rect.left + pad;

                for (idx, (btn, glyph, label, active, is_rec_btn)) in items.into_iter().enumerate() {
                    let wt = self.bar_weights[idx];
                    let lift = wt * 3.0 * scale;
                    let r = D2D_RECT_F {
                        left: bx - wt * 1.2 * scale,
                        top: bar_rect.top + 6.0 * scale - lift,
                        right: bx + btn_w + wt * 1.2 * scale,
                        bottom: bar_rect.bottom - 6.0 * scale - lift * 0.25,
                    };
                    let hit_r = D2D_RECT_F {
                        left: bx,
                        top: bar_rect.top + 4.0 * scale,
                        right: bx + btn_w,
                        bottom: bar_rect.bottom - 4.0 * scale,
                    };
                    let bg = if active {
                        if is_rec_btn {
                            tokens.danger.with_alpha(0.28 + wt * 0.10)
                        } else {
                            tokens.accent.with_alpha(0.26 + wt * 0.12)
                        }
                    } else if wt > 0.01 {
                        if is_rec_btn {
                            tokens.danger_soft.with_alpha(tokens.danger_soft.a * wt)
                        } else {
                            tokens.hover_fill.with_alpha(tokens.hover_fill.a * wt)
                        }
                    } else {
                        ColorRgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }
                    };
                    if bg.a > 0.01 {
                        if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(bg), None) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: 8.0 * scale,
                                    radiusY: 8.0 * scale,
                                },
                                &b,
                            );
                        }
                    }
                    let fg_col = if active && is_rec_btn {
                        tokens.danger
                    } else if active {
                        tokens.accent
                    } else if is_rec_btn && wt > 0.25 {
                        tokens.danger
                    } else if wt > 0.35 {
                        tokens.accent
                    } else {
                        tokens.text_primary
                    };
                    if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg_col), None) {
                        let icon_r = D2D_RECT_F {
                            left: r.left,
                            top: r.top + 2.0 * scale,
                            right: r.right,
                            bottom: r.top + 28.0 * scale,
                        };
                        draw_fluent_glyph(rt, &self.bar_icon_fmt, &fb, glyph, icon_r);
                    }
                    if let Ok(lb) =
                        rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                    {
                        let lbl_r = D2D_RECT_F {
                            left: r.left,
                            top: r.bottom - 18.0 * scale,
                            right: r.right,
                            bottom: r.bottom - 2.0 * scale,
                        };
                        let wide: Vec<u16> = label.encode_utf16().collect();
                        rt.DrawText(
                            &wide,
                            &self.label_fmt,
                            &lbl_r,
                            &lb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    self.bar_hits.push((hit_r, btn));
                    bx += btn_w + gap;
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                    self.bg_bitmap = None;
                }
            }
        }
    }

    unsafe fn paint_pill_badge(
        &self,
        rt: &ID2D1HwndRenderTarget,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        text: &str,
    ) {
        let rect = D2D_RECT_F {
            left,
            top,
            right: left + width,
            bottom: top + height,
        };
        if let Ok(bg) = unsafe {
            rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba {
                    r: 0.08,
                    g: 0.09,
                    b: 0.12,
                    a: 0.86,
                }),
                None,
            )
        } {
            unsafe {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: height * 0.5,
                        radiusY: height * 0.5,
                    },
                    &bg,
                );
            }
        }
        if let Ok(border) = unsafe {
            rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 0.18,
                }),
                None,
            )
        } {
            unsafe {
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect,
                        radiusX: height * 0.5,
                        radiusY: height * 0.5,
                    },
                    &border,
                    1.0,
                    None,
                );
            }
        }
        if let Ok(fg) = unsafe {
            rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba {
                    r: 0.96,
                    g: 0.97,
                    b: 0.99,
                    a: 0.96,
                }),
                None,
            )
        } {
            let wide: Vec<u16> = text.encode_utf16().collect();
            unsafe {
                rt.DrawText(
                    &wide,
                    &self.label_fmt,
                    &rect,
                    &fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

unsafe extern "system" fn overlay_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            let use_hand = OVERLAY_STATE.with(|cell| {
                cell.borrow().as_ref().map_or(false, |s| {
                    s.hovered_bar_btn.is_some() || s.mode == OverlayMode::Window
                })
            });
            unsafe {
                let id = if use_hand { IDC_HAND } else { IDC_CROSS };
                if let Ok(c) = LoadCursorW(None, id) {
                    SetCursor(c);
                    return LRESULT(1);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            OVERLAY_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.paint();
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == OVERLAY_ANIM_TIMER_ID {
                let keep = OVERLAY_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return false;
                    };
                    let mut animating = false;
                    if s.enter_t < 1.0 {
                        s.enter_t = (s.enter_t + 0.11).min(1.0);
                        animating = true;
                    }
                    let bar_btns = [
                        ToolbarBtn::EntireScreen,
                        ToolbarBtn::Window,
                        ToolbarBtn::Selection,
                        ToolbarBtn::RecordScreen,
                        ToolbarBtn::RecordArea,
                        ToolbarBtn::ToggleCursor,
                        ToolbarBtn::ToggleShadow,
                        ToolbarBtn::OpenFolder,
                        ToolbarBtn::Close,
                    ];
                    for (i, btn) in bar_btns.iter().enumerate() {
                        let target = if s.hovered_bar_btn == Some(*btn) { 1.0 } else { 0.0 };
                        let diff = target - s.bar_weights[i];
                        if diff.abs() > 0.015 {
                            s.bar_weights[i] += diff * 0.28;
                            animating = true;
                        } else {
                            s.bar_weights[i] = target;
                        }
                    }
                    // Smoothly glide the window highlight rect in Window mode
                    if s.mode == OverlayMode::Window {
                        if let Some(idx) = s.hovered_window_idx {
                            if let Some(win) = s.windows.get(idx) {
                                let tgt = D2D_RECT_F {
                                    left: (win.rect.left - s.virtual_rect.left) as f32,
                                    top: (win.rect.top - s.virtual_rect.top) as f32,
                                    right: (win.rect.right - s.virtual_rect.left) as f32,
                                    bottom: (win.rect.bottom - s.virtual_rect.top) as f32,
                                };
                                if let Some(cur) = &mut s.win_highlight_rect {
                                    let dl = tgt.left - cur.left;
                                    let dt = tgt.top - cur.top;
                                    let dr = tgt.right - cur.right;
                                    let db = tgt.bottom - cur.bottom;
                                    if dl.abs() + dt.abs() + dr.abs() + db.abs() > 1.5 {
                                        cur.left += dl * 0.32;
                                        cur.top += dt * 0.32;
                                        cur.right += dr * 0.32;
                                        cur.bottom += db * 0.32;
                                        animating = true;
                                    } else {
                                        *cur = tgt;
                                    }
                                } else {
                                    s.win_highlight_rect = Some(tgt);
                                }
                            }
                        } else {
                            s.win_highlight_rect = None;
                        }
                    }
                    animating
                });
                if !keep {
                    unsafe {
                        let _ = KillTimer(hwnd, OVERLAY_ANIM_TIMER_ID);
                    }
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            OVERLAY_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.cur_px = (x, y);
                    if !s.dragging {
                        let fx = x as f32;
                        let fy = y as f32;
                        let hit = s
                            .bar_hits
                            .iter()
                            .find(|(r, _)| {
                                fx >= r.left && fx <= r.right && fy >= r.top && fy <= r.bottom
                            })
                            .map(|(_, b)| *b);
                        if hit != s.hovered_bar_btn {
                            s.hovered_bar_btn = hit;
                            unsafe {
                                let _ = SetTimer(hwnd, OVERLAY_ANIM_TIMER_ID, 16, None);
                            }
                        }
                    }
                    if s.mode == OverlayMode::Window && s.hovered_bar_btn.is_none() {
                        let prev = s.hovered_window_idx;
                        s.update_hovered_window(x, y);
                        if s.hovered_window_idx != prev {
                            unsafe {
                                let _ = SetTimer(hwnd, OVERLAY_ANIM_TIMER_ID, 16, None);
                            }
                        }
                    }
                }
            });
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;

            enum OverlayClick {
                StartDrag,
                Repaint,
                Close,
                CaptureDone(CapturedImage, ScreenshotConfig, MonitorInfo, FluentTokens, BackdropMode),
                RecordFull(ScreenshotConfig, MonitorInfo, FluentTokens, BackdropMode),
                OpenFolder(PathBuf),
            }

            let outcome = OVERLAY_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return OverlayClick::Close;
                };
                let fx = x as f32;
                let fy = y as f32;

                // 1. Check bottom mode-switcher bar first so user can switch modes anytime!
                if let Some((_, btn)) = s
                    .bar_hits
                    .iter()
                    .find(|(r, _)| fx >= r.left && fx <= r.right && fy >= r.top && fy <= r.bottom)
                {
                    match *btn {
                        ToolbarBtn::Close => return OverlayClick::Close,
                        ToolbarBtn::OpenFolder => {
                            return OverlayClick::OpenFolder(resolve_save_dir(&s.config.save_dir));
                        }
                        ToolbarBtn::Window => {
                            s.mode = OverlayMode::Window;
                            s.dragging = false;
                            return OverlayClick::Repaint;
                        }
                        ToolbarBtn::Selection => {
                            s.mode = OverlayMode::Region;
                            s.dragging = false;
                            return OverlayClick::Repaint;
                        }
                        ToolbarBtn::RecordArea => {
                            s.mode = OverlayMode::RecordRegion;
                            s.dragging = false;
                            return OverlayClick::Repaint;
                        }
                        ToolbarBtn::ToggleCursor => {
                            s.config.include_cursor = !s.config.include_cursor;
                            return OverlayClick::Repaint;
                        }
                        ToolbarBtn::ToggleShadow => {
                            s.config.window_shadow = !s.config.window_shadow;
                            return OverlayClick::Repaint;
                        }
                        ToolbarBtn::EntireScreen => {
                            let b = s.active_monitor.bounds;
                            let lx = (b.left - s.virtual_rect.left).max(0) as u32;
                            let ty = (b.top - s.virtual_rect.top).max(0) as u32;
                            if let Some(img) = crop_captured_image(
                                &s.snapshot,
                                lx,
                                ty,
                                b.width().max(1) as u32,
                                b.height().max(1) as u32,
                            ) {
                                return OverlayClick::CaptureDone(
                                    img,
                                    s.config.clone(),
                                    s.active_monitor.clone(),
                                    s.tokens,
                                    s.backdrop,
                                );
                            }
                            return OverlayClick::Close;
                        }
                        ToolbarBtn::RecordScreen => {
                            return OverlayClick::RecordFull(
                                s.config.clone(),
                                s.active_monitor.clone(),
                                s.tokens,
                                s.backdrop,
                            );
                        }
                        _ => return OverlayClick::Repaint,
                    }
                }

                // 2. Otherwise handle canvas click based on active mode
                if s.mode == OverlayMode::Window {
                    s.update_hovered_window(x, y);
                    if let Some(idx) = s.hovered_window_idx {
                        if let Some(win) = s.windows.get(idx) {
                            let lx = (win.rect.left - s.virtual_rect.left).max(0) as u32;
                            let ty = (win.rect.top - s.virtual_rect.top).max(0) as u32;
                            let w = (win.rect.right - win.rect.left).max(1) as u32;
                            let h = (win.rect.bottom - win.rect.top).max(1) as u32;
                            if let Some(cropped) = crop_captured_image(&s.snapshot, lx, ty, w, h) {
                                let final_img = if s.config.window_shadow {
                                    apply_macos_window_shadow(
                                        &cropped,
                                        s.config.shadow_padding_px,
                                        10.0,
                                    )
                                } else {
                                    cropped
                                };
                                return OverlayClick::CaptureDone(
                                    final_img,
                                    s.config.clone(),
                                    s.active_monitor.clone(),
                                    s.tokens,
                                    s.backdrop,
                                );
                            }
                        }
                    }
                    return OverlayClick::Repaint;
                }

                s.dragging = true;
                s.start_px = (x, y);
                s.cur_px = (x, y);
                OverlayClick::StartDrag
            });

            match outcome {
                OverlayClick::Close => close_overlay(),
                OverlayClick::OpenFolder(dir) => {
                    close_overlay();
                    open_folder_in_explorer(&dir);
                }
                OverlayClick::CaptureDone(img, cfg, mon, tokens, backdrop) => {
                    close_overlay();
                    finalize_capture(img, &cfg, &mon, tokens, backdrop);
                }
                OverlayClick::RecordFull(cfg, mon, tokens, backdrop) => {
                    let tb_h = OVERLAY_STATE
                        .with(|c| c.borrow().as_ref().map(|s| s.topbar_height_dip).unwrap_or(32));
                    let b = mon.bounds;
                    start_screen_recording(
                        b.left,
                        b.top,
                        b.width(),
                        b.height(),
                        &cfg,
                        tb_h,
                        &mon,
                        tokens,
                        backdrop,
                    );
                }
                OverlayClick::StartDrag => unsafe {
                    let _ = SetCapture(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                },
                OverlayClick::Repaint => unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                },
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            enum DragFinish {
                None,
                Image(CapturedImage, ScreenshotConfig, MonitorInfo, FluentTokens, BackdropMode),
                Record(i32, i32, i32, i32, ScreenshotConfig, MonitorInfo, FluentTokens, BackdropMode),
            }
            let res = OVERLAY_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return DragFinish::None;
                };
                if !s.dragging {
                    return DragFinish::None;
                }
                s.dragging = false;
                s.cur_px = (x, y);
                let lx = s.start_px.0.min(x).max(0);
                let ty = s.start_px.1.min(y).max(0);
                let rx = s.start_px.0.max(x).min(s.snapshot.width as i32);
                let by = s.start_px.1.max(y).min(s.snapshot.height as i32);
                let w = (rx - lx).max(0);
                let h = (by - ty).max(0);
                if w < 16 || h < 16 {
                    return DragFinish::None;
                }
                if s.mode == OverlayMode::RecordRegion {
                    return DragFinish::Record(
                        s.virtual_rect.left + lx,
                        s.virtual_rect.top + ty,
                        w,
                        h,
                        s.config.clone(),
                        s.active_monitor.clone(),
                        s.tokens,
                        s.backdrop,
                    );
                }
                if let Some(img) = crop_captured_image(&s.snapshot, lx as u32, ty as u32, w as u32, h as u32) {
                    DragFinish::Image(
                        img,
                        s.config.clone(),
                        s.active_monitor.clone(),
                        s.tokens,
                        s.backdrop,
                    )
                } else {
                    DragFinish::None
                }
            });
            unsafe {
                let _ = ReleaseCapture();
            }
            match res {
                DragFinish::Image(img, cfg, mon, tokens, backdrop) => {
                    close_overlay();
                    finalize_capture(img, &cfg, &mon, tokens, backdrop);
                }
                DragFinish::Record(l, t, w, h, cfg, mon, tokens, backdrop) => {
                    let tb_h = OVERLAY_STATE
                        .with(|c| c.borrow().as_ref().map(|s| s.topbar_height_dip).unwrap_or(32));
                    start_screen_recording(l, t, w, h, &cfg, tb_h, &mon, tokens, backdrop);
                }
                DragFinish::None => unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                },
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            close_overlay();
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                close_overlay();
                return LRESULT(0);
            }
            if vk == VK_SPACE.0 {
                OVERLAY_STATE.with(|cell| {
                    if let Some(s) = cell.borrow_mut().as_mut() {
                        s.dragging = false;
                        s.mode = match s.mode {
                            OverlayMode::Region => OverlayMode::Window,
                            OverlayMode::Window => OverlayMode::Region,
                            OverlayMode::RecordRegion => OverlayMode::Region,
                        };
                        if s.mode == OverlayMode::Window {
                            let (cx, cy) = s.cur_px;
                            s.update_hovered_window(cx, cy);
                        }
                    }
                });
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// 2. Floating Interactive Capture & Recording Toolbar (Ctrl+Shift+5)
// ---------------------------------------------------------------------------

impl ToolbarState {
    fn paint(&mut self) {
        self.hits.clear();
        let Some(rt) = self.target.as_ref() else {
            return;
        };
        let w = TOOLBAR_W_DIP;
        let h = TOOLBAR_H_DIP;
        let tokens = self.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })));

            let full = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: w,
                bottom: h,
            };
            paint_glass_frame(rt, w, h, RADIUS_WINDOW, tokens);

            if self.countdown_remaining > 0 {
                let msg = format!(
                    "Starting in {}s…  (Esc to cancel)",
                    self.countdown_remaining
                );
                if let Ok(fg) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None) {
                    let wide: Vec<u16> = msg.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &full,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                let _ = rt.EndDraw(None, None);
                return;
            }

            let timer_label = match self.delay_secs {
                0 => "0s",
                3 => "3s",
                5 => "5s",
                _ => "10s",
            };

            let items: [(ToolbarBtn, char, &str, bool, bool); 11] = [
                (ToolbarBtn::EntireScreen, '\u{E7F4}', "Screen", false, false),
                (ToolbarBtn::Window, '\u{E737}', "Window", false, false),
                (ToolbarBtn::Selection, '\u{EF20}', "Area", false, false),
                (ToolbarBtn::RecordScreen, '\u{E7C8}', "Rec All", false, true),
                (ToolbarBtn::RecordArea, '\u{EA3B}', "Rec Area", false, true),
                (ToolbarBtn::TimerCycle, '\u{E916}', timer_label, self.delay_secs > 0, false),
                (ToolbarBtn::ToggleCursor, '\u{E8B0}', "Cursor", self.config.include_cursor, false),
                (ToolbarBtn::ToggleShadow, '\u{E790}', "Shadow", self.config.window_shadow, false),
                (ToolbarBtn::ToggleClipboard, '\u{E8C8}', "Clip", self.config.copy_to_clipboard, false),
                (ToolbarBtn::OpenFolder, '\u{E8B7}', "Folder", false, false),
                (ToolbarBtn::Close, '\u{E8BB}', "Close", false, false),
            ];

            let pad = 10.0;
            let gap = 3.0;
            let btn_w = (w - pad * 2.0 - gap * (items.len() as f32 - 1.0)) / items.len() as f32;
            let mut x = pad;

            for (idx, (btn, glyph, label, active, is_rec)) in items.into_iter().enumerate() {
                let wt = self.btn_weights[idx];
                let lift = wt * 2.8;
                let r = D2D_RECT_F {
                    left: x - wt * 0.8,
                    top: 7.0 - lift,
                    right: x + btn_w + wt * 0.8,
                    bottom: h - 7.0 - lift * 0.25,
                };
                let hit_r = D2D_RECT_F {
                    left: x,
                    top: 5.0,
                    right: x + btn_w,
                    bottom: h - 5.0,
                };
                let bg = if active {
                    tokens.accent.with_alpha(0.24 + wt * 0.14)
                } else if wt > 0.01 && is_rec {
                    tokens.danger_soft.with_alpha(tokens.danger_soft.a * wt)
                } else if wt > 0.01 {
                    tokens.hover_fill.with_alpha(tokens.hover_fill.a * wt)
                } else {
                    ColorRgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }
                };
                if bg.a > 0.01 {
                    if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(bg), None) {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: r,
                                radiusX: RADIUS_CONTROL,
                                radiusY: RADIUS_CONTROL,
                            },
                            &b,
                        );
                    }
                }
                let fg_col = if is_rec && wt > 0.25 {
                    tokens.danger
                } else if active || wt > 0.35 {
                    tokens.accent
                } else {
                    tokens.text_primary
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg_col), None) {
                    let icon_r = D2D_RECT_F {
                        left: r.left,
                        top: r.top + 3.0,
                        right: r.right,
                        bottom: r.top + 28.0,
                    };
                    draw_fluent_glyph(rt, &self.icon_fmt, &fb, glyph, icon_r);
                }
                if let Ok(lb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                {
                    let lbl_r = D2D_RECT_F {
                        left: r.left,
                        top: r.bottom - 17.0,
                        right: r.right,
                        bottom: r.bottom - 2.0,
                    };
                    let wide: Vec<u16> = label.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &lbl_r,
                        &lb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.hits.push((hit_r, btn));
                x += btn_w + gap;
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                }
            }
        }
    }
}

fn execute_toolbar_action(action: DelayedAction) {
    let ctx = TOOLBAR_STATE.with(|cell| {
        cell.borrow().as_ref().map(|s| {
            (
                s.d2d.clone(),
                s.config.clone(),
                s.topbar_height_dip,
                s.monitor.clone(),
                s.tokens,
                s.backdrop,
            )
        })
    });
    hide_toolbar();
    let Some((d2d, cfg, tb_h, monitor, tokens, backdrop)) = ctx else {
        return;
    };
    match action {
        DelayedAction::FullScreen => {
            let b = monitor.bounds;
            if let Some(img) =
                capture_screen_rect(b.left, b.top, b.width(), b.height(), cfg.include_cursor)
            {
                finalize_capture(img, &cfg, &monitor, tokens, backdrop);
            }
        }
        DelayedAction::Region => {
            start_capture_overlay(d2d, OverlayMode::Region, cfg, tb_h, monitor, tokens, backdrop);
        }
        DelayedAction::Window => {
            start_capture_overlay(d2d, OverlayMode::Window, cfg, tb_h, monitor, tokens, backdrop);
        }
        DelayedAction::RecordScreen => {
            let b = monitor.bounds;
            start_screen_recording(
                b.left,
                b.top,
                b.width(),
                b.height(),
                &cfg,
                tb_h,
                &monitor,
                tokens,
                backdrop,
            );
        }
        DelayedAction::RecordRegion => {
            start_capture_overlay(
                d2d,
                OverlayMode::RecordRegion,
                cfg,
                tb_h,
                monitor,
                tokens,
                backdrop,
            );
        }
    }
}

unsafe extern "system" fn toolbar_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            unsafe {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(c);
                    return LRESULT(1);
                }
                if let Ok(c) = LoadCursorW(None, IDC_ARROW) {
                    SetCursor(c);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            TOOLBAR_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.paint();
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let repaint = TOOLBAR_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return false;
                };
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let hit = s
                    .hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, b)| *b);
                if hit != s.hovered_btn {
                    s.hovered_btn = hit;
                    unsafe {
                        let _ = SetTimer(hwnd, TOOLBAR_ANIM_TIMER_ID, 16, None);
                    }
                    return true;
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
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let clicked = TOOLBAR_STATE.with(|cell| {
                let borrow = cell.borrow();
                let s = borrow.as_ref()?;
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                s.hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, b)| *b)
            });

            if let Some(btn) = clicked {
                match btn {
                    ToolbarBtn::Close => hide_toolbar(),
                    ToolbarBtn::OpenFolder => {
                        let dir = TOOLBAR_STATE.with(|cell| {
                            cell.borrow()
                                .as_ref()
                                .map(|s| resolve_save_dir(&s.config.save_dir))
                        });
                        if let Some(d) = dir {
                            open_folder_in_explorer(&d);
                        }
                        hide_toolbar();
                    }
                    ToolbarBtn::TimerCycle => {
                        TOOLBAR_STATE.with(|cell| {
                            if let Some(s) = cell.borrow_mut().as_mut() {
                                s.delay_secs = match s.delay_secs {
                                    0 => 3,
                                    3 => 5,
                                    5 => 10,
                                    _ => 0,
                                };
                            }
                        });
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    ToolbarBtn::ToggleCursor => {
                        TOOLBAR_STATE.with(|cell| {
                            if let Some(s) = cell.borrow_mut().as_mut() {
                                s.config.include_cursor = !s.config.include_cursor;
                            }
                        });
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    ToolbarBtn::ToggleShadow => {
                        TOOLBAR_STATE.with(|cell| {
                            if let Some(s) = cell.borrow_mut().as_mut() {
                                s.config.window_shadow = !s.config.window_shadow;
                            }
                        });
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    ToolbarBtn::ToggleClipboard => {
                        TOOLBAR_STATE.with(|cell| {
                            if let Some(s) = cell.borrow_mut().as_mut() {
                                s.config.copy_to_clipboard = !s.config.copy_to_clipboard;
                            }
                        });
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    ToolbarBtn::EntireScreen
                    | ToolbarBtn::Window
                    | ToolbarBtn::Selection
                    | ToolbarBtn::RecordScreen
                    | ToolbarBtn::RecordArea => {
                        let act = match btn {
                            ToolbarBtn::EntireScreen => DelayedAction::FullScreen,
                            ToolbarBtn::Window => DelayedAction::Window,
                            ToolbarBtn::RecordScreen => DelayedAction::RecordScreen,
                            ToolbarBtn::RecordArea => DelayedAction::RecordRegion,
                            _ => DelayedAction::Region,
                        };
                        let delay = TOOLBAR_STATE.with(|cell| {
                            let mut b = cell.borrow_mut();
                            let Some(s) = b.as_mut() else {
                                return 0u8;
                            };
                            if s.delay_secs > 0 {
                                s.countdown_remaining = s.delay_secs;
                                s.pending_action = Some(act);
                                s.delay_secs
                            } else {
                                0
                            }
                        });
                        if delay > 0 {
                            unsafe {
                                let _ = SetTimer(hwnd, TOOLBAR_DELAY_TIMER_ID, 1000, None);
                                let _ = InvalidateRect(hwnd, None, false);
                            }
                        } else {
                            execute_toolbar_action(act);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TOOLBAR_ANIM_TIMER_ID {
                let (keep, slide_pos) = TOOLBAR_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return (false, None);
                    };
                    let mut animating = false;
                    let mut pos = None;
                    if s.enter_t < 1.0 {
                        s.enter_t = (s.enter_t + 0.11).min(1.0);
                        let ease = 1.0 - (1.0 - s.enter_t).powi(3);
                        let offset = ((1.0 - ease) * dip_to_px(28, s.dpi) as f32).round() as i32;
                        pos = Some((s.target_left_px, s.target_top_px + offset));
                        animating = true;
                    }
                    let btns = [
                        ToolbarBtn::EntireScreen,
                        ToolbarBtn::Window,
                        ToolbarBtn::Selection,
                        ToolbarBtn::RecordScreen,
                        ToolbarBtn::RecordArea,
                        ToolbarBtn::TimerCycle,
                        ToolbarBtn::ToggleCursor,
                        ToolbarBtn::ToggleShadow,
                        ToolbarBtn::ToggleClipboard,
                        ToolbarBtn::OpenFolder,
                        ToolbarBtn::Close,
                    ];
                    for (i, btn) in btns.iter().enumerate() {
                        let target = if s.hovered_btn == Some(*btn) { 1.0 } else { 0.0 };
                        let diff = target - s.btn_weights[i];
                        if diff.abs() > 0.015 {
                            s.btn_weights[i] += diff * 0.28;
                            animating = true;
                        } else {
                            s.btn_weights[i] = target;
                        }
                    }
                    (animating, pos)
                });
                if let Some((lx, ty)) = slide_pos {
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
                if !keep {
                    unsafe {
                        let _ = KillTimer(hwnd, TOOLBAR_ANIM_TIMER_ID);
                    }
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else if wparam.0 == TOOLBAR_DELAY_TIMER_ID {
                let ready = TOOLBAR_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return None;
                    };
                    if s.countdown_remaining > 1 {
                        s.countdown_remaining -= 1;
                        return None;
                    }
                    s.countdown_remaining = 0;
                    s.pending_action.take()
                });
                if let Some(act) = ready {
                    unsafe {
                        let _ = KillTimer(hwnd, TOOLBAR_DELAY_TIMER_ID);
                    }
                    execute_toolbar_action(act);
                } else {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                hide_toolbar();
            } else if vk == VK_RETURN.0 {
                execute_toolbar_action(DelayedAction::FullScreen);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// 3. Floating Bottom-Right Preview Thumbnail (with Delete Confirmation)
// ---------------------------------------------------------------------------

impl ThumbState {
    fn ensure_bitmap(&mut self) {
        if self.bitmap.is_some() {
            return;
        }
        let (Some(rt), Some(img)) = (&self.target, &self.image) else {
            return;
        };
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let size = D2D_SIZE_U {
            width: img.width.max(1),
            height: img.height.max(1),
        };
        unsafe {
            if let Ok(bmp) = rt.CreateBitmap(
                size,
                Some(img.bgra.as_ptr() as *const _),
                img.width * 4,
                &props,
            ) {
                self.bitmap = Some(bmp);
            }
        }
    }

    fn paint(&mut self) {
        self.ensure_bitmap();
        self.action_hits.clear();
        let Some(rt) = self.target.as_ref() else {
            return;
        };
        let w = THUMB_W_DIP;
        let h = THUMB_H_DIP;
        let tokens = self.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })));

            paint_glass_frame(rt, w, h, RADIUS_WINDOW, tokens);

            let img_pad = 8.0;
            let footer_h = 32.0;
            let box_w = w - img_pad * 2.0;
            let box_h = h - img_pad * 2.0 - footer_h;

            if let (Some(bmp), Some(img)) = (&self.bitmap, &self.image) {
                let scale = (box_w / img.width.max(1) as f32).min(box_h / img.height.max(1) as f32);
                let dw = img.width as f32 * scale;
                let dh = img.height as f32 * scale;
                let dest = D2D_RECT_F {
                    left: img_pad + (box_w - dw) * 0.5,
                    top: img_pad + (box_h - dh) * 0.5,
                    right: img_pad + (box_w + dw) * 0.5,
                    bottom: img_pad + (box_h + dh) * 0.5,
                };
                rt.DrawBitmap(
                    bmp,
                    Some(&dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
                // Crisp macOS-style white shutter flash fade on capture arrival
                if self.flash_alpha > 0.01 {
                    if let Ok(fb) = rt.CreateSolidColorBrush(
                        &to_d2d_color(ColorRgba {
                            r: 1.0,
                            g: 1.0,
                            b: 1.0,
                            a: self.flash_alpha,
                        }),
                        None,
                    ) {
                        rt.FillRectangle(&dest, &fb);
                    }
                }
            }

            // Live subtle auto-dismiss countdown progress strip along the very bottom edge
            if !self.confirm_delete && self.timeout_ms > 0 {
                let frac = if self.hovered {
                    1.0
                } else {
                    let elapsed = self.shown_at.elapsed().as_millis() as f32;
                    (1.0 - elapsed / self.timeout_ms as f32).clamp(0.0, 1.0)
                };
                let bar_w = (w - 24.0) * frac;
                if bar_w > 1.0 {
                    if let Ok(pb) = rt.CreateSolidColorBrush(
                        &to_d2d_color(tokens.accent.with_alpha(0.65)),
                        None,
                    ) {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: 12.0,
                                    top: h - 3.5,
                                    right: 12.0 + bar_w,
                                    bottom: h - 1.5,
                                },
                                radiusX: 1.0,
                                radiusY: 1.0,
                            },
                            &pb,
                        );
                    }
                }
            }

            let bar_top = h - footer_h - 4.0;
            if self.confirm_delete {
                // Two-step inline delete confirmation
                let del_r = D2D_RECT_F {
                    left: w - 68.0,
                    top: bar_top,
                    right: w - 10.0,
                    bottom: bar_top + 26.0,
                };
                let del_bg = if self.hovered_action == Some(ThumbAction::ConfirmDeleteYes) {
                    tokens.danger
                } else {
                    tokens.danger.with_alpha(0.84)
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(del_bg), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: del_r,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &b,
                    );
                }
                if let Ok(fg) = rt.CreateSolidColorBrush(
                    &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255)),
                    None,
                ) {
                    let wide: Vec<u16> = "Delete".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &del_r,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.action_hits.push((del_r, ThumbAction::ConfirmDeleteYes));

                let can_r = D2D_RECT_F {
                    left: w - 130.0,
                    top: bar_top,
                    right: w - 74.0,
                    bottom: bar_top + 26.0,
                };
                let can_bg = if self.hovered_action == Some(ThumbAction::ConfirmDeleteCancel) {
                    tokens.hover_fill
                } else {
                    tokens.card_bg
                };
                if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(can_bg), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: can_r,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        &b,
                    );
                }
                if let Ok(fg) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None) {
                    let wide: Vec<u16> = "Cancel".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &can_r,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.action_hits
                    .push((can_r, ThumbAction::ConfirmDeleteCancel));

                let prompt_r = D2D_RECT_F {
                    left: 10.0,
                    top: bar_top,
                    right: w - 134.0,
                    bottom: bar_top + 26.0,
                };
                if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.danger), None) {
                    let wide: Vec<u16> = "Delete?".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &prompt_r,
                        &pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else {
                let actions = [
                    (ThumbAction::Markup, '\u{E70F}'),
                    (ThumbAction::Copy, '\u{E8C8}'),
                    (ThumbAction::Reveal, '\u{E8B7}'),
                    (ThumbAction::Delete, '\u{E74D}'),
                ];
                let mut rx = w - 10.0;
                for (i, (act, glyph)) in actions.into_iter().rev().enumerate() {
                    let wt = self.action_weights[i];
                    let lift = wt * 2.2;
                    let r = D2D_RECT_F {
                        left: rx - 28.0 - wt * 0.6,
                        top: bar_top - lift,
                        right: rx + wt * 0.6,
                        bottom: bar_top + 26.0 - lift * 0.2,
                    };
                    let hit_r = D2D_RECT_F {
                        left: rx - 28.0,
                        top: bar_top,
                        right: rx,
                        bottom: bar_top + 26.0,
                    };
                    if wt > 0.01 {
                        let bg = if act == ThumbAction::Delete {
                            tokens.danger_soft.with_alpha(tokens.danger_soft.a * wt)
                        } else {
                            tokens.hover_fill.with_alpha(tokens.hover_fill.a * wt)
                        };
                        if let Ok(b) = rt.CreateSolidColorBrush(&to_d2d_color(bg), None) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                },
                                &b,
                            );
                        }
                    }
                    let fg_col = if wt > 0.25 && act == ThumbAction::Delete {
                        tokens.danger
                    } else if wt > 0.25 {
                        tokens.accent
                    } else {
                        tokens.text_primary
                    };
                    if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg_col), None) {
                        draw_fluent_glyph(rt, &self.icon_fmt, &fb, glyph, r);
                    }
                    self.action_hits.push((hit_r, act));
                    rx -= 30.0;
                }

                let caption = if let Some(img) = &self.image {
                    if self.copied_flash {
                        format!("Copied · {}×{}", img.width, img.height)
                    } else {
                        format!("{}×{}", img.width, img.height)
                    }
                } else {
                    "Screenshot".to_string()
                };
                let cap_rect = D2D_RECT_F {
                    left: 10.0,
                    top: bar_top,
                    right: (rx - 4.0).max(40.0),
                    bottom: bar_top + 26.0,
                };
                if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                {
                    let wide: Vec<u16> = caption.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &cap_rect,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                    self.bitmap = None;
                }
            }
        }
    }
}

unsafe extern "system" fn thumb_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            unsafe {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(c);
                    return LRESULT(1);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            THUMB_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.paint();
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let (need_track, repaint) = THUMB_STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(s) = b.as_mut() else {
                    return (false, false);
                };
                let need_track = !s.tracking_mouse;
                s.tracking_mouse = true;
                s.hovered = true;
                s.shown_at = Instant::now();
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let hit = s
                    .action_hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, a)| *a);
                let changed = hit != s.hovered_action;
                if changed {
                    s.hovered_action = hit;
                    unsafe {
                        let _ = SetTimer(hwnd, THUMB_ANIM_TIMER_ID, 16, None);
                    }
                }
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
            THUMB_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.hovered = false;
                    s.tracking_mouse = false;
                    s.hovered_action = None;
                    s.shown_at = Instant::now();
                }
            });
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            enum ThumbClick {
                OpenMarkup(
                    D2dContext,
                    CapturedImage,
                    Option<PathBuf>,
                    PathBuf,
                    ScreenshotFormat,
                    MonitorInfo,
                    FluentTokens,
                    BackdropMode,
                ),
                Repaint,
                Revealed,
                Deleted,
                None,
            }
            let click = THUMB_STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(s) = b.as_mut() else {
                    return ThumbClick::None;
                };
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let action = s
                    .action_hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, a)| *a);

                match action {
                    Some(ThumbAction::Copy) => {
                        if let Some(img) = &s.image {
                            copy_image_to_clipboard(img);
                            s.copied_flash = true;
                        }
                        ThumbClick::Repaint
                    }
                    Some(ThumbAction::Reveal) => {
                        if let Some(p) = &s.saved_path {
                            reveal_in_explorer(p);
                        } else {
                            open_folder_in_explorer(&s.save_dir);
                        }
                        ThumbClick::Revealed
                    }
                    Some(ThumbAction::Delete) => {
                        s.confirm_delete = true;
                        s.shown_at = Instant::now();
                        ThumbClick::Repaint
                    }
                    Some(ThumbAction::ConfirmDeleteCancel) => {
                        s.confirm_delete = false;
                        s.shown_at = Instant::now();
                        ThumbClick::Repaint
                    }
                    Some(ThumbAction::ConfirmDeleteYes) => {
                        if let Some(p) = s.saved_path.take() {
                            let _ = fs::remove_file(p);
                        }
                        s.confirm_delete = false;
                        ThumbClick::Deleted
                    }
                    Some(ThumbAction::Markup) | None => {
                        if s.confirm_delete {
                            return ThumbClick::None;
                        }
                        if let Some(img) = s.image.clone() {
                            ThumbClick::OpenMarkup(
                                s.d2d.clone(),
                                img,
                                s.saved_path.clone(),
                                s.save_dir.clone(),
                                s.format,
                                s.monitor.clone(),
                                s.tokens,
                                s.backdrop,
                            )
                        } else {
                            ThumbClick::None
                        }
                    }
                }
            });

            match click {
                ThumbClick::OpenMarkup(d2d, img, path, dir, fmt, mon, tokens, backdrop) => {
                    hide_thumbnail();
                    markup::open_markup_editor(d2d, img, path, dir, fmt, &mon, tokens, backdrop);
                }
                ThumbClick::Repaint => unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                },
                ThumbClick::Revealed | ThumbClick::Deleted => hide_thumbnail(),
                ThumbClick::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            hide_thumbnail();
            info!("dismissed floating screenshot thumbnail");
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == THUMB_ANIM_TIMER_ID {
                let (keep, slide_pos) = THUMB_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return (false, None);
                    };
                    let mut animating = false;
                    let mut pos = None;
                    if s.enter_t < 1.0 {
                        s.enter_t = (s.enter_t + 0.10).min(1.0);
                        let ease = 1.0 - (1.0 - s.enter_t).powi(3);
                        let offset = ((1.0 - ease) * dip_to_px(48, s.dpi) as f32).round() as i32;
                        pos = Some((s.target_left_px + offset, s.target_top_px));
                        animating = true;
                    }
                    if s.flash_alpha > 0.01 {
                        s.flash_alpha *= 0.80;
                        if s.flash_alpha < 0.01 {
                            s.flash_alpha = 0.0;
                        } else {
                            animating = true;
                        }
                    }
                    let acts = [
                        ThumbAction::Delete,
                        ThumbAction::Reveal,
                        ThumbAction::Copy,
                        ThumbAction::Markup,
                    ];
                    for (i, act) in acts.iter().enumerate() {
                        let target = if s.hovered_action == Some(*act) { 1.0 } else { 0.0 };
                        let diff = target - s.action_weights[i];
                        if diff.abs() > 0.015 {
                            s.action_weights[i] += diff * 0.28;
                            animating = true;
                        } else {
                            s.action_weights[i] = target;
                        }
                    }
                    (animating, pos)
                });
                if let Some((lx, ty)) = slide_pos {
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
                if !keep {
                    unsafe {
                        let _ = KillTimer(hwnd, THUMB_ANIM_TIMER_ID);
                    }
                }
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            } else if wparam.0 == THUMB_TIMER_ID {
                let (expired, visible) = THUMB_STATE.with(|cell| {
                    cell.borrow().as_ref().map_or((false, false), |s| {
                        let exp = s.visible
                            && !s.hovered
                            && !s.confirm_delete
                            && s.shown_at.elapsed().as_millis() as u32 >= s.timeout_ms;
                        (exp, s.visible)
                    })
                });
                if expired {
                    hide_thumbnail();
                } else if visible {
                    // Smoothly update bottom countdown strip
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// 4. Floating Live Screen Recording Pill
// ---------------------------------------------------------------------------

impl RecordingPillState {
    fn paint(&mut self) {
        self.hits.clear();
        let Some(rt) = self.target.as_ref() else {
            return;
        };
        let w = REC_PILL_W_DIP;
        let h = REC_PILL_H_DIP;
        let tokens = self.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            })));
            paint_glass_frame(rt, w, h, RADIUS_WINDOW, tokens);

            if let Some(rec) = &self.recorder {
                let secs = rec.elapsed_secs();
                let mins = secs / 60;
                let rem = secs % 60;
                let pulse = 0.55 + 0.45 * (self.pulse_phase).sin().abs();

                // Breathing outer red halo + pulsing solid recording dot
                let halo_r = 6.5 + 3.5 * (self.pulse_phase).sin().abs();
                let halo_col = tokens.danger.with_alpha(0.32 * (1.0 - (halo_r - 6.5) / 4.0));
                if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(halo_col), None) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: 22.0, y: h * 0.5 },
                            radiusX: halo_r,
                            radiusY: halo_r,
                        },
                        &hb,
                    );
                }
                let dot_col = tokens.danger.with_alpha(pulse);
                if let Ok(db) = rt.CreateSolidColorBrush(&to_d2d_color(dot_col), None) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: 22.0, y: h * 0.5 },
                            radiusX: 5.5,
                            radiusY: 5.5,
                        },
                        &db,
                    );
                }

                let timer_txt = format!("REC  {:02}:{:02}", mins, rem);
                let txt_r = D2D_RECT_F {
                    left: 34.0,
                    top: 0.0,
                    right: w - 84.0,
                    bottom: h,
                };
                if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None) {
                    let wide: Vec<u16> = timer_txt.encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &txt_r,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Stop button
                let stop_r = D2D_RECT_F {
                    left: w - 76.0,
                    top: 8.0,
                    right: w - 10.0,
                    bottom: h - 8.0,
                };
                let stop_bg = if self.hovered_hit == Some(RecPillHit::Stop) {
                    tokens.danger
                } else {
                    tokens.danger.with_alpha(0.84)
                };
                if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(stop_bg), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: stop_r,
                            radiusX: RADIUS_CONTROL,
                            radiusY: RADIUS_CONTROL,
                        },
                        &sb,
                    );
                }
                if let Ok(fg) = rt.CreateSolidColorBrush(
                    &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255)),
                    None,
                ) {
                    let wide: Vec<u16> = "Stop".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &stop_r,
                        &fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                self.hits.push((stop_r, RecPillHit::Stop));
            } else {
                // Finished state: "Saved MP4" + Play + Folder + Close
                let lbl_r = D2D_RECT_F {
                    left: 10.0,
                    top: 0.0,
                    right: w - 110.0,
                    bottom: h,
                };
                if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None) {
                    let wide: Vec<u16> = "Recording Saved".encode_utf16().collect();
                    rt.DrawText(
                        &wide,
                        &self.label_fmt,
                        &lbl_r,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                let btns = [
                    (RecPillHit::Play, '\u{E768}'),
                    (RecPillHit::OpenFolder, '\u{E8B7}'),
                    (RecPillHit::Close, '\u{E8BB}'),
                ];
                let mut bx = w - 104.0;
                for (hit, glyph) in btns {
                    let r = D2D_RECT_F {
                        left: bx,
                        top: 8.0,
                        right: bx + 28.0,
                        bottom: h - 8.0,
                    };
                    if self.hovered_hit == Some(hit) {
                        if let Ok(hb) =
                            rt.CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None)
                        {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: r,
                                    radiusX: 6.0,
                                    radiusY: 6.0,
                                },
                                &hb,
                            );
                        }
                    }
                    if let Ok(fb) =
                        rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                    {
                        draw_fluent_glyph(rt, &self.icon_fmt, &fb, glyph, r);
                    }
                    self.hits.push((r, hit));
                    bx += 32.0;
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    self.target = None;
                }
            }
        }
    }
}

unsafe extern "system" fn rec_pill_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_SETCURSOR => {
            unsafe {
                if let Ok(c) = LoadCursorW(None, IDC_HAND) {
                    SetCursor(c);
                    return LRESULT(1);
                }
            }
            LRESULT(1)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            REC_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.paint();
                }
            });
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let repaint = REC_STATE.with(|cell| {
                let mut b = cell.borrow_mut();
                let Some(s) = b.as_mut() else {
                    return false;
                };
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let hit = s
                    .hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, h)| *h);
                if hit != s.hovered_hit {
                    s.hovered_hit = hit;
                    return true;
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
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let action = REC_STATE.with(|cell| {
                let b = cell.borrow();
                let s = b.as_ref()?;
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let hit = s
                    .hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, h)| *h)?;
                Some((hit, s.finished_path.clone()))
            });
            if let Some((hit, path)) = action {
                match hit {
                    RecPillHit::Stop => stop_active_recording(),
                    RecPillHit::OpenFolder => {
                        if let Some(p) = path {
                            reveal_in_explorer(&p);
                        }
                        hide_rec_pill();
                    }
                    RecPillHit::Play => {
                        if let Some(p) = path {
                            launch_path(&p.to_string_lossy());
                        }
                        hide_rec_pill();
                    }
                    RecPillHit::Close => hide_rec_pill(),
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == REC_TICK_TIMER_ID {
                let (should_hide, slide_pos) = REC_STATE.with(|cell| {
                    let mut b = cell.borrow_mut();
                    let Some(s) = b.as_mut() else {
                        return (false, None);
                    };
                    let mut pos = None;
                    if s.enter_t < 1.0 {
                        s.enter_t = (s.enter_t + 0.14).min(1.0);
                        let ease = 1.0 - (1.0 - s.enter_t).powi(3);
                        let offset = ((1.0 - ease) * dip_to_px(22, s.dpi) as f32).round() as i32;
                        pos = Some((s.target_left_px, s.target_top_px - offset));
                    }
                    if s.recorder.is_some() {
                        s.pulse_phase += 0.14;
                        return (false, pos);
                    }
                    if let Some(done_at) = s.finished_at {
                        return (done_at.elapsed().as_secs() >= 7, pos);
                    }
                    (false, pos)
                });
                if let Some((lx, ty)) = slide_pos {
                    unsafe {
                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOPMOST,
                            lx,
                            ty,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                }
                if should_hide {
                    hide_rec_pill();
                } else {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
