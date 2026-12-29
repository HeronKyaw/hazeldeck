use std::cell::RefCell;
use std::collections::HashMap;
use std::mem::size_of;
use std::path::Path;
use std::time::{Duration, Instant};

use tracing::{debug, info, warn};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{
    BOOL, COLORREF, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_GRADIENT_STOP, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
    D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_EXTEND_MODE_CLAMP, D2D1_GAMMA_2_2,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, ID2D1Bitmap, ID2D1DCRenderTarget,
    ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, BeginPaint,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EndPaint,
    HBITMAP, HDC, HGDIOBJ, InvalidateRect, PAINTSTRUCT, SelectObject,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IPersistFile, STGM_READ};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
    VK_LBUTTON,
};
use windows::Win32::UI::Shell::{
    ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS, APPBARDATA,
    DragAcceptFiles, DragFinish, DragQueryFileW, DragQueryPoint, HDROP, IShellLinkW,
    SHAppBarMessage, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ChangeWindowMessageFilterEx, CreateWindowExW, DefWindowProcW, DestroyWindow, EnumWindows,
    GWL_EXSTYLE, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IDC_ARROW, IsIconic,
    IsWindowVisible, KillTimer, LoadCursorW, MSGFLT_ALLOW, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer, SetWindowPos,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_CAPTURECHANGED, WM_COPYDATA,
    WM_DROPFILES, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_PAINT,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSW, WS_EX_ACCEPTFILES, WS_EX_APPWINDOW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::{HSTRING, Interface, w};

use crate::config::{BackdropMode, DockEdge, SurfacePlacement, TaskbarMode};
use crate::ipc::{EventBus, IconData, ShellEvent, UiAction};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::platform::win_events::{
    activate_window, extract_package_family_name, launch_path, launch_path_with_args,
    minimize_window, move_paths_to_recycle_bin, query_recycle_bin,
    resolve_apps_folder_display_name,
};
use crate::state::ShellState;
use crate::state::icons::{dpi_to_bucket, render_recycle_bin_icon_bgra};

use super::anim::{AnimClock, Spring};
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::dock_menu::{DockContextMenu, MenuAction, MenuEntry};
use super::folder_stack::{FolderStackPopup, expand_env_path};
use super::preview::PreviewPopup;
use super::theme::{
    ColorRgba, FluentTokens, apply_dwm_surface_style, extract_album_accent, paint_glass_frame,
};
use super::topbar::pretty_app_name;

const WM_MOUSELEAVE: u32 = 0x02A3;
const WM_COPYGLOBALDATA: u32 = 0x0049;
const WM_APP_DOCK_APPBAR: u32 = WM_APP + 21;
const DOCK_HOVER_TIMER_ID: usize = 20;
const DOCK_LEAVE_TIMER_ID: usize = 21;
const DOCK_ANIM_TIMER_ID: usize = 22;
const DOCK_BOTTOM_MARGIN_DIP: i32 = 10;
const DOCK_PAD_X_DIP: f32 = 14.0;
const DOCK_ITEM_GAP_DIP: f32 = 10.0;
const DOCK_DIVIDER_GAP_DIP: f32 = 26.0;
const DOCK_UNPIN_OFF_DIP: f32 = 12.0;
const DOCK_INDICATOR_PAD_DIP: f32 = 10.0;
const DOCK_MAX_MAG_SCALE: f32 = 1.55;

#[derive(Debug, Clone)]
struct DockItem {
    app_key: String,
    label: String,
    exe_path: String,
    launch_args: Option<String>,
    working_dir: Option<String>,
    is_pinned: bool,
    is_active: bool,
    is_recycle_bin: bool,
    is_folder: bool,
    unread_count: usize,
    progress: Option<f32>,
    windows: Vec<(isize, String)>,
    icon_bgra: Option<IconData>,
    rect_dip: (f32, f32, f32, f32),
}

/// Offscreen 32-bit premultiplied BGRA surface for per-pixel transparent `WS_EX_LAYERED`
/// icon overlay rendering via Direct2D `ID2D1DCRenderTarget` + `UpdateLayeredWindow`.
struct LayeredSurface {
    mem_dc: HDC,
    dib: HBITMAP,
    old_obj: HGDIOBJ,
    width_px: u32,
    height_px: u32,
    target: Option<ID2D1DCRenderTarget>,
}

impl LayeredSurface {
    fn new() -> Self {
        Self {
            mem_dc: HDC::default(),
            dib: HBITMAP::default(),
            old_obj: HGDIOBJ::default(),
            width_px: 0,
            height_px: 0,
            target: None,
        }
    }

    fn release_dib(&mut self) {
        unsafe {
            if !self.mem_dc.0.is_null() {
                if !self.old_obj.0.is_null() {
                    let _ = SelectObject(self.mem_dc, self.old_obj);
                    self.old_obj = HGDIOBJ::default();
                }
                if !self.dib.0.is_null() {
                    let _ = DeleteObject(self.dib);
                    self.dib = HBITMAP::default();
                }
                let _ = DeleteDC(self.mem_dc);
                self.mem_dc = HDC::default();
            }
        }
        self.width_px = 0;
        self.height_px = 0;
    }

    fn ensure_size(&mut self, width_px: u32, height_px: u32) -> bool {
        let w = width_px.max(1);
        let h = height_px.max(1);
        if !self.mem_dc.0.is_null() && self.width_px == w && self.height_px == h {
            return true;
        }
        self.release_dib();
        unsafe {
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() {
                return false;
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w as i32,
                    biHeight: -(h as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let Ok(dib) = CreateDIBSection(dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return false;
            };
            if dib.0.is_null() {
                let _ = DeleteDC(dc);
                return false;
            }
            let old_obj = SelectObject(dc, dib);
            self.mem_dc = dc;
            self.dib = dib;
            self.old_obj = old_obj;
            self.width_px = w;
            self.height_px = h;
        }
        true
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        self.target = None;
        self.release_dib();
    }
}

#[derive(Debug, Clone, Copy)]
struct IconStyleInfo {
    accent: ColorRgba,
    full_bleed: bool,
}

/// Detects whether a decoded BGRA icon is already a full-bleed opaque tile (e.g. Store/UWP
/// or macOS-style squircle) by sampling all four corner regions at a 20% inset (inside the
/// rounded corner radius).
fn is_icon_full_bleed(w: u32, h: u32, bgra: &[u8]) -> bool {
    if w < 8 || h < 8 || bgra.len() < (w * h * 4) as usize {
        return false;
    }
    let ix = ((w as f32) * 0.20).round() as u32;
    let iy = ((h as f32) * 0.20).round() as u32;
    let corners = [
        (ix, iy),
        (w.saturating_sub(1 + ix), iy),
        (ix, h.saturating_sub(1 + iy)),
        (w.saturating_sub(1 + ix), h.saturating_sub(1 + iy)),
    ];
    for (cx, cy) in corners {
        let mut alpha_sum = 0.0_f32;
        let mut count = 0.0_f32;
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let x = (cx as i32 + dx).clamp(0, w as i32 - 1) as usize;
                let y = (cy as i32 + dy).clamp(0, h as i32 - 1) as usize;
                let off = (y * w as usize + x) * 4;
                alpha_sum += bgra[off + 3] as f32 / 255.0;
                count += 1.0;
            }
        }
        if count == 0.0 || (alpha_sum / count) < 0.80 {
            return false;
        }
    }
    true
}

struct DockInstance {
    /// Per-pixel transparent `WS_EX_LAYERED` overlay HWND for icons & interaction (owns timers/AppBar).
    hwnd: HWND,
    /// Fixed-thickness DWM Acrylic glass pill HWND positioned directly behind `hwnd`.
    bg_hwnd: HWND,
    appbar_registered: bool,
    appbar_reserved_px: i32,
    appbar_edge: DockEdge,
    edge: DockEdge,
    monitor: MonitorInfo,
    /// Overlay window dimensions (includes breakout headroom for magnified icons).
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    /// Fixed-thickness glass pill dimensions (never grows vertically on hover for Bottom dock).
    bg_width_px: u32,
    bg_height_px: u32,
    bg_width_dip: f32,
    bg_height_dip: f32,
    base_dock_thick_dip: f32,
    base_bottom_px: i32,
    base_left_px: i32,
    base_right_px: i32,
    left_px: i32,
    top_px: i32,
    rest_left_px: i32,
    rest_top_px: i32,
    bg_left_px: i32,
    bg_top_px: i32,
    bg_rest_left_px: i32,
    bg_rest_top_px: i32,
    /// Stable unmagnified item centers relative to dock center (prevents magnification feedback jitter).
    rest_centers_from_center: Vec<f32>,
    visible: bool,
    last_dark: bool,
    last_backdrop: BackdropMode,
    corner_radius_dip: f32,
    item_gap_dip: f32,
    hover_delay_ms: u32,
    magnification: bool,
    magnification_scale: f32,
    auto_hide: bool,
    smart_auto_hide: bool,
    occluded: bool,
    hidden_for_autohide: bool,
    /// Smooth spring for auto-hide slide animation: 0.0 = revealed, 1.0 = tucked at screen edge.
    hide_progress: Spring,
    show_running_divider: bool,
    icon_size_dip: f32,
    tokens: FluentTokens,
    items: Vec<DockItem>,
    scales: Vec<Spring>,
    bounces: Vec<Spring>,
    hover_alphas: Vec<Spring>,
    anim_clock: AnimClock,
    anim_running: bool,
    hovered_idx: Option<usize>,
    pressed_idx: Option<usize>,
    drag_source_idx: Option<usize>,
    drag_start_dip: (f32, f32),
    drag_cursor_x_dip: f32,
    drag_cursor_y_dip: f32,
    drag_active: bool,
    drag_target_idx: Option<usize>,
    mouse_inside: bool,
    bg_target: Option<ID2D1HwndRenderTarget>,
    overlay: LayeredSurface,
    /// Cached GPU bitmaps keyed by app_key for the overlay DC render target.
    bitmaps: HashMap<String, ID2D1Bitmap>,
    /// Cached dominant accent & full-bleed analysis per app_key for Adaptive Tinted squircles.
    icon_styles: HashMap<String, IconStyleInfo>,
}

struct DockShared {
    d2d: D2dContext,
    bus: EventBus,
    monogram_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    folder_icon_fmt: IDWriteTextFormat,
    instances: HashMap<isize, DockInstance>,
    bg_to_overlay: HashMap<isize, isize>,
}

thread_local! {
    static DOCK_STATE: RefCell<Option<DockShared>> = const { RefCell::new(None) };
    static LNK_TARGET_CACHE: RefCell<HashMap<String, Option<String>>> = RefCell::new(HashMap::new());
    /// Brief grace state `(deadline, preexisting_explorer_hwnds)` after clicking Recycle Bin so
    /// brand-new `explorer.exe` windows (which briefly start as "", "Home", "File Explorer", etc.
    /// on Windows 11) never flash a phantom Explorer icon and flicker the dock width.
    static RECYCLE_BIN_LAUNCH_STATE: RefCell<Option<(Instant, Vec<isize>)>> = const { RefCell::new(None) };
}

/// Manages per-monitor floating Fluent Dock pills with pins, drag-to-pin, and DWM previews.
pub struct DockManager;

impl DockManager {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let monogram_fmt = d2d.create_text_format_weighted(15.0, true)?;
        let badge_fmt = d2d.create_text_format_weighted(10.0, true)?;
        let folder_icon_fmt = d2d.create_icon_format(24.0)?;
        unsafe {
            let _ = monogram_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = monogram_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = badge_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dock_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Dock"),
            ..Default::default()
        };
        let bg_wc = WNDCLASSW {
            lpfnWndProc: Some(dock_bg_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_DockBg"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
            RegisterClassW(&bg_wc);
        }

        DOCK_STATE.with(|cell| {
            *cell.borrow_mut() = Some(DockShared {
                d2d,
                bus,
                monogram_fmt,
                badge_fmt,
                folder_icon_fmt,
                instances: HashMap::new(),
                bg_to_overlay: HashMap::new(),
            });
        });

        let mgr = Self;
        mgr.sync_monitors_and_state(state);
        Ok(mgr)
    }

    pub fn sync_monitors_and_state(&self, state: &ShellState) {
        let active_mon_id =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
                .map(|m| m.id.clone());

        let desired_monitors: Vec<&MonitorInfo> = state
            .monitors
            .iter()
            .filter(|m| should_show_dock_on(m, active_mon_id.as_deref(), state))
            .collect();

        DOCK_STATE.with(|cell| {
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
                    shared.bg_to_overlay.remove(&(inst.bg_hwnd.0 as isize));
                    if inst.appbar_registered {
                        unregister_bottom_appbar(inst.hwnd);
                    }
                    unsafe {
                        let _ = KillTimer(inst.hwnd, DOCK_HOVER_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, DOCK_LEAVE_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, DOCK_ANIM_TIMER_ID);
                        let _ = DestroyWindow(inst.bg_hwnd);
                        let _ = DestroyWindow(inst.hwnd);
                    }
                }
            }

            let icon_size = state.config.dock.icon_size_dip as f32;
            let dock_thick_dip = (state.config.monitors.dock_height_dip as f32).max(icon_size + 18.0);
            let item_gap_dip = state.config.theme.dock_spacing_dip.clamp(4.0, 24.0);
            let corner_radius_dip = state.config.theme.corner_radius_dip.clamp(0.0, 24.0);
            let taskbar_hidden =
                state.config.taskbar.effective_mode() == TaskbarMode::HiddenWithAppbar;
            let want_appbar = taskbar_hidden
                && !state.config.dock.auto_hide
                && !state.config.dock.smart_auto_hide;

            let mut repaint_hwnds: Vec<HWND> = Vec::new();
            for mon in desired_monitors {
                let edge = state
                    .config
                    .monitors
                    .find_override(&mon.id, &mon.gdi_name)
                    .and_then(|ov| ov.dock_edge)
                    .unwrap_or(state.config.monitors.dock_edge);
                let vertical = is_vertical_edge(edge);
                let show_div = state.config.dock.show_running_divider;
                let items = build_dock_items(
                    state,
                    mon.dpi,
                    icon_size,
                    dock_thick_dip,
                    item_gap_dip,
                    show_div,
                    edge,
                );
                let item_count = items.len().max(1);
                let extra_div = (count_dividers(&items, show_div) as f32)
                    * (DOCK_DIVIDER_GAP_DIP - item_gap_dip).max(0.0);
                let major_dip = (DOCK_PAD_X_DIP * 2.0
                    + (item_count as f32) * icon_size
                    + ((item_count.saturating_sub(1)) as f32) * item_gap_dip
                    + extra_div)
                    .max(icon_size + DOCK_PAD_X_DIP * 2.0);

                let (width_dip, height_dip) = if vertical {
                    (dock_thick_dip, major_dip)
                } else {
                    (major_dip, dock_thick_dip)
                };

                let width_px = dip_to_px(width_dip.ceil() as i32, mon.dpi).max(1);
                let height_px = dip_to_px(height_dip.ceil() as i32, mon.dpi).max(1);
                let margin_px = dip_to_px(DOCK_BOTTOM_MARGIN_DIP, mon.dpi);
                let reserve_px = if vertical {
                    width_px + margin_px * 2
                } else {
                    height_px + margin_px * 2
                };
                let (left_px, top_px) = match edge {
                    DockEdge::Bottom => {
                        let l = mon.bounds.left + (mon.bounds.width() - width_px) / 2;
                        let t = if taskbar_hidden {
                            mon.bounds.bottom - height_px - margin_px
                        } else {
                            mon.work_area.bottom - height_px - margin_px
                        };
                        (l, t)
                    }
                    DockEdge::Left => {
                        let l = mon.bounds.left + margin_px;
                        let t = mon.work_area.top + (mon.work_area.height() - height_px) / 2;
                        (l, t)
                    }
                    DockEdge::Right => {
                        let l = mon.bounds.right - width_px - margin_px;
                        let t = mon.work_area.top + (mon.work_area.height() - height_px) / 2;
                        (l, t)
                    }
                };
                let is_fullscreen = state.is_monitor_fullscreen(mon);
                let dock_rest_rect = match edge {
                    DockEdge::Bottom => RECT {
                        left: left_px,
                        top: top_px,
                        right: left_px + width_px,
                        bottom: mon.bounds.bottom,
                    },
                    DockEdge::Left => RECT {
                        left: mon.bounds.left,
                        top: top_px,
                        right: left_px + width_px,
                        bottom: top_px + height_px,
                    },
                    DockEdge::Right => RECT {
                        left: left_px,
                        top: top_px,
                        right: mon.bounds.right,
                        bottom: top_px + height_px,
                    },
                };
                let occluded = if state.config.dock.smart_auto_hide && !is_fullscreen {
                    is_dock_occluded_on_monitor(mon, dock_rest_rect)
                } else {
                    false
                };

                let base_bottom_px = if taskbar_hidden {
                    mon.bounds.bottom - margin_px
                } else {
                    mon.work_area.bottom - margin_px
                };
                let base_left_px = mon.bounds.left + margin_px;
                let base_right_px = mon.bounds.right - margin_px;

                let existing_key = shared
                    .instances
                    .iter()
                    .find(|(_, inst)| inst.monitor.id == mon.id)
                    .map(|(&k, _)| k);

                let hwnd_key = if let Some(k) = existing_key {
                    k
                } else {
                    match (
                        create_dock_bg_hwnd(
                            left_px,
                            top_px,
                            width_px,
                            height_px,
                            state.tokens.is_dark,
                            state.config.general.backdrop,
                        ),
                        create_dock_overlay_hwnd(left_px, top_px, width_px, height_px),
                    ) {
                        (Ok(bg_hwnd), Ok(hwnd)) => {
                            let raw = hwnd.0 as isize;
                            let bg_raw = bg_hwnd.0 as isize;
                            let mut inst = DockInstance {
                                hwnd,
                                bg_hwnd,
                                appbar_registered: false,
                                appbar_reserved_px: 0,
                                appbar_edge: edge,
                                edge,
                                monitor: mon.clone(),
                                width_px: width_px as u32,
                                height_px: height_px as u32,
                                width_dip,
                                height_dip,
                                bg_width_px: width_px as u32,
                                bg_height_px: height_px as u32,
                                bg_width_dip: width_dip,
                                bg_height_dip: height_dip,
                                base_dock_thick_dip: dock_thick_dip,
                                base_bottom_px,
                                base_left_px,
                                base_right_px,
                                left_px,
                                top_px,
                                rest_left_px: left_px,
                                rest_top_px: top_px,
                                bg_left_px: left_px,
                                bg_top_px: top_px,
                                bg_rest_left_px: left_px,
                                bg_rest_top_px: top_px,
                                rest_centers_from_center: Vec::new(),
                                visible: false,
                                last_dark: state.tokens.is_dark,
                                last_backdrop: state.config.general.backdrop,
                                corner_radius_dip,
                                item_gap_dip,
                                hover_delay_ms: state.config.dock.hover_preview_delay_ms,
                                magnification: state.config.dock.magnification,
                                magnification_scale: state.config.dock.magnification_scale,
                                auto_hide: state.config.dock.auto_hide,
                                smart_auto_hide: state.config.dock.smart_auto_hide,
                                occluded,
                                hidden_for_autohide: false,
                                hide_progress: Spring::smooth(0.0),
                                show_running_divider: state.config.dock.show_running_divider,
                                icon_size_dip: icon_size,
                                tokens: state.tokens,
                                scales: vec![Spring::snappy(1.0); items.len()],
                                bounces: vec![Spring::new(0.0, 260.0, 32.0); items.len()],
                                hover_alphas: vec![Spring::snappy(0.0); items.len()],
                                anim_clock: AnimClock::new(),
                                anim_running: false,
                                items: items.clone(),
                                hovered_idx: None,
                                pressed_idx: None,
                                drag_source_idx: None,
                                drag_start_dip: (0.0, 0.0),
                                drag_cursor_x_dip: 0.0,
                                drag_cursor_y_dip: 0.0,
                                drag_active: false,
                                drag_target_idx: None,
                                mouse_inside: false,
                                bg_target: None,
                                overlay: LayeredSurface::new(),
                                bitmaps: HashMap::new(),
                                icon_styles: HashMap::new(),
                            };
                            recompute_layout(&mut inst);
                            shared.bg_to_overlay.insert(bg_raw, raw);
                            shared.instances.insert(raw, inst);
                            raw
                        }
                        (bg_res, ov_res) => {
                            if let Ok(h) = bg_res {
                                unsafe {
                                    let _ = DestroyWindow(h);
                                }
                            }
                            if let Ok(h) = ov_res {
                                unsafe {
                                    let _ = DestroyWindow(h);
                                }
                            }
                            warn!(monitor = %mon.id, "failed to create Dock HWNDs");
                            continue;
                        }
                    }
                };

                if let Some(inst) = shared.instances.get_mut(&hwnd_key) {
                    let monitor_bounds_changed =
                        inst.monitor.bounds != mon.bounds || inst.edge != edge;
                    let prev_bg_rect = (
                        inst.bg_left_px,
                        inst.bg_top_px,
                        inst.bg_width_px,
                        inst.bg_height_px,
                    );

                    // Preserve spring animations & interaction indices by app_key so adding/removing
                    // or focusing apps never snaps magnified icons back to 1.0x.
                    let hovered_key = inst
                        .hovered_idx
                        .and_then(|i| inst.items.get(i))
                        .map(|it| it.app_key.clone());
                    let pressed_key = inst
                        .pressed_idx
                        .and_then(|i| inst.items.get(i))
                        .map(|it| it.app_key.clone());
                    let drag_src_key = inst
                        .drag_source_idx
                        .and_then(|i| inst.items.get(i))
                        .map(|it| it.app_key.clone());
                    let mut old_springs: HashMap<String, (Spring, Spring, Spring)> =
                        HashMap::with_capacity(inst.items.len());
                    for (i, old_it) in inst.items.iter().enumerate() {
                        let sc = inst.scales.get(i).copied().unwrap_or_else(|| Spring::snappy(1.0));
                        let bn = inst
                            .bounces
                            .get(i)
                            .copied()
                            .unwrap_or_else(|| Spring::new(0.0, 260.0, 32.0));
                        let ha = inst
                            .hover_alphas
                            .get(i)
                            .copied()
                            .unwrap_or_else(|| Spring::snappy(0.0));
                        old_springs.insert(old_it.app_key.clone(), (sc, bn, ha));
                    }

                    let mut new_scales = Vec::with_capacity(items.len());
                    let mut new_bounces = Vec::with_capacity(items.len());
                    let mut new_hover_alphas = Vec::with_capacity(items.len());
                    for it in &items {
                        if let Some((sc, bn, ha)) = old_springs.remove(&it.app_key) {
                            new_scales.push(sc);
                            new_bounces.push(bn);
                            new_hover_alphas.push(ha);
                        } else {
                            new_scales.push(Spring::snappy(1.0));
                            new_bounces.push(Spring::new(0.0, 260.0, 32.0));
                            new_hover_alphas.push(Spring::snappy(0.0));
                        }
                    }

                    inst.edge = edge;
                    inst.monitor = mon.clone();
                    inst.base_dock_thick_dip = dock_thick_dip;
                    inst.base_bottom_px = base_bottom_px;
                    inst.base_left_px = base_left_px;
                    inst.base_right_px = base_right_px;
                    inst.corner_radius_dip = corner_radius_dip;
                    inst.item_gap_dip = item_gap_dip;
                    inst.hover_delay_ms = state.config.dock.hover_preview_delay_ms;
                    inst.magnification = state.config.dock.magnification;
                    inst.magnification_scale = state.config.dock.magnification_scale;
                    inst.auto_hide = state.config.dock.auto_hide;
                    inst.smart_auto_hide = state.config.dock.smart_auto_hide;
                    inst.occluded = occluded;
                    inst.show_running_divider = state.config.dock.show_running_divider;
                    inst.icon_size_dip = icon_size;
                    inst.tokens = state.tokens;
                    inst.scales = new_scales;
                    inst.bounces = new_bounces;
                    inst.hover_alphas = new_hover_alphas;
                    inst.items = items;
                    inst.hovered_idx = hovered_key
                        .as_deref()
                        .and_then(|k| inst.items.iter().position(|it| it.app_key == k));
                    inst.pressed_idx = pressed_key
                        .as_deref()
                        .and_then(|k| inst.items.iter().position(|it| it.app_key == k));
                    inst.drag_source_idx = drag_src_key
                        .as_deref()
                        .and_then(|k| inst.items.iter().position(|it| it.app_key == k));
                    if inst.drag_source_idx.is_none() {
                        inst.drag_active = false;
                        inst.drag_target_idx = None;
                    }

                    // Recompute live layout using preserved springs so magnification never snaps!
                    recompute_layout(inst);

                    // If mouse is currently over the dock and items changed, smoothly re-target scales.
                    if inst.mouse_inside
                        && inst.magnification
                        && !inst.drag_active
                        && inst.hide_progress.value <= 0.25
                    {
                        let mut pt = POINT::default();
                        if unsafe { GetCursorPos(&mut pt).is_ok() } {
                            let x_dip = ((pt.x - inst.left_px) as f32) * 96.0
                                / (inst.monitor.dpi.max(96) as f32);
                            let y_dip = ((pt.y - inst.top_px) as f32) * 96.0
                                / (inst.monitor.dpi.max(96) as f32);
                            update_magnification_targets(inst, x_dip, y_dip);
                            if !inst.anim_running
                                && inst.scales.iter().any(|s| !s.is_settled())
                            {
                                inst.anim_running = true;
                                inst.anim_clock.reset();
                                unsafe {
                                    let _ = SetTimer(inst.hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                                }
                            }
                        }
                    }

                    if inst.last_dark != state.tokens.is_dark
                        || inst.last_backdrop != state.config.general.backdrop
                    {
                        inst.last_dark = state.tokens.is_dark;
                        inst.last_backdrop = state.config.general.backdrop;
                        let eff_backdrop = match inst.last_backdrop {
                            BackdropMode::Mica => BackdropMode::Acrylic,
                            other => other,
                        };
                        apply_dwm_surface_style(inst.bg_hwnd, inst.last_dark, eff_backdrop);
                    }

                    // Manage AppBar reservation for Bottom / Left / Right edges.
                    if want_appbar && !is_fullscreen {
                        if !inst.appbar_registered {
                            inst.appbar_registered = register_and_position_dock_appbar(
                                inst.hwnd,
                                edge,
                                mon,
                                reserve_px,
                            );
                            inst.appbar_reserved_px = reserve_px;
                            inst.appbar_edge = edge;
                        } else if inst.appbar_reserved_px != reserve_px
                            || inst.appbar_edge != edge
                            || monitor_bounds_changed
                        {
                            position_dock_appbar(inst.hwnd, edge, mon, reserve_px);
                            inst.appbar_reserved_px = reserve_px;
                            inst.appbar_edge = edge;
                        }
                    } else if inst.appbar_registered {
                        unregister_bottom_appbar(inst.hwnd);
                        inst.appbar_registered = false;
                        inst.appbar_reserved_px = 0;
                    }

                    if is_fullscreen || inst.items.is_empty() {
                        if inst.visible {
                            unsafe {
                                let _ = ShowWindow(inst.bg_hwnd, SW_HIDE);
                                let _ = ShowWindow(inst.hwnd, SW_HIDE);
                            }
                            inst.visible = false;
                        }
                    } else {
                        let want_autohide =
                            inst.auto_hide || (inst.smart_auto_hide && inst.occluded);
                        let currently_revealed = inst.visible
                            && !inst.hidden_for_autohide
                            && inst.hide_progress.target < 0.5;
                        let keep_revealed = inst.mouse_inside
                            || inst.drag_active
                            || PreviewPopup::is_mouse_inside()
                            || (currently_revealed && cursor_in_dock_zone(inst));
                        let should_tuck = want_autohide && !keep_revealed;
                        let target_hide = if should_tuck { 1.0 } else { 0.0 };
                        inst.hidden_for_autohide = should_tuck;
                        if !inst.visible {
                            // First show: snap directly to tucked/revealed state without startup slide.
                            inst.hide_progress.snap(target_hide);
                        } else if (inst.hide_progress.target - target_hide).abs() > 0.001 {
                            inst.hide_progress.set_target(target_hide);
                            if !inst.anim_running {
                                inst.anim_running = true;
                                inst.anim_clock.reset();
                                unsafe {
                                    let _ = SetTimer(inst.hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                                }
                            }
                        }
                        let (dx, dy) = slide_delta(inst);
                        inst.left_px = inst.rest_left_px + dx;
                        inst.top_px = inst.rest_top_px + dy;
                        inst.bg_left_px = inst.bg_rest_left_px + dx;
                        inst.bg_top_px = inst.bg_rest_top_px + dy;
                        let new_bg_rect = (
                            inst.bg_left_px,
                            inst.bg_top_px,
                            inst.bg_width_px,
                            inst.bg_height_px,
                        );
                        let bg_changed = prev_bg_rect != new_bg_rect;
                        let was_visible = inst.visible;
                        unsafe {
                            if !was_visible {
                                let _ = ShowWindow(inst.bg_hwnd, SW_SHOWNOACTIVATE);
                                let _ = ShowWindow(inst.hwnd, SW_SHOWNOACTIVATE);
                                inst.visible = true;
                            }
                            if bg_changed || !was_visible {
                                let _ = SetWindowPos(
                                    inst.bg_hwnd,
                                    inst.hwnd,
                                    inst.bg_left_px,
                                    inst.bg_top_px,
                                    inst.bg_width_px as i32,
                                    inst.bg_height_px as i32,
                                    SWP_NOACTIVATE,
                                );
                            }
                            let _ = InvalidateRect(inst.bg_hwnd, None, false);
                        }
                        repaint_hwnds.push(inst.hwnd);
                    }
                }
            }
            drop(borrow);
            for h in repaint_hwnds {
                paint_dock(h);
            }
        });
    }

    pub fn hide_all(&self) {
        PreviewPopup::hide();
        DOCK_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    if inst.appbar_registered {
                        unregister_bottom_appbar(inst.hwnd);
                        inst.appbar_registered = false;
                        inst.appbar_reserved_px = 0;
                    }
                    unsafe {
                        let _ = ShowWindow(inst.bg_hwnd, SW_HIDE);
                        let _ = ShowWindow(inst.hwnd, SW_HIDE);
                    }
                    inst.visible = false;
                }
            }
        });
    }

    pub fn reset_gpu_targets(&self) {
        let mut to_repaint: Vec<HWND> = Vec::new();
        DOCK_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    inst.bg_target = None;
                    inst.overlay.target = None;
                    inst.bitmaps.clear();
                    if inst.visible {
                        unsafe {
                            let _ = InvalidateRect(inst.bg_hwnd, None, false);
                        }
                        to_repaint.push(inst.hwnd);
                    }
                }
            }
        });
        for h in to_repaint {
            paint_dock(h);
        }
    }

    pub fn reassert_appbars(&self) {
        DOCK_STATE.with(|cell| {
            if let Some(shared) = cell.borrow_mut().as_mut() {
                for inst in shared.instances.values_mut() {
                    inst.appbar_registered = false;
                    inst.appbar_reserved_px = 0;
                }
            }
        });
    }
}

