pub mod capture;
pub mod markup;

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
    D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1HwndRenderTarget,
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
    SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetTimer, SetWindowPos, ShowWindow,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONDOWN, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, ScreenshotConfig, ScreenshotFormat};
use crate::platform::dpi::{dip_to_px, px_to_dip};
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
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

const WM_MOUSELEAVE: u32 = 0x02A3;
const THUMB_TIMER_ID: usize = 81;
const TOOLBAR_DELAY_TIMER_ID: usize = 82;

const THUMB_W_DIP: f32 = 246.0;
const THUMB_H_DIP: f32 = 158.0;
const THUMB_MARGIN_DIP: f32 = 18.0;

const TOOLBAR_W_DIP: f32 = 468.0;
const TOOLBAR_H_DIP: f32 = 62.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayMode {
    Region,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelayedAction {
    FullScreen,
    Region,
    Window,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolbarBtn {
    EntireScreen,
    Window,
    Selection,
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
}

struct OverlayState {
    hwnd: HWND,
    label_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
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
    tokens: FluentTokens,
    config: ScreenshotConfig,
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
    monitor: MonitorInfo,
    visible: bool,
    delay_secs: u8,
    countdown_remaining: u8,
    pending_action: Option<DelayedAction>,
    hovered_btn: Option<ToolbarBtn>,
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
    format: ScreenshotFormat,
    visible: bool,
    hovered: bool,
    tracking_mouse: bool,
    hovered_action: Option<ThumbAction>,
    action_hits: Vec<(D2D_RECT_F, ThumbAction)>,
    shown_at: Instant,
    timeout_ms: u32,
    copied_flash: bool,
}

thread_local! {
    static OVERLAY_STATE: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    static TOOLBAR_STATE: RefCell<Option<ToolbarState>> = const { RefCell::new(None) };
    static THUMB_STATE: RefCell<Option<ThumbState>> = const { RefCell::new(None) };
}

/// Manages macOS-style screenshot capture (Ctrl+Shift+3 / 4 / 5), floating toolbar,
/// bottom-right preview thumbnail, and lazy Quick Markup editor.
pub struct ScreenshotSurface {
    d2d: D2dContext,
}

impl ScreenshotSurface {
    pub fn init(d2d: D2dContext, state: &ShellState) -> windows::core::Result<Self> {
        let label_fmt = d2d.create_text_format_weighted(11.0, true)?;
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
            monitor: monitor.clone(),
            visible: false,
            delay_secs: 0,
            countdown_remaining: 0,
            pending_action: None,
            hovered_btn: None,
            hits: Vec::new(),
        };
        TOOLBAR_STATE.with(|cell| *cell.borrow_mut() = Some(tb_state));

        // Create hidden bottom-right thumbnail preview window
        let thumb_hwnd = create_tool_window(w!("HazelDeck_ScreenshotThumb"), thumb_wndproc)?;
        let th_state = ThumbState {
            hwnd: thumb_hwnd,
            d2d: d2d.clone(),
            label_fmt,
            icon_fmt,
            target: None,
            bitmap: None,
            dpi: monitor.dpi.max(96),
            tokens: state.tokens,
            backdrop: state.config.general.backdrop,
            monitor,
            image: None,
            saved_path: None,
            format: state.config.screenshot.format,
            visible: false,
            hovered: false,
            tracking_mouse: false,
            hovered_action: None,
            action_hits: Vec::new(),
            shown_at: Instant::now(),
            timeout_ms: state.config.screenshot.thumbnail_timeout_ms,
            copied_flash: false,
        };
        THUMB_STATE.with(|cell| *cell.borrow_mut() = Some(th_state));

        Ok(Self { d2d })
    }

    pub fn sync_config(&self, state: &ShellState) {
        TOOLBAR_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.tokens = state.tokens;
                s.backdrop = state.config.general.backdrop;
                s.config = state.config.screenshot.clone();
            }
        });
        THUMB_STATE.with(|cell| {
            if let Some(s) = cell.borrow_mut().as_mut() {
                s.tokens = state.tokens;
                s.backdrop = state.config.general.backdrop;
                s.format = state.config.screenshot.format;
                s.timeout_ms = state.config.screenshot.thumbnail_timeout_ms;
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

    /// `Ctrl+Shift+4`: Interactive region/window capture overlay (`Space` toggles Window mode).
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
            monitor,
            state.tokens,
            state.config.general.backdrop,
        );
    }

    /// `Ctrl+Shift+5`: Toggle the floating macOS-style Screenshot Toolbar.
    pub fn toggle_toolbar(&self, state: &ShellState) {
        if !state.config.screenshot.enabled {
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
                    let _ = ShowWindow(s.hwnd, SW_HIDE);
                }
                return;
            }
            s.monitor = monitor.clone();
            s.dpi = monitor.dpi.max(96);
            s.tokens = state.tokens;
            s.backdrop = state.config.general.backdrop;
            s.config = state.config.screenshot.clone();
            s.visible = true;
            s.pending_action = None;
            s.countdown_remaining = 0;

            let w_px = dip_to_px(TOOLBAR_W_DIP as i32, s.dpi);
            let h_px = dip_to_px(TOOLBAR_H_DIP as i32, s.dpi);
            let left_px = monitor.work_area.left + (monitor.work_area.width() - w_px) / 2;
            let top_px = monitor.work_area.bottom - h_px - dip_to_px(28, s.dpi);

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
                    top_px,
                    w_px,
                    h_px,
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(s.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(s.hwnd);
                let _ = InvalidateRect(s.hwnd, None, false);
            }
        });
    }
}