impl Drop for DockManager {
    fn drop(&mut self) {
        PreviewPopup::hide();
        DOCK_STATE.with(|cell| {
            if let Some(mut shared) = cell.borrow_mut().take() {
                for (_, inst) in shared.instances.drain() {
                    if inst.appbar_registered {
                        unregister_bottom_appbar(inst.hwnd);
                    }
                    unsafe {
                        let _ = KillTimer(inst.hwnd, DOCK_HOVER_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, DOCK_LEAVE_TIMER_ID);
                        let _ = KillTimer(inst.hwnd, DOCK_ANIM_TIMER_ID);
                        let _ = DestroyWindow(inst.bg_hwnd);
                        let _ = DestroyWindow(inst.hwnd);
                    }
                }
            }
        });
    }
}

#[inline]
fn is_vertical_edge(edge: DockEdge) -> bool {
    matches!(edge, DockEdge::Left | DockEdge::Right)
}

/// Computes the shared slide translation `(dx, dy)` between the Dock's revealed rest position
/// (`hide_progress == 0.0`) and its tucked 1-2px screen-edge trigger strip (`hide_progress == 1.0`),
/// so both the fixed glass pill and the transparent icons overlay move in lockstep.
fn slide_delta(inst: &DockInstance) -> (i32, i32) {
    let t = inst.hide_progress.value.clamp(0.0, 1.0);
    if t <= 0.001 {
        return (0, 0);
    }
    let (tl, tt) = match inst.edge {
        DockEdge::Bottom => (inst.bg_rest_left_px, inst.monitor.bounds.bottom - 1),
        DockEdge::Left => (
            inst.monitor.bounds.left - inst.bg_width_px as i32 + 2,
            inst.bg_rest_top_px,
        ),
        DockEdge::Right => (inst.monitor.bounds.right - 2, inst.bg_rest_top_px),
    };
    let dx = ((tl - inst.bg_rest_left_px) as f32 * t).round() as i32;
    let dy = ((tt - inst.bg_rest_top_px) as f32 * t).round() as i32;
    (dx, dy)
}

fn register_and_position_dock_appbar(
    hwnd: HWND,
    edge: DockEdge,
    mon: &MonitorInfo,
    reserve_px: i32,
) -> bool {
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uCallbackMessage: WM_APP_DOCK_APPBAR,
        ..Default::default()
    };
    let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut abd) != 0 };
    if ok {
        position_dock_appbar(hwnd, edge, mon, reserve_px);
        debug!(?edge, reserve_px, "registered Dock AppBar reservation");
    }
    ok
}

fn position_dock_appbar(hwnd: HWND, edge: DockEdge, mon: &MonitorInfo, reserve_px: i32) {
    let thick = reserve_px.max(1);
    let (u_edge, rc) = match edge {
        DockEdge::Bottom => (
            ABE_BOTTOM,
            RECT {
                left: mon.bounds.left,
                top: mon.bounds.bottom - thick,
                right: mon.bounds.right,
                bottom: mon.bounds.bottom,
            },
        ),
        DockEdge::Left => (
            ABE_LEFT,
            RECT {
                left: mon.bounds.left,
                top: mon.bounds.top,
                right: mon.bounds.left + thick,
                bottom: mon.bounds.bottom,
            },
        ),
        DockEdge::Right => (
            ABE_RIGHT,
            RECT {
                left: mon.bounds.right - thick,
                top: mon.bounds.top,
                right: mon.bounds.right,
                bottom: mon.bounds.bottom,
            },
        ),
    };
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        uEdge: u_edge,
        rc,
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_QUERYPOS, &mut abd);
        match edge {
            DockEdge::Bottom => abd.rc.top = abd.rc.bottom - thick,
            DockEdge::Left => abd.rc.right = abd.rc.left + thick,
            DockEdge::Right => abd.rc.left = abd.rc.right - thick,
        }
        let _ = SHAppBarMessage(ABM_SETPOS, &mut abd);
    }
}

fn unregister_bottom_appbar(hwnd: HWND) {
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
    }
}

fn should_show_dock_on(
    mon: &MonitorInfo,
    active_mon_id: Option<&str>,
    state: &ShellState,
) -> bool {
    if let Some(ov) = state.config.monitors.find_override(&mon.id, &mon.gdi_name) {
        if !ov.enabled {
            return false;
        }
        if let Some(explicit) = ov.dock {
            return explicit;
        }
    }
    match state.config.monitors.default_dock {
        SurfacePlacement::All => true,
        SurfacePlacement::Primary => mon.is_primary,
        SurfacePlacement::Active => active_mon_id.is_some_and(|id| id == mon.id),
        SurfacePlacement::None => false,
    }
}

fn is_transient_recycle_bin_window(app_key: &str, hwnd: isize, title: &str) -> bool {
    if !app_key.eq_ignore_ascii_case("explorer.exe") {
        return false;
    }
    if title.trim().is_empty() {
        return true;
    }
    RECYCLE_BIN_LAUNCH_STATE.with(|c| {
        let mut borrow = c.borrow_mut();
        let Some((until, preexisting)) = borrow.as_ref() else {
            return false;
        };
        if Instant::now() >= *until {
            *borrow = None;
            return false;
        }
        !preexisting.contains(&hwnd)
    })
}

fn is_recycle_bin_window(app_key: &str, title: &str) -> bool {
    if !app_key.eq_ignore_ascii_case("explorer.exe") {
        return false;
    }
    let t = title.trim();
    t.eq_ignore_ascii_case("Recycle Bin")
        || t.to_ascii_lowercase().starts_with("recycle bin -")
        || t.to_ascii_lowercase().starts_with("recycle bin –")
        || t.to_ascii_lowercase().starts_with("recycle bin —")
}

fn extract_progress_from_windows(windows: &[(isize, String)]) -> Option<f32> {
    for (_, title) in windows {
        let bytes = title.as_bytes();
        for (i, &b) in bytes.iter().enumerate() {
            if b == b'%' && i > 0 {
                let mut start = i;
                while start > 0 && bytes[start - 1].is_ascii_digit() {
                    start -= 1;
                }
                if start < i {
                    if let Ok(pct) = title[start..i].parse::<u32>() {
                        if (1..=100).contains(&pct) {
                            return Some((pct as f32) / 100.0);
                        }
                    }
                }
            }
        }
    }
    None
}

fn build_dock_items(
    state: &ShellState,
    dpi: u32,
    icon_size: f32,
    dock_thick_dip: f32,
    item_gap_dip: f32,
    show_running_divider: bool,
    edge: DockEdge,
) -> Vec<DockItem> {
    let bucket = dpi_to_bucket(dpi);
    let primary_bucket = dpi_to_bucket(
        state
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .map(|m| m.dpi)
            .unwrap_or(96),
    );
    let active_key = state.mru.active_app_key();
    let fg_hwnd = unsafe { GetForegroundWindow().0 as isize };

    // Separate Recycle Bin windows owned by explorer.exe so they attach to the Recycle Bin
    // icon rather than showing File Explorer as open.
    let mut recycle_bin_windows: Vec<(isize, String)> = Vec::new();
    if state.config.dock.show_recycle_bin {
        if let Some(exp) = state
            .mru
            .groups()
            .iter()
            .find(|g| g.app_key.eq_ignore_ascii_case("explorer.exe"))
        {
            for &h in &exp.windows {
                let title = state.windows.get_title(h).unwrap_or_default();
                if is_recycle_bin_window(&exp.app_key, &title) {
                    recycle_bin_windows.push((h, title));
                    RECYCLE_BIN_LAUNCH_STATE.with(|c| {
                        let mut borrow = c.borrow_mut();
                        if let Some((_, pre)) = borrow.as_ref() {
                            if !pre.contains(&h) {
                                *borrow = None;
                            }
                        }
                    });
                }
            }
        }
    }
    let recycle_bin_active = recycle_bin_windows.iter().any(|(h, _)| *h == fg_hwnd);

    let mut items: Vec<DockItem> = Vec::new();
    let mut seen_keys: Vec<String> = Vec::new();

    // 1. Pinned apps first
    for pinned_path in &state.config.dock.pinned_apps {
        let app_key = Path::new(pinned_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| pinned_path.to_ascii_lowercase());
        let resolved_key = if app_key.ends_with(".lnk") {
            resolve_lnk_target_exe_key(pinned_path)
        } else {
            None
        };
        let pin_stem = Path::new(&app_key)
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase());
        let pin_pfn = extract_package_family_name(pinned_path);

        let matched_group = state.mru.groups().iter().find(|g| {
            g.app_key == app_key
                || resolved_key.as_deref() == Some(g.app_key.as_str())
                || pin_pfn.as_deref().is_some_and(|pfn| {
                    g.windows
                        .first()
                        .and_then(|&h| state.windows.get_exe_path(h))
                        .and_then(|ep| extract_package_family_name(&ep))
                        .is_some_and(|gpfn| gpfn.eq_ignore_ascii_case(pfn))
                })
                || (app_key.ends_with(".lnk")
                    && pin_stem.as_deref().is_some_and(|st| {
                        !st.is_empty()
                            && Path::new(&g.app_key)
                                .file_stem()
                                .map(|gs| gs.to_string_lossy().eq_ignore_ascii_case(st))
                                .unwrap_or(false)
                    }))
        });

        let matched_key = matched_group
            .map(|g| g.app_key.as_str())
            .or(resolved_key.as_deref())
            .unwrap_or(app_key.as_str());

        let windows: Vec<(isize, String)> = matched_group
            .map(|g| {
                g.windows
                    .iter()
                    .map(|&h| (h, state.windows.get_title(h).unwrap_or_default()))
                    .filter(|(h, t)| {
                        !(state.config.dock.show_recycle_bin
                            && (is_recycle_bin_window(&g.app_key, t)
                                || is_transient_recycle_bin_window(&g.app_key, *h, t)))
                    })
                    .collect()
            })
            .unwrap_or_default();

        let icon_bgra = state
            .icons
            .get(&app_key, bucket)
            .or_else(|| state.icons.get(&app_key, primary_bucket))
            .or_else(|| {
                (matched_key != app_key)
                    .then(|| {
                        state
                            .icons
                            .get(matched_key, bucket)
                            .or_else(|| state.icons.get(matched_key, primary_bucket))
                    })
                    .flatten()
            })
            .cloned();

        let pin_ov = state.config.dock.find_pin_override(&app_key, pinned_path);
        let label = pin_ov
            .and_then(|o| o.label.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if pinned_path
                    .to_ascii_lowercase()
                    .starts_with("shell:appsfolder\\")
                {
                    state
                        .indexed_apps
                        .iter()
                        .find(|a| {
                            a.path.eq_ignore_ascii_case(pinned_path)
                                || pin_pfn.as_deref().is_some_and(|pfn| {
                                    extract_package_family_name(&a.path)
                                        .is_some_and(|apfn| apfn.eq_ignore_ascii_case(pfn))
                                })
                        })
                        .map(|a| a.name.clone())
                        .or_else(|| resolve_apps_folder_display_name(pinned_path))
                        .or_else(|| matched_group.map(|g| pretty_app_name(&g.app_key)))
                        .unwrap_or_else(|| pretty_app_name(&app_key))
                } else {
                    pretty_app_name(&app_key)
                }
            });
        let unread_count = if state.config.dock.show_badges {
            state.unread_count_for_app(matched_key, &label)
        } else {
            0
        };
        let progress = if state.config.dock.show_progress {
            extract_progress_from_windows(&windows)
        } else {
            None
        };

        seen_keys.push(app_key.clone());
        if let Some(rk) = resolved_key.as_ref() {
            if !seen_keys.iter().any(|k| k == rk) {
                seen_keys.push(rk.clone());
            }
        }
        if let Some(g) = matched_group {
            if !seen_keys.iter().any(|k| k == &g.app_key) {
                seen_keys.push(g.app_key.clone());
            }
        }
        items.push(DockItem {
            label,
            is_active: active_key == Some(matched_key)
                && !windows.is_empty()
                && !(matched_key.eq_ignore_ascii_case("explorer.exe") && recycle_bin_active),
            app_key,
            exe_path: pinned_path.clone(),
            launch_args: pin_ov.and_then(|o| o.args.clone()),
            working_dir: pin_ov.and_then(|o| o.working_dir.clone()),
            is_pinned: true,
            is_recycle_bin: false,
            is_folder: false,
            unread_count,
            progress,
            windows,
            icon_bgra,
            rect_dip: (0.0, 0.0, 0.0, 0.0),
        });
    }

    // 2. Running unpinned app groups in stable order (never jumps on click/focus)
    for group in state.mru.groups_stable() {
        if seen_keys.iter().any(|k| k == &group.app_key) {
            continue;
        }
        let exe_path = group
            .windows
            .first()
            .and_then(|&h| state.windows.get_exe_path(h))
            .unwrap_or_default();
        let windows: Vec<(isize, String)> = group
            .windows
            .iter()
            .map(|&h| (h, state.windows.get_title(h).unwrap_or_default()))
            .filter(|(h, t)| {
                !(state.config.dock.show_recycle_bin
                    && (is_recycle_bin_window(&group.app_key, t)
                        || is_transient_recycle_bin_window(&group.app_key, *h, t)))
            })
            .collect();
        if windows.is_empty() {
            continue;
        }
        let icon_bgra = state
            .icons
            .get(&group.app_key, bucket)
            .or_else(|| state.icons.get(&group.app_key, primary_bucket))
            .cloned();

        let pin_ov = state.config.dock.find_pin_override(&group.app_key, &exe_path);
        let label = pin_ov
            .and_then(|o| o.label.clone())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| pretty_app_name(&group.app_key));
        let unread_count = if state.config.dock.show_badges {
            state.unread_count_for_app(&group.app_key, &label)
        } else {
            0
        };
        let progress = if state.config.dock.show_progress {
            extract_progress_from_windows(&windows)
        } else {
            None
        };

        items.push(DockItem {
            label,
            is_active: active_key == Some(group.app_key.as_str())
                && !(group.app_key.eq_ignore_ascii_case("explorer.exe") && recycle_bin_active),
            app_key: group.app_key.clone(),
            exe_path,
            launch_args: pin_ov.and_then(|o| o.args.clone()),
            working_dir: pin_ov.and_then(|o| o.working_dir.clone()),
            is_pinned: false,
            is_recycle_bin: false,
            is_folder: false,
            unread_count,
            progress,
            windows,
            icon_bgra,
            rect_dip: (0.0, 0.0, 0.0, 0.0),
        });
    }

    // 2b. Pinned Folder Stacks on the right side (before Recycle Bin)
    for folder_raw in &state.config.dock.pinned_folders {
        let expanded = expand_env_path(folder_raw);
        let label = Path::new(&expanded)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| expanded.clone());
        items.push(DockItem {
            app_key: format!("__folder__::{}", folder_raw.to_ascii_lowercase()),
            label,
            exe_path: folder_raw.clone(),
            launch_args: None,
            working_dir: None,
            is_pinned: false,
            is_active: false,
            is_recycle_bin: false,
            is_folder: true,
            unread_count: 0,
            progress: None,
            windows: Vec::new(),
            icon_bgra: None,
            rect_dip: (0.0, 0.0, 0.0, 0.0),
        });
    }

    // 3. Classic macOS/hybrid Recycle Bin anchored on the far right
    if state.config.dock.show_recycle_bin {
        let (bin_items, _) = query_recycle_bin();
        let full = bin_items > 0;
        let icon_bgra = Some(render_recycle_bin_icon_bgra(full, bucket));
        items.push(DockItem {
            app_key: if full {
                "__recycle_bin_full__".to_string()
            } else {
                "__recycle_bin_empty__".to_string()
            },
            label: if full {
                format!("Recycle Bin ({bin_items})")
            } else {
                "Recycle Bin".to_string()
            },
            exe_path: "shell:RecycleBinFolder".to_string(),
            launch_args: None,
            working_dir: None,
            is_pinned: false,
            is_active: recycle_bin_active,
            is_recycle_bin: true,
            is_folder: false,
            unread_count: 0,
            progress: None,
            windows: recycle_bin_windows,
            icon_bgra,
            rect_dip: (0.0, 0.0, 0.0, 0.0),
        });
    }

    // Assign initial unmagnified DIP rects matching recompute_layout() exactly.
    let mut pos = DOCK_PAD_X_DIP;
    let len = items.len();
    for i in 0..len {
        let is_div_before_next = has_divider_after(&items, i, show_running_divider);
        items[i].rect_dip = match edge {
            DockEdge::Bottom => {
                let bottom_y = dock_thick_dip - DOCK_INDICATOR_PAD_DIP;
                (pos, bottom_y - icon_size, pos + icon_size, bottom_y)
            }
            DockEdge::Left => {
                let left_x = DOCK_INDICATOR_PAD_DIP;
                (left_x, pos, left_x + icon_size, pos + icon_size)
            }
            DockEdge::Right => {
                let right_x = dock_thick_dip - DOCK_INDICATOR_PAD_DIP;
                (right_x - icon_size, pos, right_x, pos + icon_size)
            }
        };
        pos += icon_size
            + if i + 1 < len {
                if is_div_before_next {
                    DOCK_DIVIDER_GAP_DIP
                } else {
                    item_gap_dip
                }
            } else {
                0.0
            };
    }

    items
}