impl Drop for ScreenshotSurface {
    fn drop(&mut self) {
        close_overlay();
        markup::close_markup_editor();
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
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
        }
    });
}

fn hide_thumbnail() {
    THUMB_STATE.with(|cell| {
        if let Some(s) = cell.borrow_mut().as_mut() {
            s.visible = false;
            unsafe {
                let _ = KillTimer(s.hwnd, THUMB_TIMER_ID);
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
        }
    });
}

fn close_overlay() {
    let hwnd = OVERLAY_STATE.with(|cell| cell.borrow_mut().take().map(|s| s.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = ReleaseCapture();
            let _ = DestroyWindow(h);
        }
    }
}

fn start_capture_overlay(
    d2d: D2dContext,
    initial_mode: OverlayMode,
    config: ScreenshotConfig,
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

    let label_fmt = match d2d.create_text_format_weighted(12.0, true) {
        Ok(f) => f,
        Err(_) => return,
    };
    let icon_fmt = match d2d.create_icon_format(24.0) {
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
        tokens,
        config,
        active_monitor,
        backdrop,
    };

    OVERLAY_STATE.with(|cell| *cell.borrow_mut() = Some(state));

    unsafe {
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, vr.left, vr.top, vw, vh, SWP_SHOWWINDOW);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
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

    let saved_path = if cfg.auto_save {
        let dir = resolve_save_dir(&cfg.save_dir);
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
        show_thumbnail(img, saved_path, cfg, monitor, tokens, backdrop);
    }
}

fn show_thumbnail(
    img: CapturedImage,
    saved_path: Option<PathBuf>,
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
        s.format = cfg.format;
        s.bitmap = None;
        s.visible = true;
        s.hovered = false;
        s.hovered_action = None;
        s.copied_flash = cfg.copy_to_clipboard;
        s.shown_at = Instant::now();
        s.timeout_ms = cfg.thumbnail_timeout_ms;

        let w_px = dip_to_px(THUMB_W_DIP as i32, s.dpi);
        let h_px = dip_to_px(THUMB_H_DIP as i32, s.dpi);
        let margin_px = dip_to_px(THUMB_MARGIN_DIP as i32, s.dpi);
        let left_px = monitor.work_area.right - w_px - margin_px;
        let top_px = monitor.work_area.bottom - h_px - margin_px;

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
                top_px,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(s.hwnd, SW_SHOWNOACTIVATE);
            let _ = SetTimer(s.hwnd, THUMB_TIMER_ID, 200, None);
            let _ = InvalidateRect(s.hwnd, None, false);
        }
    });
}