/// Resolves a `.lnk` shortcut's target executable filename (lowercase, e.g. `"telegram.exe"`),
/// cached in a thread-local map so COM is invoked at most once per pinned shortcut.
fn resolve_lnk_target_exe_key(lnk_path: &str) -> Option<String> {
    let cache_key = lnk_path.to_ascii_lowercase();
    if let Some(cached) = LNK_TARGET_CACHE.with(|c| c.borrow().get(&cache_key).cloned()) {
        return cached;
    }

    let resolved = unsafe {
        let link: Option<IShellLinkW> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok();
        link.and_then(|sl| {
            let pf: IPersistFile = sl.cast().ok()?;
            let wide = HSTRING::from(lnk_path);
            pf.Load(&wide, STGM_READ).ok()?;
            let mut buf = [0u16; 520];
            sl.GetPath(&mut buf, std::ptr::null_mut(), 0).ok()?;
            let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            if end == 0 {
                return None;
            }
            let target = String::from_utf16_lossy(&buf[..end]);
            Path::new(&target)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .filter(|k| !k.is_empty())
        })
    };

    LNK_TARGET_CACHE.with(|c| {
        let mut map = c.borrow_mut();
        if map.len() > 256 {
            map.clear();
        }
        map.insert(cache_key, resolved.clone());
    });
    resolved
}

/// Single source of truth for Dock geometry (rest & magnified) across sync and animation frames.
fn recompute_layout(inst: &mut DockInstance) {
    let vertical = is_vertical_edge(inst.edge);
    let len = inst.items.len();

    // 1. Compute stable unmagnified centers relative to dock center (invariant during magnification).
    inst.rest_centers_from_center.clear();
    inst.rest_centers_from_center.reserve(len);
    let mut rest_pos = DOCK_PAD_X_DIP;
    for i in 0..len {
        let is_div_before_next = has_divider_after(&inst.items, i, inst.show_running_divider);
        inst.rest_centers_from_center
            .push(rest_pos + inst.icon_size_dip * 0.5);
        rest_pos += inst.icon_size_dip
            + if i + 1 < len {
                if is_div_before_next {
                    DOCK_DIVIDER_GAP_DIP
                } else {
                    inst.item_gap_dip
                }
            } else {
                0.0
            };
    }
    let base_major_dip = if len == 0 {
        inst.icon_size_dip + DOCK_PAD_X_DIP * 2.0
    } else {
        (rest_pos + DOCK_PAD_X_DIP).max(inst.icon_size_dip + DOCK_PAD_X_DIP * 2.0)
    };
    let half_base_major = base_major_dip * 0.5;
    for c in &mut inst.rest_centers_from_center {
        *c -= half_base_major;
    }

    // 2. Keep the DWM Acrylic glass pill at a fixed thickness (`base_dock_thick_dip`),
    //    while giving the transparent icons overlay headroom so magnified icons break out cleanly.
    let mut max_scale: f32 = 1.0;
    for sp in &inst.scales {
        max_scale = max_scale.max(sp.value.clamp(0.95, DOCK_MAX_MAG_SCALE));
    }
    let breakout_headroom_dip = (max_scale - 1.0).max(0.0) * (inst.icon_size_dip + 10.0) + 8.0;
    let new_thick_dip = inst.base_dock_thick_dip + breakout_headroom_dip;
    let bg_thick_dip = inst.base_dock_thick_dip;

    let mut pos = DOCK_PAD_X_DIP;
    for i in 0..len {
        let s = inst
            .scales
            .get(i)
            .map(|sp| sp.value.clamp(0.95, DOCK_MAX_MAG_SCALE))
            .unwrap_or(1.0);
        let sz = inst.icon_size_dip * s;
        let is_div_before_next = has_divider_after(&inst.items, i, inst.show_running_divider);
        inst.items[i].rect_dip = match inst.edge {
            DockEdge::Bottom => {
                let bottom_y = new_thick_dip - DOCK_INDICATOR_PAD_DIP;
                (pos, bottom_y - sz, pos + sz, bottom_y)
            }
            DockEdge::Left => {
                let left_x = DOCK_INDICATOR_PAD_DIP;
                (left_x, pos, left_x + sz, pos + sz)
            }
            DockEdge::Right => {
                let right_x = new_thick_dip - DOCK_INDICATOR_PAD_DIP;
                (right_x - sz, pos, right_x, pos + sz)
            }
        };
        pos += sz
            + if i + 1 < len {
                if is_div_before_next {
                    DOCK_DIVIDER_GAP_DIP
                } else {
                    inst.item_gap_dip
                }
            } else {
                0.0
            };
    }

    let new_major_dip = if len == 0 {
        inst.icon_size_dip + DOCK_PAD_X_DIP * 2.0
    } else {
        (pos + DOCK_PAD_X_DIP).max(inst.icon_size_dip + DOCK_PAD_X_DIP * 2.0)
    };
    let (new_w_dip, new_h_dip, bg_w_dip, bg_h_dip) = if vertical {
        (new_thick_dip, new_major_dip, bg_thick_dip, new_major_dip)
    } else {
        (new_major_dip, new_thick_dip, new_major_dip, bg_thick_dip)
    };
    let new_w_px = dip_to_px(new_w_dip.ceil() as i32, inst.monitor.dpi).max(1);
    let new_h_px = dip_to_px(new_h_dip.ceil() as i32, inst.monitor.dpi).max(1);
    let bg_w_px = dip_to_px(bg_w_dip.ceil() as i32, inst.monitor.dpi).max(1);
    let bg_h_px = dip_to_px(bg_h_dip.ceil() as i32, inst.monitor.dpi).max(1);

    let (rest_left, rest_top, bg_rest_left, bg_rest_top) = match inst.edge {
        DockEdge::Bottom => {
            let l = inst.monitor.bounds.left + (inst.monitor.bounds.width() - new_w_px) / 2;
            (
                l,
                inst.base_bottom_px - new_h_px,
                l,
                inst.base_bottom_px - bg_h_px,
            )
        }
        DockEdge::Left => {
            let t = inst.monitor.work_area.top + (inst.monitor.work_area.height() - new_h_px) / 2;
            (inst.base_left_px, t, inst.base_left_px, t)
        }
        DockEdge::Right => {
            let t = inst.monitor.work_area.top + (inst.monitor.work_area.height() - new_h_px) / 2;
            (
                inst.base_right_px - new_w_px,
                t,
                inst.base_right_px - bg_w_px,
                t,
            )
        }
    };
    inst.rest_left_px = rest_left;
    inst.rest_top_px = rest_top;
    inst.bg_rest_left_px = bg_rest_left;
    inst.bg_rest_top_px = bg_rest_top;
    inst.width_dip = new_w_dip;
    inst.height_dip = new_h_dip;
    inst.width_px = new_w_px as u32;
    inst.height_px = new_h_px as u32;
    inst.bg_width_dip = bg_w_dip;
    inst.bg_height_dip = bg_h_dip;
    inst.bg_width_px = bg_w_px as u32;
    inst.bg_height_px = bg_h_px as u32;
    let (dx, dy) = slide_delta(inst);
    inst.left_px = inst.rest_left_px + dx;
    inst.top_px = inst.rest_top_px + dy;
    inst.bg_left_px = inst.bg_rest_left_px + dx;
    inst.bg_top_px = inst.bg_rest_top_px + dy;
}

/// Updates magnification spring targets using center-relative coordinates so resizing the dock
/// under a stationary cursor never creates a feedback loop.
fn update_magnification_targets(inst: &mut DockInstance, x_dip: f32, y_dip: f32) {
    let max_s = inst.magnification_scale.clamp(1.0, DOCK_MAX_MAG_SCALE);
    let radius = (inst.icon_size_dip * 2.1).max(64.0);
    let vertical = is_vertical_edge(inst.edge);
    let cursor_from_center = if vertical {
        y_dip - inst.height_dip * 0.5
    } else {
        x_dip - inst.width_dip * 0.5
    };
    for (i, sp) in inst.scales.iter_mut().enumerate() {
        let rest_c = inst.rest_centers_from_center.get(i).copied().unwrap_or(0.0);
        let dist = ((rest_c - cursor_from_center).abs() / radius).clamp(0.0, 1.0);
        let smooth = 1.0 - dist;
        let factor = smooth * smooth * (3.0 - 2.0 * smooth);
        sp.set_target(1.0 + (max_s - 1.0) * factor);
    }
}

/// Hit-tests dock items with half-gap major-axis padding so moving across adjacent icons never
/// flickers hover state to `None`, while preserving divider gaps as dock background.
fn hit_test_item(inst: &DockInstance, x_dip: f32, y_dip: f32) -> Option<usize> {
    if x_dip < 0.0 || x_dip > inst.width_dip || y_dip < 0.0 || y_dip > inst.height_dip {
        return None;
    }
    let vertical = is_vertical_edge(inst.edge);
    let half_gap = inst.item_gap_dip * 0.5;
    inst.items.iter().enumerate().position(|(i, it)| {
        let (l, t, r, b) = it.rect_dip;
        let pad_before = if i > 0 && !has_divider_after(&inst.items, i - 1, inst.show_running_divider) {
            half_gap
        } else {
            2.0
        };
        let pad_after = if i + 1 < inst.items.len()
            && !has_divider_after(&inst.items, i, inst.show_running_divider)
        {
            half_gap
        } else {
            2.0
        };
        if vertical {
            y_dip >= t - pad_before && y_dip <= b + pad_after
        } else {
            x_dip >= l - pad_before && x_dip <= r + pad_after
        }
    })
}

#[inline]
fn has_divider_after(items: &[DockItem], i: usize, show_running_divider: bool) -> bool {
    let Some(curr) = items.get(i) else {
        return false;
    };
    let Some(next) = items.get(i + 1) else {
        return false;
    };
    // Divider before folder stack section or Recycle Bin
    if !curr.is_folder && !curr.is_recycle_bin && (next.is_folder || next.is_recycle_bin) {
        return true;
    }
    show_running_divider
        && curr.is_pinned
        && !next.is_pinned
        && !next.is_folder
        && !next.is_recycle_bin
}

#[inline]
fn count_dividers(items: &[DockItem], show_running_divider: bool) -> usize {
    (0..items.len().saturating_sub(1))
        .filter(|&i| has_divider_after(items, i, show_running_divider))
        .count()
}

fn create_dock_bg_hwnd(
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
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
            w!("HazelDeck_DockBg"),
            w!("HazelDeck Dock Glass"),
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
    let eff_backdrop = match backdrop {
        BackdropMode::Mica => BackdropMode::Acrylic,
        other => other,
    };
    apply_dwm_surface_style(hwnd, is_dark, eff_backdrop);
    Ok(hwnd)
}

fn create_dock_overlay_hwnd(
    left: i32,
    top: i32,
    width: i32,
    height: i32,
) -> windows::core::Result<HWND> {
    let hinstance = unsafe { GetModuleHandleW(None)? };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED
                | WS_EX_NOACTIVATE
                | WS_EX_TOOLWINDOW
                | WS_EX_TOPMOST
                | WS_EX_ACCEPTFILES,
            w!("HazelDeck_Dock"),
            w!("HazelDeck Dock"),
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
    unsafe {
        DragAcceptFiles(hwnd, true);
        // Allow Explorer drag-and-drop even if HazelDeck runs at a different UIPI integrity level.
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_DROPFILES, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYGLOBALDATA, MSGFLT_ALLOW, None);
    }
    Ok(hwnd)
}

unsafe extern "system" fn dock_bg_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_dock_bg(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

unsafe extern "system" fn dock_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;
            let repaint = DOCK_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(shared) = borrow.as_mut() else {
                    return false;
                };
                let Some(inst) = shared.instances.get_mut(&raw) else {
                    return false;
                };

                if !inst.mouse_inside {
                    inst.mouse_inside = true;
                    unsafe {
                        let _ = KillTimer(hwnd, DOCK_LEAVE_TIMER_ID);
                    }
                    if inst.hidden_for_autohide || inst.hide_progress.target > 0.5 {
                        inst.hidden_for_autohide = false;
                        inst.hide_progress.set_target(0.0);
                        if !inst.anim_running {
                            inst.anim_running = true;
                            inst.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                            }
                        }
                        unsafe {
                            let _ = SetTimer(hwnd, DOCK_LEAVE_TIMER_ID, 200, None);
                        }
                    }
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

                let x_dip = x_px * 96.0 / (inst.monitor.dpi.max(96) as f32);
                let y_dip = y_px * 96.0 / (inst.monitor.dpi.max(96) as f32);

                if inst.drag_source_idx.is_some() {
                    let dx = (x_dip - inst.drag_start_dip.0).abs();
                    let dy = (y_dip - inst.drag_start_dip.1).abs();
                    if !inst.drag_active && (dx >= 8.0 || dy >= 8.0) {
                        inst.drag_active = true;
                        PreviewPopup::hide();
                        unsafe {
                            let _ = KillTimer(hwnd, DOCK_HOVER_TIMER_ID);
                        }
                    }
                    if inst.drag_active {
                        inst.drag_cursor_x_dip = x_dip;
                        inst.drag_cursor_y_dip = y_dip;
                        let target = compute_drop_slot_index(&inst.items, x_dip, y_dip, inst.edge);
                        inst.drag_target_idx = Some(target);
                        return true;
                    }
                    return false;
                }

                if inst.hide_progress.value > 0.25 {
                    return false;
                }

                if inst.magnification {
                    update_magnification_targets(inst, x_dip, y_dip);
                    if !inst.anim_running && inst.scales.iter().any(|s| !s.is_settled()) {
                        inst.anim_running = true;
                        inst.anim_clock.reset();
                        unsafe {
                            let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                        }
                    }
                }

                let new_hover = hit_test_item(inst, x_dip, y_dip);

                if new_hover != inst.hovered_idx {
                    inst.hovered_idx = new_hover;
                    for (i, ha) in inst.hover_alphas.iter_mut().enumerate() {
                        ha.set_target(if new_hover == Some(i) { 1.0 } else { 0.0 });
                    }
                    if !inst.anim_running {
                        inst.anim_running = true;
                        inst.anim_clock.reset();
                        unsafe {
                            let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                        }
                    }
                    unsafe {
                        let _ = KillTimer(hwnd, DOCK_HOVER_TIMER_ID);
                        if new_hover.is_some() {
                            let _ = SetTimer(hwnd, DOCK_HOVER_TIMER_ID, inst.hover_delay_ms, None);
                        }
                    }
                    true
                } else {
                    false
                }
            });
            if repaint {
                paint_dock(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let raw = hwnd.0 as isize;
            let mut should_paint = false;
            DOCK_STATE.with(|cell| {
                if let Some(shared) = cell.borrow_mut().as_mut() {
                    if let Some(inst) = shared.instances.get_mut(&raw) {
                        inst.mouse_inside = false;
                        inst.hovered_idx = None;
                        inst.pressed_idx = None;
                        for sp in &mut inst.scales {
                            sp.set_target(1.0);
                        }
                        for ha in &mut inst.hover_alphas {
                            ha.set_target(0.0);
                        }
                        if !inst.anim_running {
                            inst.anim_running = true;
                            inst.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                            }
                        }
                        unsafe {
                            let _ = KillTimer(hwnd, DOCK_HOVER_TIMER_ID);
                            let _ = SetTimer(hwnd, DOCK_LEAVE_TIMER_ID, 200, None);
                        }
                        should_paint = true;
                    }
                }
            });
            if should_paint {
                paint_dock(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER => {
            let raw = hwnd.0 as isize;
            if wparam.0 == DOCK_ANIM_TIMER_ID {
                let (keep_running, bg_update) = DOCK_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(shared) = borrow.as_mut() else {
                        return (false, None);
                    };
                    let Some(inst) = shared.instances.get_mut(&raw) else {
                        return (false, None);
                    };
                    let dt = inst.anim_clock.tick_dt();
                    let prev_bg_rect = (
                        inst.bg_left_px,
                        inst.bg_top_px,
                        inst.bg_width_px,
                        inst.bg_height_px,
                    );
                    let prev_hide = inst.hide_progress.value;
                    let mut moving = false;
                    for sp in &mut inst.scales {
                        if sp.step(dt) {
                            moving = true;
                        }
                    }
                    for b in &mut inst.bounces {
                        if b.step(dt) {
                            moving = true;
                        }
                    }
                    for ha in &mut inst.hover_alphas {
                        if ha.step(dt) {
                            moving = true;
                        }
                    }
                    if inst.hide_progress.step(dt) {
                        moving = true;
                    }
                    if !moving {
                        inst.anim_running = false;
                    }

                    recompute_layout(inst);
                    let new_bg_rect = (
                        inst.bg_left_px,
                        inst.bg_top_px,
                        inst.bg_width_px,
                        inst.bg_height_px,
                    );
                    let bg_changed = prev_bg_rect != new_bg_rect;
                    let hide_crossed = (prev_hide >= 0.98) != (inst.hide_progress.value >= 0.98);

                    (
                        moving,
                        Some((
                            inst.bg_hwnd,
                            bg_changed,
                            bg_changed || hide_crossed,
                            inst.bg_left_px,
                            inst.bg_top_px,
                            inst.bg_width_px as i32,
                            inst.bg_height_px as i32,
                        )),
                    )
                });
                unsafe {
                    if !keep_running {
                        let _ = KillTimer(hwnd, DOCK_ANIM_TIMER_ID);
                    }
                }
                paint_dock(hwnd);
                if let Some((bg_hwnd, pos_changed, repaint_bg, l, t, w, h)) = bg_update {
                    unsafe {
                        if pos_changed {
                            let _ = SetWindowPos(
                                bg_hwnd,
                                hwnd,
                                l,
                                t,
                                w,
                                h,
                                SWP_NOACTIVATE,
                            );
                        }
                        if repaint_bg {
                            let _ = InvalidateRect(bg_hwnd, None, false);
                        }
                    }
                }
            } else if wparam.0 == DOCK_HOVER_TIMER_ID {
                unsafe {
                    let _ = KillTimer(hwnd, DOCK_HOVER_TIMER_ID);
                }
                let mut spring_load_hwnd: Option<isize> = None;
                let external_drag_held = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 };
                DOCK_STATE.with(|cell| {
                    if let Some(shared) = cell.borrow().as_ref() {
                        if let Some(inst) = shared.instances.get(&raw) {
                            if let Some(idx) = inst.hovered_idx {
                                if let Some(item) = inst.items.get(idx) {
                                    if external_drag_held && !inst.drag_active && !item.windows.is_empty() {
                                        // Spring-load: hovering while dragging a file brings the app window to front
                                        spring_load_hwnd = Some(item.windows[0].0);
                                        PreviewPopup::hide();
                                    } else if !item.windows.is_empty() {
                                        let (l, t, r, _) = item.rect_dip;
                                        let scale = inst
                                            .scales
                                            .get(idx)
                                            .map(|s| s.value.clamp(0.95, DOCK_MAX_MAG_SCALE))
                                            .unwrap_or(1.0);
                                        let mag_lift = (scale - 1.0).max(0.0) * 6.0 + 2.0;
                                        let center_dip = ((l + r) * 0.5).round() as i32;
                                        let icon_top_dip = (t - mag_lift).max(0.0).round() as i32;
                                        let anchor_x =
                                            inst.left_px + dip_to_px(center_dip, inst.monitor.dpi);
                                        let anchor_y =
                                            inst.top_px + dip_to_px(icon_top_dip, inst.monitor.dpi);
                                        PreviewPopup::show(
                                            anchor_x,
                                            anchor_y,
                                            &inst.monitor,
                                            &item.windows,
                                            inst.tokens,
                                            inst.last_backdrop,
                                        );
                                    } else {
                                        PreviewPopup::hide();
                                    }
                                }
                            }
                        }
                    }
                });
                if let Some(target_hwnd) = spring_load_hwnd {
                    activate_window(target_hwnd);
                }
            } else if wparam.0 == DOCK_LEAVE_TIMER_ID {
                unsafe {
                    let _ = KillTimer(hwnd, DOCK_LEAVE_TIMER_ID);
                }
                let mut rearm = PreviewPopup::is_mouse_inside();
                if !rearm {
                    DOCK_STATE.with(|cell| {
                        if let Some(shared) = cell.borrow_mut().as_mut() {
                            if let Some(inst) = shared.instances.get_mut(&raw) {
                                if inst.hidden_for_autohide && inst.hide_progress.target > 0.5 {
                                    return;
                                }
                                let in_zone = cursor_in_dock_zone(inst);
                                if in_zone {
                                    // Cursor is either on the Dock or in the bottom-margin strip
                                    // directly beneath it: stay revealed and check again shortly.
                                    rearm = inst.auto_hide || (inst.smart_auto_hide && inst.occluded);
                                    return;
                                }
                                inst.mouse_inside = false;
                                PreviewPopup::hide();
                                let should_tuck = (inst.auto_hide
                                    || (inst.smart_auto_hide && inst.occluded))
                                    && !inst.drag_active;
                                if should_tuck {
                                    inst.hidden_for_autohide = true;
                                    inst.hide_progress.set_target(1.0);
                                    if !inst.anim_running {
                                        inst.anim_running = true;
                                        inst.anim_clock.reset();
                                        unsafe {
                                            let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                if rearm {
                    unsafe {
                        let _ = SetTimer(hwnd, DOCK_LEAVE_TIMER_ID, 150, None);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;
            let should_capture = DOCK_STATE.with(|cell| {
                if let Ok(mut borrow) = cell.try_borrow_mut() {
                    if let Some(shared) = borrow.as_mut() {
                        if let Some(inst) = shared.instances.get_mut(&raw) {
                            let x_dip = x_px * 96.0 / (inst.monitor.dpi.max(96) as f32);
                            let y_dip = y_px * 96.0 / (inst.monitor.dpi.max(96) as f32);
                            let hit = hit_test_item(inst, x_dip, y_dip);
                            if let Some(idx) = hit {
                                inst.drag_source_idx = Some(idx);
                                inst.pressed_idx = Some(idx);
                                inst.drag_start_dip = (x_dip, y_dip);
                                inst.drag_active = false;
                                inst.drag_target_idx = None;
                                return true;
                            }
                        }
                    }
                }
                false
            });
            if should_capture {
                paint_dock(hwnd);
                unsafe {
                    let _ = SetCapture(hwnd);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let raw = hwnd.0 as isize;
            // Read and take drag state BEFORE ReleaseCapture(), because ReleaseCapture()
            // synchronously dispatches WM_CAPTURECHANGED which clears drag state.
            let outcome: Option<(DockItem, Option<usize>, bool, MonitorInfo, i32, i32, DockEdge, FluentTokens, BackdropMode)> = DOCK_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let shared = borrow.as_mut()?;
                let inst = shared.instances.get_mut(&raw)?;
                let src = inst.drag_source_idx.take()?;
                inst.pressed_idx = None;
                let was_drag = inst.drag_active;
                let target = inst.drag_target_idx.take();
                let dragged_off = if is_vertical_edge(inst.edge) {
                    inst.drag_cursor_x_dip < -DOCK_UNPIN_OFF_DIP
                        || inst.drag_cursor_x_dip > inst.width_dip + DOCK_UNPIN_OFF_DIP
                } else {
                    inst.drag_cursor_y_dip < -DOCK_UNPIN_OFF_DIP
                        || inst.drag_cursor_y_dip > inst.height_dip + DOCK_UNPIN_OFF_DIP
                };
                let crossed_past_divider = is_past_pinned_divider(
                    &inst.items,
                    inst.drag_cursor_x_dip,
                    inst.drag_cursor_y_dip,
                    inst.edge,
                );
                inst.drag_active = false;
                let item = inst.items.get(src)?.clone();
                let anchor_x = inst.left_px
                    + dip_to_px(((item.rect_dip.0 + item.rect_dip.2) * 0.5).round() as i32, inst.monitor.dpi);
                let anchor_y = match inst.edge {
                    DockEdge::Bottom => inst.top_px,
                    DockEdge::Left | DockEdge::Right => {
                        inst.top_px
                            + dip_to_px(
                                ((item.rect_dip.1 + item.rect_dip.3) * 0.5).round() as i32,
                                inst.monitor.dpi,
                            )
                    }
                };
                let edge_anchor_x = match inst.edge {
                    DockEdge::Bottom => anchor_x,
                    DockEdge::Left => inst.left_px + inst.width_px as i32,
                    DockEdge::Right => inst.left_px,
                };
                if was_drag {
                    Some((
                        item,
                        target.or(Some(src)),
                        dragged_off || crossed_past_divider,
                        inst.monitor.clone(),
                        edge_anchor_x,
                        anchor_y,
                        inst.edge,
                        inst.tokens,
                        inst.last_backdrop,
                    ))
                } else {
                    if let Some(b) = inst.bounces.get_mut(src) {
                        b.impulse(-38.0);
                        if !inst.anim_running {
                            inst.anim_running = true;
                            inst.anim_clock.reset();
                            unsafe {
                                let _ = SetTimer(hwnd, DOCK_ANIM_TIMER_ID, 16, None);
                            }
                        }
                    }
                    Some((
                        item,
                        None,
                        false,
                        inst.monitor.clone(),
                        edge_anchor_x,
                        anchor_y,
                        inst.edge,
                        inst.tokens,
                        inst.last_backdrop,
                    ))
                }
            });
            unsafe {
                let _ = ReleaseCapture();
            }

            // Re-arm mouse-leave tracking after ReleaseCapture() (which can cancel TME_LEAVE),
            // or schedule hide immediately if the cursor already moved off the Dock.
            unsafe {
                let mut pt = POINT::default();
                let mut r = RECT::default();
                if GetCursorPos(&mut pt).is_ok() && GetWindowRect(hwnd, &mut r).is_ok() {
                    let inside =
                        pt.x >= r.left && pt.x < r.right && pt.y >= r.top && pt.y < r.bottom;
                    if inside {
                        let mut tme = TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: hwnd,
                            dwHoverTime: 0,
                        };
                        let _ = TrackMouseEvent(&mut tme);
                    } else {
                        DOCK_STATE.with(|cell| {
                            if let Some(shared) = cell.borrow_mut().as_mut() {
                                if let Some(inst) = shared.instances.get_mut(&raw) {
                                    inst.mouse_inside = false;
                                }
                            }
                        });
                        let _ = SetTimer(hwnd, DOCK_LEAVE_TIMER_ID, 200, None);
                    }
                }
            }

            paint_dock(hwnd);

            if let Some((item, drag_target, should_unpin, mon, anchor_x, anchor_y, edge, tokens, backdrop)) = outcome {
                if item.is_folder {
                    PreviewPopup::hide();
                    FolderStackPopup::toggle(
                        &item.exe_path,
                        &mon,
                        anchor_x,
                        anchor_y,
                        edge,
                        tokens,
                        backdrop,
                    );
                } else if item.is_recycle_bin {
                    PreviewPopup::hide();
                    if item.windows.is_empty() {
                        let preexisting_explorer: Vec<isize> = DOCK_STATE.with(|cell| {
                            cell.borrow()
                                .as_ref()
                                .and_then(|shared| shared.instances.get(&raw))
                                .map(|inst| {
                                    inst.items
                                        .iter()
                                        .filter(|it| it.app_key.eq_ignore_ascii_case("explorer.exe"))
                                        .flat_map(|it| it.windows.iter().map(|(h, _)| *h))
                                        .collect()
                                })
                                .unwrap_or_default()
                        });
                        RECYCLE_BIN_LAUNCH_STATE.with(|c| {
                            *c.borrow_mut() = Some((
                                Instant::now() + Duration::from_millis(1500),
                                preexisting_explorer,
                            ));
                        });
                        launch_path("shell:RecycleBinFolder");
                    } else {
                        let fg = unsafe { GetForegroundWindow().0 as isize };
                        if item.windows.len() == 1 && item.windows[0].0 == fg {
                            minimize_window(fg);
                        } else if let Some(pos) = item.windows.iter().position(|(h, _)| *h == fg) {
                            let next = (pos + 1) % item.windows.len();
                            activate_window(item.windows[next].0);
                        } else {
                            activate_window(item.windows[0].0);
                        }
                    }
                } else if let Some(target_index) = drag_target {
                    if item.is_pinned && should_unpin {
                        DOCK_STATE.with(|cell| {
                            if let Some(shared) = cell.borrow().as_ref() {
                                shared.bus.emit(ShellEvent::Ui(UiAction::TogglePinApp {
                                    app_key: item.app_key.clone(),
                                    exe_path: item.exe_path.clone(),
                                }));
                            }
                        });
                    } else if !item.exe_path.is_empty() {
                        DOCK_STATE.with(|cell| {
                            if let Some(shared) = cell.borrow().as_ref() {
                                shared.bus.emit(ShellEvent::Ui(UiAction::PinOrReorderDock {
                                    app_key: item.app_key.clone(),
                                    exe_path: item.exe_path.clone(),
                                    target_index,
                                }));
                            }
                        });
                    }
                } else {
                    PreviewPopup::hide();
                    if item.windows.is_empty() {
                        if !item.exe_path.is_empty() {
                            launch_path_with_args(
                                &item.exe_path,
                                item.launch_args.as_deref(),
                                item.working_dir.as_deref(),
                            );
                        }
                    } else {
                        let fg = unsafe { GetForegroundWindow().0 as isize };
                        if item.windows.len() == 1 && item.windows[0].0 == fg {
                            minimize_window(fg);
                        } else if let Some(pos) = item.windows.iter().position(|(h, _)| *h == fg) {
                            let next = (pos + 1) % item.windows.len();
                            activate_window(item.windows[next].0);
                        } else {
                            activate_window(item.windows[0].0);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            let raw = hwnd.0 as isize;
            DOCK_STATE.with(|cell| {
                if let Some(shared) = cell.borrow_mut().as_mut() {
                    if let Some(inst) = shared.instances.get_mut(&raw) {
                        inst.drag_source_idx = None;
                        inst.pressed_idx = None;
                        inst.drag_active = false;
                        inst.drag_target_idx = None;
                    }
                }
            });
            paint_dock(hwnd);
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let raw = hwnd.0 as isize;
            let fg_raw = unsafe { GetForegroundWindow().0 as isize };

            enum RClickTarget {
                App(DockItem, MonitorInfo, i32, i32, FluentTokens, BackdropMode),
                Background(MonitorInfo, i32, i32, bool, bool, bool, FluentTokens, BackdropMode),
            }

            let target: Option<RClickTarget> = DOCK_STATE.with(|cell| {
                let borrow = cell.borrow();
                let shared = borrow.as_ref()?;
                let inst = shared.instances.get(&raw)?;
                let x_dip = x_px * 96.0 / (inst.monitor.dpi.max(96) as f32);
                let y_dip = y_px * 96.0 / (inst.monitor.dpi.max(96) as f32);
                if let Some(item) = hit_test_item(inst, x_dip, y_dip).and_then(|i| inst.items.get(i)) {
                    let center_dip = ((item.rect_dip.0 + item.rect_dip.2) * 0.5).round() as i32;
                    let anchor_x = inst.left_px + dip_to_px(center_dip, inst.monitor.dpi);
                    Some(RClickTarget::App(
                        item.clone(),
                        inst.monitor.clone(),
                        anchor_x,
                        inst.top_px,
                        inst.tokens,
                        inst.last_backdrop,
                    ))
                } else {
                    let anchor_x = inst.left_px + (x_px as i32);
                    Some(RClickTarget::Background(
                        inst.monitor.clone(),
                        anchor_x,
                        inst.bg_top_px,
                        inst.auto_hide,
                        inst.smart_auto_hide,
                        inst.magnification,
                        inst.tokens,
                        inst.last_backdrop,
                    ))
                }
            });

            if let Some(t) = target {
                PreviewPopup::hide();
                match t {
                    RClickTarget::App(item, mon, anchor_x, dock_top, tokens, backdrop) => {
                        if item.is_folder {
                            let entries = vec![
                                MenuEntry::Header(item.label.clone()),
                                MenuEntry::Item {
                                    label: "Open in Explorer".to_string(),
                                    icon: Some('\u{E8DA}'),
                                    checked: false,
                                    destructive: false,
                                    action: MenuAction::LaunchNew {
                                        exe_path: expand_env_path(&item.exe_path),
                                    },
                                },
                                MenuEntry::Separator,
                                MenuEntry::Item {
                                    label: "Remove Folder from Dock".to_string(),
                                    icon: Some('\u{E77A}'),
                                    checked: false,
                                    destructive: true,
                                    action: MenuAction::EmitUi(UiAction::UnpinFolder(
                                        item.exe_path.clone(),
                                    )),
                                },
                            ];
                            let gap_px = dip_to_px(10, mon.dpi);
                            DockContextMenu::show_entries(
                                anchor_x,
                                dock_top - gap_px,
                                true,
                                &mon,
                                entries,
                                tokens,
                                backdrop,
                            );
                        } else if item.is_recycle_bin {
                            let (count, bytes) = query_recycle_bin();
                            DockContextMenu::show_recycle_bin(
                                anchor_x, dock_top, &mon, count, bytes, tokens, backdrop,
                            );
                        } else {
                            let active_hwnd = item
                                .windows
                                .iter()
                                .find(|(h, _)| *h == fg_raw)
                                .map(|(h, _)| *h);
                            DockContextMenu::show_dock_app(
                                anchor_x,
                                dock_top,
                                &mon,
                                &item.label,
                                &item.app_key,
                                &item.exe_path,
                                item.is_pinned,
                                &item.windows,
                                active_hwnd,
                                tokens,
                                backdrop,
                            );
                        }
                    }
                    RClickTarget::Background(
                        mon,
                        anchor_x,
                        dock_top,
                        auto_hide,
                        smart_auto_hide,
                        magnification,
                        tokens,
                        backdrop,
                    ) => {
                        let entries = vec![
                            MenuEntry::Header("HazelDeck".to_string()),
                            MenuEntry::Item {
                                label: if auto_hide {
                                    "Turn Auto-Hide Off".to_string()
                                } else {
                                    "Turn Auto-Hide On".to_string()
                                },
                                icon: Some('\u{E737}'),
                                checked: auto_hide,
                                destructive: false,
                                action: MenuAction::ToggleDockAutoHide,
                            },
                            MenuEntry::Item {
                                label: if smart_auto_hide {
                                    "Smart Auto-Hide (Intellihide): On".to_string()
                                } else {
                                    "Smart Auto-Hide (Intellihide)".to_string()
                                },
                                icon: Some('\u{E740}'),
                                checked: smart_auto_hide,
                                destructive: false,
                                action: MenuAction::ToggleDockSmartAutoHide,
                            },
                            MenuEntry::Item {
                                label: if magnification {
                                    "Turn Magnification Off".to_string()
                                } else {
                                    "Turn Magnification On".to_string()
                                },
                                icon: Some('\u{E71E}'),
                                checked: magnification,
                                destructive: false,
                                action: MenuAction::ToggleDockMagnification,
                            },
                            MenuEntry::Separator,
                            MenuEntry::Item {
                                label: "HazelDeck Settings…".to_string(),
                                icon: Some('\u{E713}'),
                                checked: false,
                                destructive: false,
                                action: MenuAction::OpenSettings,
                            },
                        ];
                        let gap_px = dip_to_px(10, mon.dpi);
                        DockContextMenu::show_entries(
                            anchor_x,
                            dock_top - gap_px,
                            true,
                            &mon,
                            entries,
                            tokens,
                            backdrop,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_DROPFILES => {
            let hdrop = HDROP(wparam.0 as *mut _);
            let count = unsafe { DragQueryFileW(hdrop, 0xFFFF_FFFF, None) };
            let mut drop_pt = windows::Win32::Foundation::POINT::default();
            let has_pt = unsafe { DragQueryPoint(hdrop, &mut drop_pt).as_bool() };
            let raw = hwnd.0 as isize;

            enum DropTarget {
                None,
                RecycleBin,
                App {
                    exe_path: String,
                    working_dir: Option<String>,
                },
                Folder(String),
            }

            let drop_target = if has_pt {
                DOCK_STATE
                    .with(|cell| {
                        let borrow = cell.borrow();
                        let shared = borrow.as_ref()?;
                        let inst = shared.instances.get(&raw)?;
                        let x_dip =
                            (drop_pt.x as f32) * 96.0 / (inst.monitor.dpi.max(96) as f32);
                        let y_dip =
                            (drop_pt.y as f32) * 96.0 / (inst.monitor.dpi.max(96) as f32);
                        inst.items
                            .iter()
                            .find(|it| {
                                x_dip >= it.rect_dip.0 - 6.0
                                    && x_dip <= it.rect_dip.2 + 6.0
                                    && y_dip >= it.rect_dip.1 - 6.0
                                    && y_dip <= it.rect_dip.3 + 6.0
                            })
                            .map(|it| {
                                if it.is_recycle_bin {
                                    DropTarget::RecycleBin
                                } else if it.is_folder {
                                    DropTarget::Folder(it.exe_path.clone())
                                } else if !it.exe_path.is_empty() {
                                    DropTarget::App {
                                        exe_path: it.exe_path.clone(),
                                        working_dir: it.working_dir.clone(),
                                    }
                                } else {
                                    DropTarget::None
                                }
                            })
                    })
                    .unwrap_or(DropTarget::None)
            } else {
                DropTarget::None
            };

            info!(count, "Dock received WM_DROPFILES");
            let mut all_paths = Vec::new();
            for i in 0..count {
                let len = unsafe { DragQueryFileW(hdrop, i, None) };
                if len > 0 {
                    let mut buf = vec![0u16; (len as usize) + 1];
                    let copied = unsafe { DragQueryFileW(hdrop, i, Some(&mut buf)) };
                    let path = String::from_utf16_lossy(&buf[..copied as usize]);
                    all_paths.push(path);
                }
            }
            unsafe { DragFinish(hdrop) };

            match drop_target {
                DropTarget::RecycleBin => {
                    move_paths_to_recycle_bin(&all_paths);
                    DOCK_STATE.with(|cell| {
                        if let Some(shared) = cell.borrow_mut().as_mut() {
                            if let Some(inst) = shared.instances.get_mut(&raw) {
                                let bucket = dpi_to_bucket(inst.monitor.dpi);
                                let (bin_items, _) = query_recycle_bin();
                                let full = bin_items > 0;
                                if let Some(bin) =
                                    inst.items.iter_mut().find(|it| it.is_recycle_bin)
                                {
                                    bin.app_key = if full {
                                        "__recycle_bin_full__".to_string()
                                    } else {
                                        "__recycle_bin_empty__".to_string()
                                    };
                                    bin.icon_bgra =
                                        Some(render_recycle_bin_icon_bgra(full, bucket));
                                }
                            }
                        }
                    });
                    paint_dock(hwnd);
                }
                DropTarget::App {
                    exe_path,
                    working_dir,
                } => {
                    // Pass dropped file paths as quoted CLI arguments to the target app!
                    let joined = all_paths
                        .iter()
                        .map(|p| format!("\"{p}\""))
                        .collect::<Vec<_>>()
                        .join(" ");
                    launch_path_with_args(&exe_path, Some(&joined), working_dir.as_deref());
                }
                DropTarget::Folder(folder_path) => {
                    launch_path(&expand_env_path(&folder_path));
                }
                DropTarget::None => {
                    for path in all_paths {
                        if Path::new(&path).is_dir() {
                            DOCK_STATE.with(|cell| {
                                if let Some(shared) = cell.borrow().as_ref() {
                                    shared
                                        .bus
                                        .emit(ShellEvent::Ui(UiAction::PinDroppedFolder(path)));
                                }
                            });
                            continue;
                        }
                        let lower = path.to_ascii_lowercase();
                        if lower.ends_with(".exe")
                            || lower.ends_with(".lnk")
                            || lower.ends_with(".url")
                            || lower.ends_with(".bat")
                            || lower.ends_with(".cmd")
                        {
                            DOCK_STATE.with(|cell| {
                                if let Some(shared) = cell.borrow().as_ref() {
                                    shared
                                        .bus
                                        .emit(ShellEvent::Ui(UiAction::PinDroppedPath(path)));
                                }
                            });
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            // WS_EX_LAYERED overlay pixels are committed atomically via UpdateLayeredWindow.
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_dock_bg(bg_hwnd: HWND) {
    let bg_raw = bg_hwnd.0 as isize;
    DOCK_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(shared) = borrow.as_mut() else {
            return;
        };
        let Some(&overlay_raw) = shared.bg_to_overlay.get(&bg_raw) else {
            return;
        };
        let d2d = shared.d2d.clone();
        let Some(inst) = shared.instances.get_mut(&overlay_raw) else {
            return;
        };

        let mut client_rc = RECT::default();
        let (client_w, client_h) = if unsafe { GetClientRect(bg_hwnd, &mut client_rc).is_ok() } {
            (
                (client_rc.right - client_rc.left).max(1) as u32,
                (client_rc.bottom - client_rc.top).max(1) as u32,
            )
        } else {
            (inst.bg_width_px.max(1), inst.bg_height_px.max(1))
        };

        if inst.bg_target.is_none() {
            inst.bg_target = d2d
                .create_hwnd_target(bg_hwnd, client_w, client_h, inst.monitor.dpi)
                .ok();
        }
        let Some(rt) = inst.bg_target.as_ref() else {
            return;
        };

        unsafe {
            let cur_px = rt.GetPixelSize();
            if cur_px.width != client_w || cur_px.height != client_h {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: client_w,
                    height: client_h,
                });
            }
            let mut dpi_x = 0.0_f32;
            let mut dpi_y = 0.0_f32;
            rt.GetDpi(&mut dpi_x, &mut dpi_y);
            let target_dpi = inst.monitor.dpi.max(96) as f32;
            if (dpi_x - target_dpi).abs() > 0.1 || (dpi_y - target_dpi).abs() > 0.1 {
                rt.SetDpi(target_dpi, target_dpi);
            }
        }

        let tokens = inst.tokens;
        let paint_w_dip = (client_w as f32) * 96.0 / (inst.monitor.dpi.max(96) as f32);
        let paint_h_dip = (client_h as f32) * 96.0 / (inst.monitor.dpi.max(96) as f32);
        let vertical = is_vertical_edge(inst.edge);

        unsafe {
            rt.BeginDraw();
            if inst.hidden_for_autohide && inst.hide_progress.value >= 0.98 {
                rt.Clear(Some(&to_d2d_color(
                    super::theme::ColorRgba::from_rgba_u8(0, 0, 0, 0),
                )));
                let _ = rt.EndDraw(None, None);
                return;
            }
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(inst.last_backdrop),
            )));
            paint_glass_frame(
                rt,
                paint_w_dip,
                paint_h_dip,
                inst.corner_radius_dip,
                tokens,
            );

            let sep_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                .ok();

            // Tapered macOS-style glass separators seated cleanly inside the fixed-height pill
            for i in 0..inst.items.len().saturating_sub(1) {
                if has_divider_after(&inst.items, i, inst.show_running_divider) {
                    if let (Some(prev), Some(curr)) = (inst.items.get(i), inst.items.get(i + 1)) {
                        let (p0, p1) = if vertical {
                            let y = (prev.rect_dip.3 + curr.rect_dip.1) * 0.5;
                            let x0 = 11.0;
                            let x1 = (paint_w_dip - 11.0).max(x0 + 4.0);
                            (D2D_POINT_2F { x: x0, y }, D2D_POINT_2F { x: x1, y })
                        } else {
                            let x = (prev.rect_dip.2 + curr.rect_dip.0) * 0.5;
                            let top_y = 11.0;
                            let bot_y = (paint_h_dip - 13.0).max(top_y + 4.0);
                            (D2D_POINT_2F { x, y: top_y }, D2D_POINT_2F { x, y: bot_y })
                        };
                        let mid_col = tokens
                            .surface_border
                            .with_alpha((tokens.surface_border.a * 1.45).min(0.45));
                        let stops = [
                            D2D1_GRADIENT_STOP {
                                position: 0.0,
                                color: to_d2d_color(mid_col.with_alpha(0.0)),
                            },
                            D2D1_GRADIENT_STOP {
                                position: 0.22,
                                color: to_d2d_color(mid_col),
                            },
                            D2D1_GRADIENT_STOP {
                                position: 0.78,
                                color: to_d2d_color(mid_col),
                            },
                            D2D1_GRADIENT_STOP {
                                position: 1.0,
                                color: to_d2d_color(mid_col.with_alpha(0.0)),
                            },
                        ];
                        if let Ok(col) = rt.CreateGradientStopCollection(
                            &stops,
                            D2D1_GAMMA_2_2,
                            D2D1_EXTEND_MODE_CLAMP,
                        ) {
                            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                                startPoint: p0,
                                endPoint: p1,
                            };
                            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                                rt.DrawLine(p0, p1, &grad, 1.25, None);
                            }
                        } else if let Some(sb) = sep_brush.as_ref() {
                            rt.DrawLine(p0, p1, sb, 1.0, None);
                        }
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Dock glass D2D target lost; recreating immediately");
                    inst.bg_target = None;
                    let _ = InvalidateRect(bg_hwnd, None, false);
                }
            }
        }
    });
}

/// Paints a macOS-style Adaptive Tinted squircle backing behind a dock icon:
/// soft layered drop shadow, opaque vertical gradient subtly tinted with the app's dominant
/// brand color, and a crisp inner specular rim that brightens gently on hover.
unsafe fn paint_adaptive_squircle(
    rt: &ID2D1DCRenderTarget,
    rect: D2D_RECT_F,
    accent: ColorRgba,
    scale: f32,
    hover_a: f32,
    opacity: f32,
    is_dark: bool,
) {
    let w = (rect.right - rect.left).max(1.0);
    let h = (rect.bottom - rect.top).max(1.0);
    let corner = (w.min(h) * 0.24).clamp(6.0, 22.0);
    let elev = (scale - 1.0).max(0.0);

    unsafe {
        // 1. Soft two-layer drop shadow (deepens as the icon lifts and magnifies above the pill)
        let shadow_y = 2.0 + elev * 3.5 + hover_a * 1.2;
        let outer_alpha = (if is_dark { 0.22 } else { 0.10 }) * opacity;
        let inner_alpha = (if is_dark { 0.28 } else { 0.12 }) * opacity;
        let shadow_base = if is_dark {
            ColorRgba::from_rgba_u8(0, 0, 0, 255)
        } else {
            ColorRgba::from_rgba_u8(15, 23, 42, 255)
        };
        if let Ok(sb_outer) = rt.CreateSolidColorBrush(
            &to_d2d_color(shadow_base.with_alpha(outer_alpha)),
            None,
        ) {
            let sr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left - 1.0,
                    top: rect.top + shadow_y * 0.6,
                    right: rect.right + 1.0,
                    bottom: rect.bottom + shadow_y + 1.5,
                },
                radiusX: corner + 1.5,
                radiusY: corner + 1.5,
            };
            rt.FillRoundedRectangle(&sr, &sb_outer);
        }
        if let Ok(sb_inner) = rt.CreateSolidColorBrush(
            &to_d2d_color(shadow_base.with_alpha(inner_alpha)),
            None,
        ) {
            let sr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left,
                    top: rect.top + shadow_y * 0.4,
                    right: rect.right,
                    bottom: rect.bottom + shadow_y * 0.85,
                },
                radiusX: corner + 0.5,
                radiusY: corner + 0.5,
            };
            rt.FillRoundedRectangle(&sr, &sb_inner);
        }

        // 2. Opaque vertical gradient fill subtly tinted toward the app's brand accent
        let (top_col, bot_col) = if is_dark {
            (
                ColorRgba::from_rgba_u8(46, 54, 74, 255)
                    .blend(accent, 0.22)
                    .with_alpha(0.98 * opacity),
                ColorRgba::from_rgba_u8(24, 29, 43, 255)
                    .blend(accent, 0.16)
                    .with_alpha(0.98 * opacity),
            )
        } else {
            (
                ColorRgba::from_rgba_u8(255, 255, 255, 255)
                    .blend(accent, 0.08)
                    .with_alpha(0.98 * opacity),
                ColorRgba::from_rgba_u8(234, 240, 249, 255)
                    .blend(accent, 0.16)
                    .with_alpha(0.98 * opacity),
            )
        };
        let rr = D2D1_ROUNDED_RECT {
            rect,
            radiusX: corner,
            radiusY: corner,
        };
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(top_col),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(bot_col),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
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

        // 3. Crisp inner specular rim (brightens smoothly on hover — no transparent outer box)
        let rim_alpha = if is_dark {
            (0.22 + 0.18 * hover_a) * opacity
        } else {
            (0.85 + 0.12 * hover_a) * opacity
        };
        if let Ok(rim_b) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255).with_alpha(rim_alpha)),
            None,
        ) {
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: rect.left + 0.75,
                    top: rect.top + 0.75,
                    right: rect.right - 0.75,
                    bottom: rect.bottom - 0.75,
                },
                radiusX: (corner - 0.5).max(1.0),
                radiusY: (corner - 0.5).max(1.0),
            };
            rt.DrawRoundedRectangle(&inner_rr, &rim_b, 1.0, None);
        }

        // 4. Subtle outer hairline in Light mode so light tiles separate cleanly from bright wallpapers
        if !is_dark {
            if let Ok(hair_b) = rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba::from_rgba_u8(15, 23, 42, 255).with_alpha(0.10 * opacity)),
                None,
            ) {
                rt.DrawRoundedRectangle(&rr, &hair_b, 0.85, None);
            }
        }
    }
}

/// Paints a macOS-style unread notification badge pill anchored to the top-right shoulder of a
/// dock icon squircle, scaling smoothly with the icon's magnification and press inset.
unsafe fn paint_notification_badge(
    rt: &ID2D1DCRenderTarget,
    badge_fmt: &IDWriteTextFormat,
    tile_rect: D2D_RECT_F,
    tile_sz: f32,
    paint_w_dip: f32,
    paint_h_dip: f32,
    unread_count: usize,
    opacity: f32,
) {
    let txt = if unread_count > 99 {
        "99+".to_string()
    } else {
        unread_count.to_string()
    };

    // Unscaled pill geometry (at 44 DIP icon size); scaled uniformly via Direct2D transform
    // so both the pill and its digits grow smoothly with dock magnification.
    let bh = 16.0_f32;
    let bw = match txt.len() {
        0 | 1 => 16.0_f32,
        2 => 21.0_f32,
        _ => 27.0_f32,
    };
    let badge_scale = (tile_sz / 44.0).clamp(0.78, 1.65);
    let vis_bw = bw * badge_scale;
    let vis_bh = bh * badge_scale;

    // Anchor snugly onto the top-right curve of the squircle with a gentle, proportional overhang;
    // multi-digit pills expand inward to the left so they never collide with the next icon.
    let overhang = tile_sz * 0.035;
    let raw_cx = tile_rect.right - vis_bw * 0.5 + overhang;
    let raw_cy = tile_rect.top + vis_bh * 0.5 - overhang;
    let min_cx = vis_bw * 0.5 + 1.0;
    let max_cx = (paint_w_dip - vis_bw * 0.5 - 1.0).max(min_cx);
    let min_cy = vis_bh * 0.5 + 1.0;
    let max_cy = (paint_h_dip - vis_bh * 0.5 - 1.0).max(min_cy);
    let cx = raw_cx.clamp(min_cx, max_cx);
    let cy = raw_cy.clamp(min_cy, max_cy);

    let local_rect = D2D_RECT_F {
        left: -bw * 0.5,
        top: -bh * 0.5,
        right: bw * 0.5,
        bottom: bh * 0.5,
    };
    let radius = bh * 0.5;
    let badge_rr = D2D1_ROUNDED_RECT {
        rect: local_rect,
        radiusX: radius,
        radiusY: radius,
    };

    let scale_mat = Matrix3x2 {
        M11: badge_scale,
        M12: 0.0,
        M21: 0.0,
        M22: badge_scale,
        M31: cx,
        M32: cy,
    };
    let identity = Matrix3x2 {
        M11: 1.0,
        M12: 0.0,
        M21: 0.0,
        M22: 1.0,
        M31: 0.0,
        M32: 0.0,
    };

    unsafe {
        rt.SetTransform(&scale_mat);

        // 1. Soft layered drop shadow so the badge floats cleanly above the squircle
        if let Ok(sb_outer) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 255).with_alpha(0.18 * opacity)),
            None,
        ) {
            let shadow_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: local_rect.left - 0.6,
                    top: local_rect.top + 0.5,
                    right: local_rect.right + 0.6,
                    bottom: local_rect.bottom + 1.8,
                },
                radiusX: radius + 0.6,
                radiusY: radius + 0.6,
            };
            rt.FillRoundedRectangle(&shadow_rr, &sb_outer);
        }
        if let Ok(sb_inner) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 255).with_alpha(0.32 * opacity)),
            None,
        ) {
            let shadow_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: local_rect.left,
                    top: local_rect.top + 0.7,
                    right: local_rect.right,
                    bottom: local_rect.bottom + 1.1,
                },
                radiusX: radius,
                radiusY: radius,
            };
            rt.FillRoundedRectangle(&shadow_rr, &sb_inner);
        }

        // 2. Vibrant macOS-style red vertical gradient fill
        let stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(
                    ColorRgba::from_rgba_u8(255, 75, 66, 255).with_alpha(opacity),
                ),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(
                    ColorRgba::from_rgba_u8(218, 34, 44, 255).with_alpha(opacity),
                ),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F {
                    x: 0.0,
                    y: local_rect.top,
                },
                endPoint: D2D_POINT_2F {
                    x: 0.0,
                    y: local_rect.bottom,
                },
            };
            if let Ok(grad) = rt.CreateLinearGradientBrush(&props, None, &col) {
                rt.FillRoundedRectangle(&badge_rr, &grad);
            }
        } else if let Ok(red_b) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(239, 53, 55, 255).with_alpha(opacity)),
            None,
        ) {
            rt.FillRoundedRectangle(&badge_rr, &red_b);
        }

        // 3. Delicate inner specular rim so the pill separates crisply even over red/orange icons
        if let Ok(rim_b) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255).with_alpha(0.28 * opacity)),
            None,
        ) {
            let inner_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: local_rect.left + 0.45,
                    top: local_rect.top + 0.45,
                    right: local_rect.right - 0.45,
                    bottom: local_rect.bottom - 0.45,
                },
                radiusX: (radius - 0.45).max(1.0),
                radiusY: (radius - 0.45).max(1.0),
            };
            rt.DrawRoundedRectangle(&inner_rr, &rim_b, 0.75, None);
        }

        // 4. Optically centered crisp white digits (slight upward nudge compensates for Segoe UI descender space)
        if let Ok(white_b) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255).with_alpha(opacity)),
            None,
        ) {
            let wtxt: Vec<u16> = txt.encode_utf16().collect();
            let text_rect = D2D_RECT_F {
                left: local_rect.left,
                top: local_rect.top - 0.45,
                right: local_rect.right,
                bottom: local_rect.bottom - 0.45,
            };
            rt.DrawText(
                &wtxt,
                badge_fmt,
                &text_rect,
                &white_b,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }

        rt.SetTransform(&identity);
    }
}