// ---------------------------------------------------------------------------
// 1. Full-Screen Selection / Window Capture Overlay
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
        let Some(rt) = self.target.as_ref() else {
            return;
        };
        let w = self.snapshot.width as f32;
        let h = self.snapshot.height as f32;

        unsafe {
            rt.BeginDraw();
            let full = D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: w,
                bottom: h,
            };

            // Draw frozen desktop screenshot
            if let Some(bmp) = &self.bg_bitmap {
                rt.DrawBitmap(
                    bmp,
                    Some(&full),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }

            let scrim = ColorRgba {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.38,
            };
            let scrim_brush = rt.CreateSolidColorBrush(&to_d2d_color(scrim), None).ok();

            match self.mode {
                OverlayMode::Region => {
                    if self.dragging {
                        let lx = self.start_px.0.min(self.cur_px.0).max(0) as f32;
                        let ty = self.start_px.1.min(self.cur_px.1).max(0) as f32;
                        let rx = self.start_px.0.max(self.cur_px.0).min(w as i32) as f32;
                        let by = self.start_px.1.max(self.cur_px.1).min(h as i32) as f32;

                        // Dim 4 strips around the selection so the selected region stays 100% crisp
                        if let Some(sb) = &scrim_brush {
                            rt.FillRectangle(
                                &D2D_RECT_F {
                                    left: 0.0,
                                    top: 0.0,
                                    right: w,
                                    bottom: ty,
                                },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F {
                                    left: 0.0,
                                    top: by,
                                    right: w,
                                    bottom: h,
                                },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F {
                                    left: 0.0,
                                    top: ty,
                                    right: lx,
                                    bottom: by,
                                },
                                sb,
                            );
                            rt.FillRectangle(
                                &D2D_RECT_F {
                                    left: rx,
                                    top: ty,
                                    right: w,
                                    bottom: by,
                                },
                                sb,
                            );
                        }

                        // Crisp white + accent selection frame
                        if let Ok(border) = rt.CreateSolidColorBrush(
                            &to_d2d_color(ColorRgba {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 0.94,
                            }),
                            None,
                        ) {
                            rt.DrawRectangle(
                                &D2D_RECT_F {
                                    left: lx,
                                    top: ty,
                                    right: rx,
                                    bottom: by,
                                },
                                &border,
                                1.5,
                                None,
                            );
                        }

                        // Dimension pill near cursor
                        let sel_w = (rx - lx).round() as i32;
                        let sel_h = (by - ty).round() as i32;
                        let label = format!("{sel_w} × {sel_h}");
                        let pill_w = 96.0;
                        let pill_h = 26.0;
                        let px = (rx + 10.0).min(w - pill_w - 12.0).max(12.0);
                        let py = (by + 10.0).min(h - pill_h - 12.0).max(12.0);
                        self.paint_pill_badge(rt, px, py, pill_w, pill_h, &label);
                    } else {
                        if let Some(sb) = &scrim_brush {
                            rt.FillRectangle(&full, sb);
                        }
                        // Subtle crosshair guide lines
                        let cx = self.cur_px.0 as f32;
                        let cy = self.cur_px.1 as f32;
                        if let Ok(guide) = rt.CreateSolidColorBrush(
                            &to_d2d_color(ColorRgba {
                                r: 1.0,
                                g: 1.0,
                                b: 1.0,
                                a: 0.35,
                            }),
                            None,
                        ) {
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
                OverlayMode::Window => {
                    if let Some(sb) = &scrim_brush {
                        rt.FillRectangle(&full, sb);
                    }
                    if let Some(idx) = self.hovered_window_idx {
                        if let Some(win) = self.windows.get(idx) {
                            let r = D2D_RECT_F {
                                left: (win.rect.left - self.virtual_rect.left) as f32,
                                top: (win.rect.top - self.virtual_rect.top) as f32,
                                right: (win.rect.right - self.virtual_rect.left) as f32,
                                bottom: (win.rect.bottom - self.virtual_rect.top) as f32,
                            };
                            // Highlighted window tint (macOS blue glass highlight)
                            if let Ok(tint) = rt.CreateSolidColorBrush(
                                &to_d2d_color(self.tokens.accent.with_alpha(0.24)),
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
                                &to_d2d_color(self.tokens.accent.with_alpha(0.95)),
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
                            // Centered camera icon badge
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

            // Bottom-center instruction hint pill on the active monitor
            let hint = match self.mode {
                OverlayMode::Region => {
                    "Drag to capture selection  ·  Space: Window mode  ·  Esc: Cancel"
                }
                OverlayMode::Window => {
                    "Click a window to capture with shadow  ·  Space: Selection mode  ·  Esc: Cancel"
                }
            };
            let mon_cx = ((self.active_monitor.bounds.left + self.active_monitor.bounds.right) / 2
                - self.virtual_rect.left) as f32;
            let mon_bottom = (self.active_monitor.bounds.bottom - self.virtual_rect.top) as f32;
            let hint_w = 460.0;
            self.paint_pill_badge(rt, mon_cx - hint_w * 0.5, mon_bottom - 58.0, hint_w, 32.0, hint);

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
            let is_win = OVERLAY_STATE.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .map(|s| s.mode == OverlayMode::Window)
                    .unwrap_or(false)
            });
            unsafe {
                let id = if is_win { IDC_HAND } else { IDC_CROSS };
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
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            OVERLAY_STATE.with(|cell| {
                if let Some(s) = cell.borrow_mut().as_mut() {
                    s.cur_px = (x, y);
                    if s.mode == OverlayMode::Window {
                        s.update_hovered_window(x, y);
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
            let capture_window_result = OVERLAY_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return None;
                };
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
                                return Some((
                                    final_img,
                                    s.config.clone(),
                                    s.active_monitor.clone(),
                                    s.tokens,
                                    s.backdrop,
                                ));
                            }
                        }
                    }
                    return None;
                }
                s.dragging = true;
                s.start_px = (x, y);
                s.cur_px = (x, y);
                None
            });

            if let Some((img, cfg, mon, tokens, backdrop)) = capture_window_result {
                close_overlay();
                finalize_capture(img, &cfg, &mon, tokens, backdrop);
            } else {
                unsafe {
                    let _ = SetCapture(hwnd);
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as i32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let captured = OVERLAY_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(s) = borrow.as_mut() else {
                    return None;
                };
                if !s.dragging {
                    return None;
                }
                s.dragging = false;
                s.cur_px = (x, y);
                let lx = s.start_px.0.min(x).max(0) as u32;
                let ty = s.start_px.1.min(y).max(0) as u32;
                let rx = s.start_px.0.max(x).min(s.snapshot.width as i32) as u32;
                let by = s.start_px.1.max(y).min(s.snapshot.height as i32) as u32;
                let w = rx.saturating_sub(lx);
                let h = by.saturating_sub(ty);
                if w < 4 || h < 4 {
                    return None;
                }
                crop_captured_image(&s.snapshot, lx, ty, w, h).map(|img| {
                    (
                        img,
                        s.config.clone(),
                        s.active_monitor.clone(),
                        s.tokens,
                        s.backdrop,
                    )
                })
            });
            unsafe {
                let _ = ReleaseCapture();
            }
            if let Some((img, cfg, mon, tokens, backdrop)) = captured {
                close_overlay();
                finalize_capture(img, &cfg, &mon, tokens, backdrop);
            } else {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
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
// 2. Floating Interactive Capture Toolbar (Ctrl+Shift+5)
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
                let msg = format!("Capturing in {}s…  (Esc to cancel)", self.countdown_remaining);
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

            let items: [(ToolbarBtn, char, &str, bool); 9] = [
                (ToolbarBtn::EntireScreen, '\u{E7F4}', "Screen", false),
                (ToolbarBtn::Window, '\u{E737}', "Window", false),
                (ToolbarBtn::Selection, '\u{EF20}', "Area", false),
                (ToolbarBtn::TimerCycle, '\u{E916}', timer_label, self.delay_secs > 0),
                (ToolbarBtn::ToggleCursor, '\u{E8B0}', "Cursor", self.config.include_cursor),
                (ToolbarBtn::ToggleShadow, '\u{E790}', "Shadow", self.config.window_shadow),
                (ToolbarBtn::ToggleClipboard, '\u{E8C8}', "Clip", self.config.copy_to_clipboard),
                (ToolbarBtn::OpenFolder, '\u{E8B7}', "Folder", false),
                (ToolbarBtn::Close, '\u{E8BB}', "Close", false),
            ];

            let pad = 10.0;
            let gap = 4.0;
            let btn_w = (w - pad * 2.0 - gap * (items.len() as f32 - 1.0)) / items.len() as f32;
            let mut x = pad;

            for (btn, glyph, label, active) in items {
                let r = D2D_RECT_F {
                    left: x,
                    top: 7.0,
                    right: x + btn_w,
                    bottom: h - 7.0,
                };
                let hovered = self.hovered_btn == Some(btn);
                let bg = if active {
                    tokens.accent.with_alpha(0.24)
                } else if hovered {
                    tokens.hover_fill
                } else {
                    ColorRgba {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: 0.0,
                    }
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
                let fg_col = if active {
                    tokens.accent
                } else {
                    tokens.text_primary
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg_col), None) {
                    let icon_r = D2D_RECT_F {
                        left: r.left,
                        top: r.top + 3.0,
                        right: r.right,
                        bottom: r.top + 27.0,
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
                self.hits.push((r, btn));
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
                s.monitor.clone(),
                s.tokens,
                s.backdrop,
            )
        })
    });
    hide_toolbar();
    let Some((d2d, cfg, monitor, tokens, backdrop)) = ctx else {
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
            start_capture_overlay(d2d, OverlayMode::Region, cfg, monitor, tokens, backdrop);
        }
        DelayedAction::Window => {
            start_capture_overlay(d2d, OverlayMode::Window, cfg, monitor, tokens, backdrop);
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
                    ToolbarBtn::EntireScreen | ToolbarBtn::Window | ToolbarBtn::Selection => {
                        let act = match btn {
                            ToolbarBtn::EntireScreen => DelayedAction::FullScreen,
                            ToolbarBtn::Window => DelayedAction::Window,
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
            if wparam.0 == TOOLBAR_DELAY_TIMER_ID {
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
// 3. Floating Bottom-Right Preview Thumbnail (macOS-style)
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

            // Preview image area
            let img_pad = 8.0;
            let footer_h = 30.0;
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
            }

            // Bottom action bar: quick icons + info
            let bar_top = h - footer_h - 4.0;
            let actions = [
                (ThumbAction::Markup, '\u{E70F}'), // Edit/Markup
                (ThumbAction::Copy, '\u{E8C8}'),   // Copy
                (ThumbAction::Reveal, '\u{E8B7}'), // Show in Folder
                (ThumbAction::Delete, '\u{E74D}'), // Delete
            ];
            let mut rx = w - 10.0;
            for (act, glyph) in actions.into_iter().rev() {
                let r = D2D_RECT_F {
                    left: rx - 28.0,
                    top: bar_top,
                    right: rx,
                    bottom: bar_top + 26.0,
                };
                let hovered = self.hovered_action == Some(act);
                if hovered {
                    let bg = if act == ThumbAction::Delete {
                        tokens.danger_soft
                    } else {
                        tokens.hover_fill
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
                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None) {
                    draw_fluent_glyph(rt, &self.icon_fmt, &fb, glyph, r);
                }
                self.action_hits.push((r, act));
                rx -= 30.0;
            }

            // Left footer caption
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
            if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None) {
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
                s.shown_at = Instant::now(); // Pause auto-dismiss while hovering
                let x = px_to_dip(x_px, s.dpi);
                let y = px_to_dip(y_px, s.dpi);
                let hit = s
                    .action_hits
                    .iter()
                    .find(|(r, _)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom)
                    .map(|(_, a)| *a);
                let changed = hit != s.hovered_action;
                s.hovered_action = hit;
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
                    ScreenshotFormat,
                    MonitorInfo,
                    FluentTokens,
                    BackdropMode,
                ),
                Copied,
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
                        ThumbClick::Copied
                    }
                    Some(ThumbAction::Reveal) => {
                        if let Some(p) = &s.saved_path {
                            reveal_in_explorer(p);
                        }
                        ThumbClick::Revealed
                    }
                    Some(ThumbAction::Delete) => {
                        if let Some(p) = s.saved_path.take() {
                            let _ = fs::remove_file(p);
                        }
                        ThumbClick::Deleted
                    }
                    Some(ThumbAction::Markup) | None => {
                        if let Some(img) = s.image.clone() {
                            ThumbClick::OpenMarkup(
                                s.d2d.clone(),
                                img,
                                s.saved_path.clone(),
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
                ThumbClick::OpenMarkup(d2d, img, path, fmt, mon, tokens, backdrop) => {
                    hide_thumbnail();
                    markup::open_markup_editor(d2d, img, path, fmt, &mon, tokens, backdrop);
                }
                ThumbClick::Copied => unsafe {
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
            if wparam.0 == THUMB_TIMER_ID {
                let expired = THUMB_STATE.with(|cell| {
                    cell.borrow().as_ref().map_or(false, |s| {
                        s.visible
                            && !s.hovered
                            && s.shown_at.elapsed().as_millis() as u32 >= s.timeout_ms
                    })
                });
                if expired {
                    hide_thumbnail();
                }
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