fn paint_dock(hwnd: HWND) {
    let raw = hwnd.0 as isize;
    let mut needs_retry = false;
    DOCK_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(shared) = borrow.as_mut() else {
            return;
        };
        let d2d = shared.d2d.clone();
        let monogram_fmt = shared.monogram_fmt.clone();
        let badge_fmt = shared.badge_fmt.clone();
        let folder_icon_fmt = shared.folder_icon_fmt.clone();

        let Some(inst) = shared.instances.get_mut(&raw) else {
            return;
        };

        let client_w = inst.width_px.max(1);
        let client_h = inst.height_px.max(1);
        if !inst.overlay.ensure_size(client_w, client_h) {
            return;
        }
        if inst.overlay.target.is_none() {
            inst.bitmaps.clear();
            inst.overlay.target = d2d.create_dc_render_target(inst.monitor.dpi).ok();
        }
        let Some(rt) = inst.overlay.target.clone() else {
            return;
        };

        let target_dpi = inst.monitor.dpi.max(96) as f32;
        let bind_rc = RECT {
            left: 0,
            top: 0,
            right: client_w as i32,
            bottom: client_h as i32,
        };
        unsafe {
            let mut dpi_x = 0.0_f32;
            let mut dpi_y = 0.0_f32;
            rt.GetDpi(&mut dpi_x, &mut dpi_y);
            if (dpi_x - target_dpi).abs() > 0.1 || (dpi_y - target_dpi).abs() > 0.1 {
                rt.SetDpi(target_dpi, target_dpi);
            }
            if rt.BindDC(inst.overlay.mem_dc, &bind_rc).is_err() {
                return;
            }
        }

        let tokens = inst.tokens;
        let paint_w_dip = (client_w as f32) * 96.0 / target_dpi;
        let paint_h_dip = (client_h as f32) * 96.0 / target_dpi;
        let vertical = is_vertical_edge(inst.edge);
        let pill_rect = match inst.edge {
            DockEdge::Bottom => D2D_RECT_F {
                left: 0.0,
                top: (paint_h_dip - inst.base_dock_thick_dip).max(0.0),
                right: paint_w_dip,
                bottom: paint_h_dip,
            },
            DockEdge::Left => D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: inst.base_dock_thick_dip.min(paint_w_dip),
                bottom: paint_h_dip,
            },
            DockEdge::Right => D2D_RECT_F {
                left: (paint_w_dip - inst.base_dock_thick_dip).max(0.0),
                top: 0.0,
                right: paint_w_dip,
                bottom: paint_h_dip,
            },
        };

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 0))));

            // Invisible alpha=1/255 hit-catch surface covering ONLY the fixed glass pill region so
            // gaps/dividers inside the pill stay interactive while empty breakout headroom above
            // the pill remains alpha=0 (click-through to desktop windows).
            if let Ok(hit_b) = rt.CreateSolidColorBrush(
                &to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 1)),
                None,
            ) {
                let hit_rr = D2D1_ROUNDED_RECT {
                    rect: pill_rect,
                    radiusX: inst.corner_radius_dip,
                    radiusY: inst.corner_radius_dip,
                };
                rt.FillRoundedRectangle(&hit_rr, &hit_b);
            }

            if !(inst.hidden_for_autohide && inst.hide_progress.value >= 0.98) {
                let accent_brush = rt
                    .CreateSolidColorBrush(&to_d2d_color(tokens.accent), None)
                    .ok();
                let dot_brush = rt
                    .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                    .ok();
                let text_brush = rt
                    .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                    .ok();

                for (idx, item) in inst.items.iter().enumerate() {
                    let (l, t, r, b) = item.rect_dip;
                    let scale = inst
                        .scales
                        .get(idx)
                        .map(|s| s.value.clamp(0.95, DOCK_MAX_MAG_SCALE))
                        .unwrap_or(1.0);
                    let hover_a = inst
                        .hover_alphas
                        .get(idx)
                        .map(|s| s.value.clamp(0.0, 1.0))
                        .unwrap_or(0.0);
                    let is_pressed = inst.pressed_idx == Some(idx) && !inst.drag_active;
                    let bounce = inst
                        .bounces
                        .get(idx)
                        .map(|s| s.value.clamp(-4.0, 0.0))
                        .unwrap_or(0.0);
                    // Smooth breakout lift: subtle extra upward/outward float as icons magnify above the pill
                    let mag_lift = (scale - 1.0).max(0.0) * -6.0;
                    let lift = if is_pressed {
                        0.0
                    } else {
                        -2.0 * hover_a + mag_lift
                    };
                    let (sl, sr, st_y, sb_y) = match inst.edge {
                        DockEdge::Bottom => {
                            let min_dy = (2.5 - t).min(0.0);
                            let max_dy = (paint_h_dip - 8.5 - b).max(0.0);
                            let dy = (bounce + lift).clamp(min_dy, max_dy);
                            (l, r, t + dy, b + dy)
                        }
                        DockEdge::Left => {
                            let min_dx = (5.5 - l).min(0.0);
                            let max_dx = (paint_w_dip - 2.5 - r).max(0.0);
                            let dx = (-(bounce + lift)).clamp(min_dx, max_dx);
                            (l + dx, r + dx, t, b)
                        }
                        DockEdge::Right => {
                            let min_dx = (2.5 - l).min(0.0);
                            let max_dx = (paint_w_dip - 5.5 - r).max(0.0);
                            let dx = (bounce + lift).clamp(min_dx, max_dx);
                            (l + dx, r + dx, t, b)
                        }
                    };

                // Upload cached BGRA icon & analyze dominant brand color once per app_key
                if !inst.bitmaps.contains_key(&item.app_key) {
                    if let Some(icon) = item.icon_bgra.as_ref() {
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
                                width: icon.width,
                                height: icon.height,
                            },
                            Some(icon.bgra.as_ptr() as *const _),
                            icon.width * 4,
                            &props,
                        ) {
                            inst.bitmaps.insert(item.app_key.clone(), bmp);
                        }
                    }
                }
                if !inst.icon_styles.contains_key(&item.app_key) {
                    if item.is_recycle_bin {
                        inst.icon_styles.insert(
                            item.app_key.clone(),
                            IconStyleInfo {
                                accent: ColorRgba::from_rgba_u8(120, 140, 168, 255),
                                full_bleed: false,
                            },
                        );
                    } else if let Some(icon) = item.icon_bgra.as_ref() {
                        let accent = extract_album_accent(
                            icon.width,
                            icon.height,
                            &icon.bgra,
                            tokens.accent,
                        );
                        let full_bleed =
                            is_icon_full_bleed(icon.width, icon.height, &icon.bgra);
                        inst.icon_styles
                            .insert(item.app_key.clone(), IconStyleInfo { accent, full_bleed });
                    }
                }

                let style_info = inst.icon_styles.get(&item.app_key).copied().unwrap_or(
                    IconStyleInfo {
                        accent: tokens.accent,
                        full_bleed: false,
                    },
                );
                let item_opacity = if inst.drag_active && inst.drag_source_idx == Some(idx) {
                    0.32
                } else {
                    1.0
                };

                // Tactile press compression (subtle squish on mouse-down)
                let press_inset = if is_pressed { 1.5 } else { 0.0 };
                let tile_rect = D2D_RECT_F {
                    left: sl + press_inset,
                    top: st_y + press_inset,
                    right: sr - press_inset,
                    bottom: sb_y - press_inset,
                };
                let tile_sz = (tile_rect.right - tile_rect.left)
                    .min(tile_rect.bottom - tile_rect.top)
                    .max(1.0);

                // Draw the Adaptive Tinted squircle behind standard/transparent icons;
                // full-bleed squircle icons (like HazelDeck's own app icon) already provide
                // their own rounded tile surface, so render them edge-to-edge without double boxing.
                let use_full_bleed =
                    !item.is_folder && style_info.full_bleed && inst.bitmaps.contains_key(&item.app_key);
                if !use_full_bleed {
                    paint_adaptive_squircle(
                        &rt,
                        tile_rect,
                        style_info.accent,
                        scale,
                        hover_a,
                        item_opacity,
                        tokens.is_dark,
                    );
                }

                // Seat the icon inside the filled squircle (or edge-to-edge if already full-bleed)
                let icon_pad = if use_full_bleed {
                    0.0
                } else {
                    (tile_sz * 0.15).max(4.0)
                };
                let icon_rect = D2D_RECT_F {
                    left: tile_rect.left + icon_pad,
                    top: tile_rect.top + icon_pad,
                    right: tile_rect.right - icon_pad,
                    bottom: tile_rect.bottom - icon_pad,
                };

                if item.is_folder {
                    // Render Fluent stacked folder card seated inside the adaptive squircle
                    let back_sheet = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: icon_rect.left + 3.0,
                            top: icon_rect.top - 0.5,
                            right: icon_rect.right - 3.0,
                            bottom: icon_rect.bottom - 4.0,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    };
                    if let Ok(sb) = rt.CreateSolidColorBrush(
                        &to_d2d_color(tokens.accent.with_alpha(0.32 * item_opacity)),
                        None,
                    ) {
                        rt.FillRoundedRectangle(&back_sheet, &sb);
                    }
                    let front = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: icon_rect.left + 0.5,
                            top: icon_rect.top + 2.5,
                            right: icon_rect.right - 0.5,
                            bottom: icon_rect.bottom - 0.5,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    if let Ok(fb) = rt.CreateSolidColorBrush(
                        &to_d2d_color(tokens.accent.with_alpha(0.90 * item_opacity)),
                        None,
                    ) {
                        rt.FillRoundedRectangle(&front, &fb);
                    }
                    if let Ok(white_b) = rt.CreateSolidColorBrush(
                        &to_d2d_color(
                            ColorRgba::from_rgba_u8(255, 255, 255, 245).with_alpha(item_opacity),
                        ),
                        None,
                    ) {
                        draw_fluent_glyph(
                            &rt.clone().into(),
                            &folder_icon_fmt,
                            &white_b,
                            '\u{E8B7}',
                            front.rect,
                        );
                    }
                } else if let Some(bmp) = inst.bitmaps.get(&item.app_key) {
                    rt.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        item_opacity,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else if let Some(tb) = text_brush.as_ref() {
                    let initial: Vec<u16> = item
                        .label
                        .chars()
                        .next()
                        .unwrap_or('A')
                        .to_string()
                        .encode_utf16()
                        .collect();
                    rt.DrawText(
                        &initial,
                        &monogram_fmt,
                        &icon_rect,
                        tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                // Fluent thin progress strip beneath icon (for active copy/download/install windows)
                if let Some(prog) = item.progress {
                    let p = prog.clamp(0.02, 1.0);
                    let bar_l = sl + 4.0;
                    let bar_r = sr - 4.0;
                    let bar_y = (sb_y - 2.0).min(paint_h_dip - 8.5);
                    if bar_r > bar_l + 4.0 {
                        if let Ok(trk) = rt.CreateSolidColorBrush(
                            &to_d2d_color(tokens.surface_border.with_alpha(0.55)),
                            None,
                        ) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: bar_l,
                                        top: bar_y,
                                        right: bar_r,
                                        bottom: bar_y + 3.0,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                },
                                &trk,
                            );
                        }
                        if let Some(ab) = accent_brush.as_ref() {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: bar_l,
                                        top: bar_y,
                                        right: bar_l + (bar_r - bar_l) * p,
                                        bottom: bar_y + 3.0,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                },
                                ab,
                            );
                        }
                    }
                }

                // Unread notification badge pill in top-right corner of the icon
                if item.unread_count > 0 {
                    paint_notification_badge(
                        &rt,
                        &badge_fmt,
                        tile_rect,
                        tile_sz,
                        paint_w_dip,
                        paint_h_dip,
                        item.unread_count,
                        item_opacity,
                    );
                }

                // Sleek running indicator pill / dot (below icon for Bottom, side edge for Left/Right)
                if !item.windows.is_empty() {
                    if vertical {
                        let cy = (t + b) * 0.5;
                        let ind_x = if inst.edge == DockEdge::Left {
                            4.5
                        } else {
                            paint_w_dip - 4.5
                        };
                        let half_len = if item.is_active { 7.0 } else { 2.2 };
                        let br_opt = if item.is_active {
                            accent_brush.as_ref()
                        } else {
                            dot_brush.as_ref()
                        };
                        if let Some(br) = br_opt {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: ind_x - 1.5,
                                        top: cy - half_len,
                                        right: ind_x + 1.5,
                                        bottom: cy + half_len,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                },
                                br,
                            );
                        }
                    } else {
                        let cx = (l + r) * 0.5;
                        let ind_y = paint_h_dip - 4.5;
                        if item.is_active {
                            // Soft accent glow behind active pill
                            if let Ok(glow) = rt.CreateSolidColorBrush(
                                &to_d2d_color(tokens.accent.with_alpha(0.32)),
                                None,
                            ) {
                                let gpill = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx - 9.0,
                                        top: ind_y - 2.5,
                                        right: cx + 9.0,
                                        bottom: ind_y + 2.5,
                                    },
                                    radiusX: 2.5,
                                    radiusY: 2.5,
                                };
                                rt.FillRoundedRectangle(&gpill, &glow);
                            }
                            if let Some(ab) = accent_brush.as_ref() {
                                let pill = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cx - 7.0,
                                        top: ind_y - 1.5,
                                        right: cx + 7.0,
                                        bottom: ind_y + 1.5,
                                    },
                                    radiusX: 1.5,
                                    radiusY: 1.5,
                                };
                                rt.FillRoundedRectangle(&pill, ab);
                            }
                        } else if let Some(br) = dot_brush.as_ref() {
                            let dot = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - 2.2,
                                    top: ind_y - 1.5,
                                    right: cx + 2.2,
                                    bottom: ind_y + 1.5,
                                },
                                radiusX: 1.5,
                                radiusY: 1.5,
                            };
                            rt.FillRoundedRectangle(&dot, br);
                        }
                    }
                }
            }

            // Live drop-target insertion line + smooth floating ghost icon while dragging
            if inst.drag_active {
                let dragged_off = if vertical {
                    inst.drag_cursor_x_dip < -DOCK_UNPIN_OFF_DIP
                        || inst.drag_cursor_x_dip > inst.width_dip + DOCK_UNPIN_OFF_DIP
                } else {
                    inst.drag_cursor_y_dip < -DOCK_UNPIN_OFF_DIP
                        || inst.drag_cursor_y_dip > inst.height_dip + DOCK_UNPIN_OFF_DIP
                };
                let src_is_pinned = inst
                    .drag_source_idx
                    .and_then(|i| inst.items.get(i))
                    .map(|it| it.is_pinned)
                    .unwrap_or(false);
                let will_unpin = src_is_pinned
                    && (dragged_off
                        || is_past_pinned_divider(
                            &inst.items,
                            inst.drag_cursor_x_dip,
                            inst.drag_cursor_y_dip,
                            inst.edge,
                        ));
                if !will_unpin {
                    if let (Some(slot), Some(ab)) = (inst.drag_target_idx, accent_brush.as_ref()) {
                        let x = if let Some(it) = inst.items.get(slot) {
                            it.rect_dip.0 - DOCK_ITEM_GAP_DIP * 0.5
                        } else if let Some(last) = inst.items.last() {
                            last.rect_dip.2 + DOCK_ITEM_GAP_DIP * 0.5
                        } else {
                            DOCK_PAD_X_DIP
                        };
                        rt.DrawLine(
                            D2D_POINT_2F {
                                x,
                                y: pill_rect.top + 8.0,
                            },
                            D2D_POINT_2F {
                                x,
                                y: pill_rect.bottom - 8.0,
                            },
                            ab,
                            2.0,
                            None,
                        );
                    }
                }

                if let Some(src_idx) = inst.drag_source_idx {
                    if let Some(src_item) = inst.items.get(src_idx) {
                        let icon_w = src_item.rect_dip.2 - src_item.rect_dip.0;
                        let icon_h = src_item.rect_dip.3 - src_item.rect_dip.1;
                        let ghost_left = (inst.drag_cursor_x_dip - icon_w * 0.5)
                            .clamp(4.0, (inst.width_dip - icon_w - 4.0).max(4.0));
                        let ghost_top = (src_item.rect_dip.1 - 3.0).max(2.0);
                        let ghost_tile = D2D_RECT_F {
                            left: ghost_left,
                            top: ghost_top,
                            right: ghost_left + icon_w,
                            bottom: ghost_top + icon_h,
                        };
                        let ghost_style = inst
                            .icon_styles
                            .get(&src_item.app_key)
                            .copied()
                            .unwrap_or(IconStyleInfo {
                                accent: tokens.accent,
                                full_bleed: false,
                            });
                        let ghost_alpha = if will_unpin { 0.30 } else { 0.90 };
                        paint_adaptive_squircle(
                            &rt,
                            ghost_tile,
                            ghost_style.accent,
                            1.15,
                            1.0,
                            ghost_alpha,
                            tokens.is_dark,
                        );
                        let gpad = if ghost_style.full_bleed {
                            (icon_w.min(icon_h) * 0.05).max(1.5)
                        } else {
                            (icon_w.min(icon_h) * 0.15).max(4.0)
                        };
                        let ghost_rect = D2D_RECT_F {
                            left: ghost_tile.left + gpad,
                            top: ghost_tile.top + gpad,
                            right: ghost_tile.right - gpad,
                            bottom: ghost_tile.bottom - gpad,
                        };
                        if let Some(bmp) = inst.bitmaps.get(&src_item.app_key) {
                            rt.DrawBitmap(
                                bmp,
                                Some(&ghost_rect),
                                ghost_alpha,
                                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                None,
                            );
                        }
                    }
                }
            }
            } // end if !hidden_for_autohide

            match rt.EndDraw(None, None) {
                Ok(()) => {
                    let pt_dst = POINT {
                        x: inst.left_px,
                        y: inst.top_px,
                    };
                    let pt_src = POINT { x: 0, y: 0 };
                    let size = SIZE {
                        cx: client_w as i32,
                        cy: client_h as i32,
                    };
                    let blend = BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    };
                    let _ = UpdateLayeredWindow(
                        hwnd,
                        None,
                        Some(&pt_dst),
                        Some(&size),
                        inst.overlay.mem_dc,
                        Some(&pt_src),
                        COLORREF(0),
                        Some(&blend),
                        ULW_ALPHA,
                    );
                }
                Err(err) => {
                    if err.code() == D2DERR_RECREATE_TARGET {
                        warn!("Dock overlay D2D target lost; recreating immediately");
                        inst.overlay.target = None;
                        inst.bitmaps.clear();
                        needs_retry = true;
                    }
                }
            }
        }
    });
    if needs_retry {
        paint_dock(hwnd);
    }
}

fn compute_drop_slot_index(items: &[DockItem], x_dip: f32, y_dip: f32, edge: DockEdge) -> usize {
    let vertical = is_vertical_edge(edge);
    let cursor = if vertical { y_dip } else { x_dip };
    for (idx, item) in items.iter().enumerate() {
        let mid = if vertical {
            (item.rect_dip.1 + item.rect_dip.3) * 0.5
        } else {
            (item.rect_dip.0 + item.rect_dip.2) * 0.5
        };
        if cursor < mid {
            return idx;
        }
    }
    items.len()
}

/// Returns true when the cursor has crossed past the divider separating
/// pinned apps from unpinned running apps.
fn is_past_pinned_divider(items: &[DockItem], x_dip: f32, y_dip: f32, edge: DockEdge) -> bool {
    let Some(last_pinned) = items.iter().rfind(|i| i.is_pinned) else {
        return false;
    };
    if is_vertical_edge(edge) {
        let divider_y = last_pinned.rect_dip.3 + DOCK_DIVIDER_GAP_DIP * 0.5;
        y_dip > divider_y
    } else {
        let divider_x = last_pinned.rect_dip.2 + DOCK_DIVIDER_GAP_DIP * 0.5;
        x_dip > divider_x
    }
}

/// Returns true if the cursor is currently within the Dock's reveal zone (including the
/// outer edge margin strip so resting at the screen edge never blinks).
fn cursor_in_dock_zone(inst: &DockInstance) -> bool {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt).is_err() } {
        return false;
    }
    match inst.edge {
        DockEdge::Bottom => {
            let left = inst.left_px;
            let right = inst.left_px + inst.width_px as i32;
            let top = inst.rest_top_px.min(inst.top_px);
            let bottom = inst.monitor.bounds.bottom;
            pt.x >= left && pt.x < right && pt.y >= top && pt.y <= bottom
        }
        DockEdge::Left => {
            let left = inst.monitor.bounds.left;
            let right = (inst.rest_left_px + inst.width_px as i32).max(left + 6);
            let top = inst.rest_top_px;
            let bottom = inst.rest_top_px + inst.height_px as i32;
            pt.x >= left && pt.x <= right && pt.y >= top && pt.y < bottom
        }
        DockEdge::Right => {
            let right = inst.monitor.bounds.right;
            let left = inst.rest_left_px.min(right - 6);
            let top = inst.rest_top_px;
            let bottom = inst.rest_top_px + inst.height_px as i32;
            pt.x >= left && pt.x <= right && pt.y >= top && pt.y < bottom
        }
    }
}

/// Intellihide check: returns `true` if any visible, non-minimized, non-cloaked top-level
/// application window on `mon` overlaps `dock_rect`.
fn is_dock_occluded_on_monitor(mon: &MonitorInfo, dock_rect: RECT) -> bool {
    struct Ctx {
        my_pid: u32,
        mon_bounds: RECT,
        dock_rect: RECT,
        occluded: bool,
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut Ctx) };
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
                return BOOL(1);
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 || pid == ctx.my_pid {
                return BOOL(1);
            }
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if (ex & WS_EX_TOOLWINDOW.0) != 0 && (ex & WS_EX_APPWINDOW.0) == 0 {
                return BOOL(1);
            }
            let mut cloaked: u32 = 0;
            if DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                size_of::<u32>() as u32,
            )
            .is_ok()
                && cloaked != 0
            {
                return BOOL(1);
            }
            let mut cls_buf = [0u16; 64];
            let cls_len = GetClassNameW(hwnd, &mut cls_buf) as usize;
            if cls_len > 0 {
                let cls = String::from_utf16_lossy(&cls_buf[..cls_len]);
                if matches!(
                    cls.as_str(),
                    "Progman"
                        | "WorkerW"
                        | "Shell_TrayWnd"
                        | "Shell_SecondaryTrayWnd"
                        | "Windows.UI.Core.CoreWindow"
                ) {
                    return BOOL(1);
                }
            }
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_err() {
                return BOOL(1);
            }
            if r.right <= r.left || r.bottom <= r.top {
                return BOOL(1);
            }
            // Only consider windows that intersect this monitor's bounds and the Dock resting rect.
            let on_mon = r.left < ctx.mon_bounds.right
                && r.right > ctx.mon_bounds.left
                && r.top < ctx.mon_bounds.bottom
                && r.bottom > ctx.mon_bounds.top;
            let overlaps_dock = r.left < ctx.dock_rect.right
                && r.right > ctx.dock_rect.left
                && r.top < ctx.dock_rect.bottom
                && r.bottom > ctx.dock_rect.top;
            if on_mon && overlaps_dock {
                ctx.occluded = true;
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    let mut ctx = Ctx {
        my_pid: unsafe { GetCurrentProcessId() },
        mon_bounds: RECT {
            left: mon.bounds.left,
            top: mon.bounds.top,
            right: mon.bounds.right,
            bottom: mon.bounds.bottom,
        },
        dock_rect,
        occluded: false,
    };
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM((&mut ctx as *mut Ctx) as isize));
    }
    ctx.occluded
}
