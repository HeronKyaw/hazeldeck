use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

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
    DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_CONTROL, VK_DELETE,
    VK_DOWN, VK_ESCAPE, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, LauncherFolderConfig, LauncherStyle};
use crate::index::{AppCategory, IndexedApp, fuzzy_score};
use crate::ipc::{EventBus, IconData, ShellEvent, UiAction};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::platform::win_events::launch_path;
use crate::state::ShellState;
use crate::state::icons::dpi_to_bucket;

use super::components::paint_popover_shadow;
use super::d2d::{D2dContext, to_d2d_color};
use super::dock_menu::DockContextMenu;
use super::icons_vec::draw_search_icon;
use super::theme::{
    ColorRgba, FluentTokens, apply_dwm_surface_style, paint_ambient_glow, paint_badge_pill,
    paint_elevated_card, paint_glass_frame,
};

const LAUNCHER_W_DIP: i32 = 860;
const LAUNCHER_H_DIP: i32 = 640;
const HEADER_H_DIP: f32 = 58.0;
const CAT_BAR_H_DIP: f32 = 34.0;
const GRID_TOP_DIP: f32 = HEADER_H_DIP + CAT_BAR_H_DIP;
const FOOTER_H_DIP: f32 = 44.0;
const GRID_PAD_X_DIP: f32 = 22.0;
const GRID_PAD_Y_DIP: f32 = 8.0;
const GRID_COLS: usize = 6;
const GRID_ROWS: usize = 4;
const PAGE_SIZE: usize = GRID_COLS * GRID_ROWS;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LauncherCategory {
    All,
    Apps,
    Dev,
    Games,
    Media,
    System,
}

impl LauncherCategory {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Apps,
        Self::Dev,
        Self::Games,
        Self::Media,
        Self::System,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Apps => "Apps",
            Self::Dev => "Dev",
            Self::Games => "Games",
            Self::Media => "Media",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone)]
enum GridEntry {
    Folder {
        name: String,
        app_indices: Vec<usize>,
    },
    App(usize),
}

struct LauncherState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    input_fmt: IDWriteTextFormat,
    label_fmt: IDWriteTextFormat,
    meta_fmt: IDWriteTextFormat,
    monogram_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    monitor: Option<MonitorInfo>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    left_px: i32,
    top_px: i32,
    style: LauncherStyle,
    icon_size_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    dwm_styled: bool,
    visible: bool,
    query: String,
    active_category: LauncherCategory,
    all_apps: Vec<IndexedApp>,
    hidden_keys: HashSet<String>,
    folders: Vec<LauncherFolderConfig>,
    grid_entries: Vec<GridEntry>,
    pinned_keys: HashSet<String>,
    icons_bgra: HashMap<String, IconData>,
    page: usize,
    selected_in_page: usize,
    hovered_in_page: Option<usize>,
    hovered_cat: Option<LauncherCategory>,
    cat_btn_rects: Vec<((f32, f32, f32, f32), LauncherCategory)>,
    open_folder: Option<String>,
    folder_panel_rect: (f32, f32, f32, f32),
    folder_tile_rects: Vec<((f32, f32, f32, f32), usize)>,
    hovered_folder_app: Option<usize>,
    drag_src_app: Option<(usize, f32, f32)>,
    drag_active: bool,
    drag_cursor_dip: (f32, f32),
    tracking_mouse: bool,
    prev_btn_rect: (f32, f32, f32, f32),
    next_btn_rect: (f32, f32, f32, f32),
}

thread_local! {
    static LAUNCHER_STATE: RefCell<Option<LauncherState>> = const { RefCell::new(None) };
}

/// Fluent App Launcher grid sharing the daemon's app index (`Ctrl+Alt+Space` or TopBar).
pub struct LauncherSurface;

impl LauncherSurface {
    pub fn init(d2d: D2dContext, bus: EventBus, state: &ShellState) -> windows::core::Result<Self> {
        let input_fmt = d2d.create_text_format_weighted(16.0, false)?;
        let label_fmt = d2d.create_text_format_weighted(11.5, false)?;
        let meta_fmt = d2d.create_text_format_weighted(11.5, true)?;
        let monogram_fmt = d2d.create_text_format_weighted(16.0, true)?;

        unsafe {
            let _ = input_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = input_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            let _ = meta_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = meta_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = monogram_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = monogram_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(launcher_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Launcher"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Launcher"),
                w!("HazelDeck Launcher"),
                WS_POPUP,
                0,
                0,
                LAUNCHER_W_DIP,
                LAUNCHER_H_DIP,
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

        LAUNCHER_STATE.with(|cell| {
            *cell.borrow_mut() = Some(LauncherState {
                hwnd,
                d2d,
                bus,
                input_fmt,
                label_fmt,
                meta_fmt,
                monogram_fmt,
                target: None,
                bitmaps: HashMap::new(),
                monitor: None,
                dpi: 96,
                width_px: LAUNCHER_W_DIP as u32,
                height_px: LAUNCHER_H_DIP as u32,
                width_dip: LAUNCHER_W_DIP as f32,
                height_dip: LAUNCHER_H_DIP as f32,
                left_px: 0,
                top_px: 0,
                style: state.config.launcher.style,
                icon_size_dip: state.config.launcher.icon_size_dip as f32,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                dwm_styled: false,
                visible: false,
                query: String::new(),
                active_category: LauncherCategory::All,
                all_apps: state.indexed_apps.clone(),
                hidden_keys: collect_hidden_keys(state),
                folders: state.config.launcher.folders.clone(),
                grid_entries: Vec::new(),
                pinned_keys: collect_pinned_keys(state),
                icons_bgra: HashMap::new(),
                page: 0,
                selected_in_page: 0,
                hovered_in_page: None,
                hovered_cat: None,
                cat_btn_rects: Vec::new(),
                open_folder: None,
                folder_panel_rect: (0.0, 0.0, 0.0, 0.0),
                folder_tile_rects: Vec::new(),
                hovered_folder_app: None,
                drag_src_app: None,
                drag_active: false,
                drag_cursor_dip: (0.0, 0.0),
                tracking_mouse: false,
                prev_btn_rect: (0.0, 0.0, 0.0, 0.0),
                next_btn_rect: (0.0, 0.0, 0.0, 0.0),
            });
        });

        Ok(Self)
    }

    pub fn toggle(&self, state: &ShellState) {
        let is_vis = LAUNCHER_STATE.with(|cell| {
            cell.borrow().as_ref().map(|s| s.visible).unwrap_or(false)
        });
        if is_vis {
            Self::hide();
        } else {
            self.show(state);
        }
    }

    /// Returns `true` when the Fullscreen App Launcher is currently visible on `monitor_id`.
    /// Used by TopBar and Dock so their `SetWindowPos` updates pass `SWP_NOZORDER` and never
    /// pop over the fullscreen Launcher.
    pub fn is_fullscreen_visible_on(monitor_id: &str) -> bool {
        LAUNCHER_STATE.with(|cell| {
            cell.borrow().as_ref().is_some_and(|s| {
                s.visible
                    && s.style == LauncherStyle::Fullscreen
                    && s.monitor.as_ref().is_some_and(|m| m.id == monitor_id)
            })
        })
    }

    pub fn show(&self, state: &ShellState) {
        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        let show_info: Option<(HWND, i32, i32, i32, i32, EventBus, Vec<String>)> =
            LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;

                let prev_dark = st.tokens.is_dark;
                let prev_backdrop = st.backdrop;
                st.monitor = Some(mon.clone());
                st.tokens = state.tokens;
                st.backdrop = state.config.general.backdrop;
                st.style = state.config.launcher.style;
                st.icon_size_dip = state.config.launcher.icon_size_dip as f32;
                st.all_apps = state.indexed_apps.clone();
                st.hidden_keys = collect_hidden_keys(state);
                st.folders = state.config.launcher.folders.clone();
                st.pinned_keys = collect_pinned_keys(state);
                st.query.clear();
                st.open_folder = None;
                st.drag_src_app = None;
                st.drag_active = false;
                st.page = 0;
                st.selected_in_page = 0;
                st.hovered_in_page = None;
                st.visible = true;
                if !st.dwm_styled || prev_dark != st.tokens.is_dark || prev_backdrop != st.backdrop {
                    let eff_backdrop = match st.backdrop {
                        BackdropMode::Mica => BackdropMode::Acrylic,
                        other => other,
                    };
                    apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);
                    st.dwm_styled = true;
                }
                let (left, top, w_px, h_px) = compute_and_resize_launcher_target(st)?;
                st.left_px = left;
                st.top_px = top;
                rebuild_filter(st);
                sync_visible_page_icons_from_cache(st, state);
                let missing = collect_missing_icon_paths(st);
                Some((st.hwnd, left, top, w_px, h_px, st.bus.clone(), missing))
            });

        if let Some((hwnd, left, top, w_px, h_px, bus, missing)) = show_info {
            unsafe {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, left, top, w_px, h_px, SWP_SHOWWINDOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
            if !missing.is_empty() {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
        }
    }

    pub fn sync_state(&self, state: &ShellState) {
        let repaint: Option<(HWND, EventBus, Vec<String>)> = LAUNCHER_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            let prev_dark = st.tokens.is_dark;
            let prev_backdrop = st.backdrop;
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            st.all_apps = state.indexed_apps.clone();
            st.hidden_keys = collect_hidden_keys(state);
            st.folders = state.config.launcher.folders.clone();
            st.pinned_keys = collect_pinned_keys(state);
            if let Some(open_name) = st.open_folder.as_ref() {
                if !st
                    .folders
                    .iter()
                    .any(|f| f.name.eq_ignore_ascii_case(open_name) && !f.apps.is_empty())
                {
                    st.open_folder = None;
                }
            }
            if prev_dark != st.tokens.is_dark || prev_backdrop != st.backdrop {
                let eff_backdrop = match st.backdrop {
                    BackdropMode::Mica => BackdropMode::Acrylic,
                    other => other,
                };
                apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);
            }
            if !st.visible {
                return None;
            }
            rebuild_filter(st);
            sync_visible_page_icons_from_cache(st, state);
            let missing = collect_missing_icon_paths(st);
            Some((st.hwnd, st.bus.clone(), missing))
        });

        if let Some((hwnd, bus, missing)) = repaint {
            if !missing.is_empty() {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn reset_gpu_target(&self) {
        LAUNCHER_STATE.with(|cell| {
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
        let hide_hwnd: Option<HWND> = LAUNCHER_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            st.open_folder = None;
            st.drag_src_app = None;
            st.drag_active = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for LauncherSurface {
    fn drop(&mut self) {
        LAUNCHER_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn collect_pinned_keys(state: &ShellState) -> HashSet<String> {
    let mut keys = HashSet::new();
    for p in &state.config.dock.pinned_apps {
        let key = Path::new(p)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| p.to_ascii_lowercase());
        keys.insert(key);
        if let Some(shell_uri) = crate::platform::win_events::resolve_windows_apps_to_shell_uri(p) {
            let uri_key = Path::new(&shell_uri)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|| shell_uri.to_ascii_lowercase());
            keys.insert(uri_key);
        }
    }
    keys
}

fn collect_hidden_keys(state: &ShellState) -> HashSet<String> {
    state
        .config
        .launcher
        .hidden_apps
        .iter()
        .map(|k| k.to_ascii_lowercase())
        .collect()
}

fn rebuild_filter(st: &mut LauncherState) {
    st.grid_entries.clear();

    let key_to_idx: HashMap<&str, usize> = st
        .all_apps
        .iter()
        .enumerate()
        .filter(|(_, a)| !st.hidden_keys.contains(&a.app_key))
        .map(|(i, a)| (a.app_key.as_str(), i))
        .collect();

    if !st.query.trim().is_empty() {
        let indices = filter_app_indices(&st.all_apps, &st.query);
        for idx in indices {
            if let Some(app) = st.all_apps.get(idx) {
                if !st.hidden_keys.contains(&app.app_key) {
                    st.grid_entries.push(GridEntry::App(idx));
                }
            }
        }
    } else if st.active_category == LauncherCategory::All {
        let mut grouped_keys: HashSet<String> = HashSet::new();
        for folder in &st.folders {
            let mut app_indices = Vec::new();
            for key in &folder.apps {
                let k_low = key.to_ascii_lowercase();
                if let Some(&idx) = key_to_idx.get(k_low.as_str()) {
                    if grouped_keys.insert(k_low) {
                        app_indices.push(idx);
                    }
                }
            }
            if !app_indices.is_empty() {
                st.grid_entries.push(GridEntry::Folder {
                    name: folder.name.clone(),
                    app_indices,
                });
            }
        }
        for (idx, app) in st.all_apps.iter().enumerate() {
            if st.hidden_keys.contains(&app.app_key)
                || app.category == AppCategory::System
                || grouped_keys.contains(&app.app_key)
            {
                continue;
            }
            st.grid_entries.push(GridEntry::App(idx));
        }
    } else {
        let target_cat = match st.active_category {
            LauncherCategory::Apps => AppCategory::Apps,
            LauncherCategory::Dev => AppCategory::Dev,
            LauncherCategory::Games => AppCategory::Games,
            LauncherCategory::Media => AppCategory::Media,
            LauncherCategory::System => AppCategory::System,
            LauncherCategory::All => AppCategory::Apps,
        };
        for (idx, app) in st.all_apps.iter().enumerate() {
            if st.hidden_keys.contains(&app.app_key) {
                continue;
            }
            if app.category == target_cat {
                st.grid_entries.push(GridEntry::App(idx));
            }
        }
    }

    let pages = total_pages(st.grid_entries.len());
    if st.page >= pages {
        st.page = pages.saturating_sub(1);
    }
    let count_on_page = page_slice_len(st.grid_entries.len(), st.page);
    if count_on_page == 0 {
        st.selected_in_page = 0;
    } else if st.selected_in_page >= count_on_page {
        st.selected_in_page = count_on_page - 1;
    }
}

fn filter_app_indices(apps: &[IndexedApp], query: &str) -> Vec<usize> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return (0..apps.len()).collect();
    }
    let q_lower = trimmed.to_ascii_lowercase();
    let mut scored: Vec<(i32, usize)> = apps
        .iter()
        .enumerate()
        .filter_map(|(idx, app)| {
            let s = fuzzy_score(&q_lower, &app.name_lower)?;
            Some((s, idx))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| apps[a.1].name_lower.cmp(&apps[b.1].name_lower))
    });
    scored.into_iter().map(|(_, idx)| idx).collect()
}

fn total_pages(item_count: usize) -> usize {
    if item_count == 0 {
        1
    } else {
        item_count.div_ceil(PAGE_SIZE)
    }
}

fn page_slice_len(item_count: usize, page: usize) -> usize {
    let start = page.saturating_mul(PAGE_SIZE);
    if start >= item_count {
        0
    } else {
        (item_count - start).min(PAGE_SIZE)
    }
}

fn sync_visible_page_icons_from_cache(st: &mut LauncherState, state: &ShellState) {
    let bucket = dpi_to_bucket(st.dpi.max(96));
    let primary_bucket = dpi_to_bucket(
        state
            .monitors
            .iter()
            .find(|m| m.is_primary)
            .map(|m| m.dpi)
            .unwrap_or(96),
    );
    let start = st.page * PAGE_SIZE;
    let end = (start + PAGE_SIZE * 2).min(st.grid_entries.len());
    let mut app_indices = Vec::new();
    for entry in &st.grid_entries[start..end] {
        match entry {
            GridEntry::App(idx) => app_indices.push(*idx),
            GridEntry::Folder { app_indices: f_idxs, .. } => {
                app_indices.extend(f_idxs.iter().copied());
            }
        }
    }
    for idx in app_indices {
        if let Some(app) = st.all_apps.get(idx) {
            if !st.icons_bgra.contains_key(&app.app_key) {
                if let Some(icon) = state
                    .icons
                    .get(&app.app_key, bucket)
                    .or_else(|| state.icons.get(&app.app_key, primary_bucket))
                {
                    st.icons_bgra.insert(app.app_key.clone(), icon.clone());
                }
            }
        }
    }
}

fn collect_missing_icon_paths(st: &LauncherState) -> Vec<String> {
    let start = st.page * PAGE_SIZE;
    let end = (start + PAGE_SIZE * 2).min(st.grid_entries.len());
    let mut missing = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut app_indices = Vec::new();
    for entry in &st.grid_entries[start..end] {
        match entry {
            GridEntry::App(idx) => app_indices.push(*idx),
            GridEntry::Folder { app_indices: f_idxs, .. } => {
                app_indices.extend(f_idxs.iter().copied());
            }
        }
    }
    for idx in app_indices {
        if let Some(app) = st.all_apps.get(idx) {
            if !st.icons_bgra.contains_key(&app.app_key) && seen_keys.insert(app.app_key.clone()) {
                missing.push(app.path.clone());
            }
        }
    }
    missing
}

fn compute_and_resize_launcher_target(st: &mut LauncherState) -> Option<(i32, i32, i32, i32)> {
    let mon = st.monitor.as_ref()?;
    let (left, top, w_px, h_px, w_dip, h_dip) = if st.style == LauncherStyle::Fullscreen {
        let w_px = mon.bounds.width().max(1);
        let h_px = mon.bounds.height().max(1);
        let w_dip = (w_px as f32) * 96.0 / (mon.dpi.max(96) as f32);
        let h_dip = (h_px as f32) * 96.0 / (mon.dpi.max(96) as f32);
        (mon.bounds.left, mon.bounds.top, w_px, h_px, w_dip, h_dip)
    } else {
        let max_w_dip = ((mon.work_area.width() as f32) * 96.0 / (mon.dpi.max(96) as f32) - 40.0)
            .max(480.0);
        let max_h_dip = ((mon.work_area.height() as f32) * 96.0 / (mon.dpi.max(96) as f32) - 40.0)
            .max(380.0);
        let w_dip = (LAUNCHER_W_DIP as f32).min(max_w_dip);
        let h_dip = (LAUNCHER_H_DIP as f32).min(max_h_dip);
        let w_px = dip_to_px(w_dip.round() as i32, mon.dpi).max(1);
        let h_px = dip_to_px(h_dip.round() as i32, mon.dpi).max(1);
        let left = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
        let top = mon.work_area.top + (mon.work_area.height() - h_px) / 2;
        (left, top, w_px, h_px, w_dip, h_dip)
    };

    let size_changed =
        st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
    st.dpi = mon.dpi;
    st.width_px = w_px as u32;
    st.height_px = h_px as u32;
    st.width_dip = w_dip;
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

    Some((left, top, w_px, h_px))
}

fn tile_rect_dip(width_dip: f32, height_dip: f32, slot: usize) -> (f32, f32, f32, f32) {
    let col = slot % GRID_COLS;
    let row = slot / GRID_COLS;
    let grid_w = (width_dip - GRID_PAD_X_DIP * 2.0).clamp(100.0, 960.0);
    let grid_h =
        (height_dip - GRID_TOP_DIP - FOOTER_H_DIP - GRID_PAD_Y_DIP * 2.0).clamp(100.0, 560.0);
    let origin_x = (width_dip - grid_w) * 0.5;
    let origin_y = GRID_TOP_DIP
        + ((height_dip - GRID_TOP_DIP - FOOTER_H_DIP - grid_h) * 0.5).max(GRID_PAD_Y_DIP);
    let cell_w = grid_w / (GRID_COLS as f32);
    let cell_h = grid_h / (GRID_ROWS as f32);
    let left = origin_x + (col as f32) * cell_w + 6.0;
    let top = origin_y + (row as f32) * cell_h + 6.0;
    let right = left + cell_w - 12.0;
    let bottom = top + cell_h - 12.0;
    (left, top, right, bottom)
}

fn hit_test_tile(st: &LauncherState, x_dip: f32, y_dip: f32) -> Option<usize> {
    let count = page_slice_len(st.grid_entries.len(), st.page);
    for slot in 0..count {
        let (l, t, r, b) = tile_rect_dip(st.width_dip, st.height_dip, slot);
        if x_dip >= l && x_dip <= r && y_dip >= t && y_dip <= b {
            return Some(slot);
        }
    }
    None
}

fn point_in_rect(x: f32, y: f32, r: (f32, f32, f32, f32)) -> bool {
    x >= r.0 && x <= r.2 && y >= r.1 && y <= r.3
}

fn activate_selected_entry(hwnd: HWND) {
    enum Act {
        None,
        Launch(String),
        OpenedFolder,
    }
    let act = LAUNCHER_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return Act::None;
        };
        let global_idx = st.page * PAGE_SIZE + st.selected_in_page;
        match st.grid_entries.get(global_idx).cloned() {
            Some(GridEntry::App(app_idx)) => {
                if let Some(app) = st.all_apps.get(app_idx) {
                    Act::Launch(app.path.clone())
                } else {
                    Act::None
                }
            }
            Some(GridEntry::Folder { name, .. }) => {
                st.open_folder = Some(name);
                st.hovered_folder_app = None;
                Act::OpenedFolder
            }
            None => Act::None,
        }
    });

    match act {
        Act::Launch(path) => {
            LauncherSurface::hide();
            launch_path(&path);
        }
        Act::OpenedFolder => unsafe {
            let _ = InvalidateRect(hwnd, None, false);
        },
        Act::None => {}
    }
}

fn change_page(st: &mut LauncherState, delta: isize) -> bool {
    let pages = total_pages(st.grid_entries.len());
    let new_page = if delta < 0 {
        st.page.saturating_sub(delta.unsigned_abs())
    } else {
        (st.page + delta as usize).min(pages.saturating_sub(1))
    };
    if new_page != st.page {
        st.page = new_page;
        let count = page_slice_len(st.grid_entries.len(), st.page);
        if st.selected_in_page >= count {
            st.selected_in_page = count.saturating_sub(1);
        }
        st.hovered_in_page = None;
        true
    } else {
        false
    }
}

unsafe extern "system" fn launcher_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE && !DockContextMenu::is_visible() {
                LauncherSurface::hide();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                let handled = LAUNCHER_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if st.open_folder.is_some() {
                        st.open_folder = None;
                        st.hovered_folder_app = None;
                        true
                    } else if !st.query.is_empty() {
                        st.query.clear();
                        st.page = 0;
                        st.selected_in_page = 0;
                        rebuild_filter(st);
                        true
                    } else {
                        false
                    }
                });
                if handled {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                } else {
                    LauncherSurface::hide();
                }
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                activate_selected_entry(hwnd);
                return LRESULT(0);
            }

            let req_icons: Option<(EventBus, Vec<String>)> = LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let total = st.grid_entries.len();
                if total == 0 {
                    return None;
                }
                let mut changed = false;
                let mut page_changed = false;
                let count = page_slice_len(total, st.page);

                if vk == VK_RIGHT.0 {
                    if st.selected_in_page + 1 < count {
                        st.selected_in_page += 1;
                        changed = true;
                    } else if change_page(st, 1) {
                        st.selected_in_page = 0;
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_LEFT.0 {
                    if st.selected_in_page > 0 {
                        st.selected_in_page -= 1;
                        changed = true;
                    } else if change_page(st, -1) {
                        st.selected_in_page =
                            page_slice_len(total, st.page).saturating_sub(1);
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_DOWN.0 {
                    if st.selected_in_page + GRID_COLS < count {
                        st.selected_in_page += GRID_COLS;
                        changed = true;
                    } else if change_page(st, 1) {
                        let next_count = page_slice_len(total, st.page);
                        st.selected_in_page = (st.selected_in_page % GRID_COLS)
                            .min(next_count.saturating_sub(1));
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_UP.0 {
                    if st.selected_in_page >= GRID_COLS {
                        st.selected_in_page -= GRID_COLS;
                        changed = true;
                    } else if change_page(st, -1) {
                        let prev_count = page_slice_len(total, st.page);
                        let target_col = st.selected_in_page % GRID_COLS;
                        let last_row_start = ((prev_count.saturating_sub(1)) / GRID_COLS) * GRID_COLS;
                        st.selected_in_page = (last_row_start + target_col)
                            .min(prev_count.saturating_sub(1));
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_NEXT.0 {
                    if change_page(st, 1) {
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_DELETE.0 {
                    if !st.query.is_empty() {
                        st.query.clear();
                        st.page = 0;
                        st.selected_in_page = 0;
                        st.hovered_in_page = None;
                        rebuild_filter(st);
                        changed = true;
                        page_changed = true;
                    }
                } else if vk == VK_PRIOR.0 {
                    if change_page(st, -1) {
                        changed = true;
                        page_changed = true;
                    }
                }

                if changed {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
                if page_changed {
                    let missing = collect_missing_icon_paths(st);
                    if !missing.is_empty() {
                        return Some((st.bus.clone(), missing));
                    }
                }
                None
            });

            if let Some((bus, missing)) = req_icons {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
            LRESULT(0)
        }
        WM_CHAR => {
            let ch_u32 = wparam.0 as u32;
            let ctrl_down = unsafe { (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };

            let req_icons: Option<(EventBus, Vec<String>)> = LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;

                let changed = if ch_u32 == 0x7F || (ch_u32 == 0x08 && ctrl_down) {
                    // Ctrl+Backspace (sends 0x7F DEL on Win32): delete previous word cleanly
                    if st.query.is_empty() {
                        false
                    } else {
                        let trimmed = st.query.trim_end();
                        let cut = trimmed.rfind(' ').map(|i| i + 1).unwrap_or(0);
                        st.query.truncate(cut);
                        true
                    }
                } else if ch_u32 == 0x08 {
                    st.query.pop().is_some()
                } else if ctrl_down || ch_u32 < 0x20 || ch_u32 == 0x7F {
                    false
                } else if let Some(c) = char::from_u32(ch_u32) {
                    if !c.is_control() && st.query.len() < 64 {
                        st.query.push(c);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };

                if !changed {
                    return None;
                }
                st.page = 0;
                st.selected_in_page = 0;
                st.hovered_in_page = None;
                rebuild_filter(st);
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                let missing = collect_missing_icon_paths(st);
                if !missing.is_empty() {
                    Some((st.bus.clone(), missing))
                } else {
                    None
                }
            });

            if let Some((bus, missing)) = req_icons {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as i16) as i32;
            let step = if delta > 0 { -1 } else { 1 };
            let req_icons: Option<(EventBus, Vec<String>)> = LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                if change_page(st, step) {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    let missing = collect_missing_icon_paths(st);
                    if !missing.is_empty() {
                        return Some((st.bus.clone(), missing));
                    }
                }
                None
            });
            if let Some((bus, missing)) = req_icons {
                bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let need_track = LAUNCHER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let need_track = !st.tracking_mouse;
                    st.tracking_mouse = true;
                    let scale = 96.0 / (st.dpi.max(96) as f32);
                    let x_dip = x_px * scale;
                    let y_dip = y_px * scale;
                    let mut dirty = false;

                    if st.open_folder.is_some() {
                        let fh = st
                            .folder_tile_rects
                            .iter()
                            .find(|(r, _)| point_in_rect(x_dip, y_dip, *r))
                            .map(|(_, idx)| *idx);
                        if fh != st.hovered_folder_app {
                            st.hovered_folder_app = fh;
                            dirty = true;
                        }
                    } else {
                        if let Some((_, sx, sy)) = st.drag_src_app {
                            let dx = x_dip - sx;
                            let dy = y_dip - sy;
                            if !st.drag_active && (dx * dx + dy * dy) > 100.0 {
                                st.drag_active = true;
                                dirty = true;
                            }
                            if st.drag_active {
                                st.drag_cursor_dip = (x_dip, y_dip);
                                dirty = true;
                            }
                        }

                        let cat_hit = st
                            .cat_btn_rects
                            .iter()
                            .find(|(r, _)| point_in_rect(x_dip, y_dip, *r))
                            .map(|(_, c)| *c);
                        if cat_hit != st.hovered_cat {
                            st.hovered_cat = cat_hit;
                            dirty = true;
                        }

                        let hit = hit_test_tile(st, x_dip, y_dip);
                        if hit != st.hovered_in_page {
                            st.hovered_in_page = hit;
                            if let Some(slot) = hit {
                                st.selected_in_page = slot;
                            }
                            dirty = true;
                        }
                    }

                    if dirty {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    need_track
                } else {
                    false
                }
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
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let repaint = LAUNCHER_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    let a = st.hovered_in_page.take().is_some();
                    let b = st.hovered_cat.take().is_some();
                    let c = st.hovered_folder_app.take().is_some();
                    a || b || c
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

            enum DownOutcome {
                None,
                LaunchPath(String),
                PageChanged(EventBus, Vec<String>),
            }

            let outcome = LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return DownOutcome::None;
                };
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x_dip = x_px * scale;
                let y_dip = y_px * scale;

                if st.open_folder.is_some() {
                    if let Some(&(_, app_idx)) = st
                        .folder_tile_rects
                        .iter()
                        .find(|(r, _)| point_in_rect(x_dip, y_dip, *r))
                    {
                        if let Some(app) = st.all_apps.get(app_idx) {
                            return DownOutcome::LaunchPath(app.path.clone());
                        }
                    }
                    if !point_in_rect(x_dip, y_dip, st.folder_panel_rect) {
                        st.open_folder = None;
                        st.hovered_folder_app = None;
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                    return DownOutcome::None;
                }

                if let Some(&(_, cat)) = st
                    .cat_btn_rects
                    .iter()
                    .find(|(r, _)| point_in_rect(x_dip, y_dip, *r))
                {
                    if st.active_category != cat || !st.query.is_empty() {
                        st.active_category = cat;
                        st.query.clear();
                        st.page = 0;
                        st.selected_in_page = 0;
                        st.hovered_in_page = None;
                        rebuild_filter(st);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return DownOutcome::PageChanged(
                            st.bus.clone(),
                            collect_missing_icon_paths(st),
                        );
                    }
                    return DownOutcome::None;
                }

                if point_in_rect(x_dip, y_dip, st.prev_btn_rect) {
                    if change_page(st, -1) {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return DownOutcome::PageChanged(
                            st.bus.clone(),
                            collect_missing_icon_paths(st),
                        );
                    }
                    return DownOutcome::None;
                }
                if point_in_rect(x_dip, y_dip, st.next_btn_rect) {
                    if change_page(st, 1) {
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                        return DownOutcome::PageChanged(
                            st.bus.clone(),
                            collect_missing_icon_paths(st),
                        );
                    }
                    return DownOutcome::None;
                }

                if let Some(slot) = hit_test_tile(st, x_dip, y_dip) {
                    st.selected_in_page = slot;
                    let global_idx = st.page * PAGE_SIZE + slot;
                    if let Some(GridEntry::App(app_idx)) = st.grid_entries.get(global_idx) {
                        st.drag_src_app = Some((*app_idx, x_dip, y_dip));
                        st.drag_active = false;
                        st.drag_cursor_dip = (x_dip, y_dip);
                    } else if let Some(GridEntry::Folder { name, .. }) =
                        st.grid_entries.get(global_idx).cloned()
                    {
                        st.open_folder = Some(name);
                        st.hovered_folder_app = None;
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
                DownOutcome::None
            });

            match outcome {
                DownOutcome::LaunchPath(path) => {
                    LauncherSurface::hide();
                    launch_path(&path);
                }
                DownOutcome::PageChanged(bus, missing) => {
                    if !missing.is_empty() {
                        bus.emit(ShellEvent::Ui(UiAction::RequestIconsForPaths(missing)));
                    }
                }
                DownOutcome::None => {}
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;

            enum UpOutcome {
                None,
                LaunchSelected,
                EmitUi(EventBus, UiAction),
            }

            let outcome = LAUNCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return UpOutcome::None;
                };
                let Some((src_app_idx, _, _)) = st.drag_src_app.take() else {
                    return UpOutcome::None;
                };
                let was_drag = st.drag_active;
                st.drag_active = false;

                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x_dip = x_px * scale;
                let y_dip = y_px * scale;

                if was_drag {
                    unsafe {
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                    if let Some(target_slot) = hit_test_tile(st, x_dip, y_dip) {
                        let global_idx = st.page * PAGE_SIZE + target_slot;
                        let src_key = match st.all_apps.get(src_app_idx) {
                            Some(a) => a.app_key.clone(),
                            None => return UpOutcome::None,
                        };
                        match st.grid_entries.get(global_idx).cloned() {
                            Some(GridEntry::App(dst_idx)) if dst_idx != src_app_idx => {
                                if let Some(dst_app) = st.all_apps.get(dst_idx) {
                                    let folder_name =
                                        format!("Folder {}", st.folders.len() + 1);
                                    return UpOutcome::EmitUi(
                                        st.bus.clone(),
                                        UiAction::LauncherCreateFolder {
                                            name: folder_name,
                                            app_keys: vec![dst_app.app_key.clone(), src_key],
                                        },
                                    );
                                }
                            }
                            Some(GridEntry::Folder { name, .. }) => {
                                return UpOutcome::EmitUi(
                                    st.bus.clone(),
                                    UiAction::LauncherAddToFolder {
                                        folder_name: name,
                                        app_key: src_key,
                                    },
                                );
                            }
                            _ => {}
                        }
                    }
                    return UpOutcome::None;
                }

                if hit_test_tile(st, x_dip, y_dip).is_some() {
                    return UpOutcome::LaunchSelected;
                }
                UpOutcome::None
            });

            match outcome {
                UpOutcome::LaunchSelected => activate_selected_entry(hwnd),
                UpOutcome::EmitUi(bus, act) => bus.emit(ShellEvent::Ui(act)),
                UpOutcome::None => {}
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;

            enum RightMenu {
                App {
                    mon: MonitorInfo,
                    sx: i32,
                    sy: i32,
                    name: String,
                    key: String,
                    path: String,
                    is_pinned: bool,
                    folders: Vec<String>,
                    in_folder: Option<String>,
                    tokens: FluentTokens,
                    backdrop: BackdropMode,
                },
                Folder {
                    mon: MonitorInfo,
                    sx: i32,
                    sy: i32,
                    name: String,
                    tokens: FluentTokens,
                    backdrop: BackdropMode,
                },
            }

            let menu_req: Option<RightMenu> = LAUNCHER_STATE.with(|cell| {
                let borrow = cell.borrow();
                let st = borrow.as_ref()?;
                let mon = st.monitor.clone()?;
                let scale = 96.0 / (st.dpi.max(96) as f32);
                let x_dip = (x_px as f32) * scale;
                let y_dip = (y_px as f32) * scale;
                let folder_names: Vec<String> =
                    st.folders.iter().map(|f| f.name.clone()).collect();

                if let Some(open_name) = st.open_folder.clone() {
                    let &(_, app_idx) = st
                        .folder_tile_rects
                        .iter()
                        .find(|(r, _)| point_in_rect(x_dip, y_dip, *r))?;
                    let app = st.all_apps.get(app_idx)?;
                    return Some(RightMenu::App {
                        mon,
                        sx: st.left_px + x_px,
                        sy: st.top_px + y_px,
                        name: app.name.clone(),
                        key: app.app_key.clone(),
                        path: app.path.clone(),
                        is_pinned: st.pinned_keys.contains(&app.app_key),
                        folders: folder_names,
                        in_folder: Some(open_name),
                        tokens: st.tokens,
                        backdrop: st.backdrop,
                    });
                }

                let slot = hit_test_tile(st, x_dip, y_dip)?;
                let global_idx = st.page * PAGE_SIZE + slot;
                match st.grid_entries.get(global_idx)? {
                    GridEntry::App(app_idx) => {
                        let app = st.all_apps.get(*app_idx)?;
                        Some(RightMenu::App {
                            mon,
                            sx: st.left_px + x_px,
                            sy: st.top_px + y_px,
                            name: app.name.clone(),
                            key: app.app_key.clone(),
                            path: app.path.clone(),
                            is_pinned: st.pinned_keys.contains(&app.app_key),
                            folders: folder_names,
                            in_folder: None,
                            tokens: st.tokens,
                            backdrop: st.backdrop,
                        })
                    }
                    GridEntry::Folder { name, .. } => Some(RightMenu::Folder {
                        mon,
                        sx: st.left_px + x_px,
                        sy: st.top_px + y_px,
                        name: name.clone(),
                        tokens: st.tokens,
                        backdrop: st.backdrop,
                    }),
                }
            });

            if let Some(req) = menu_req {
                match req {
                    RightMenu::App {
                        mon,
                        sx,
                        sy,
                        name,
                        key,
                        path,
                        is_pinned,
                        folders,
                        in_folder,
                        tokens,
                        backdrop,
                    } => {
                        DockContextMenu::show_launcher_app(
                            sx,
                            sy,
                            &mon,
                            &name,
                            &key,
                            &path,
                            is_pinned,
                            &folders,
                            in_folder.as_deref(),
                            tokens,
                            backdrop,
                        );
                    }
                    RightMenu::Folder {
                        mon,
                        sx,
                        sy,
                        name,
                        tokens,
                        backdrop,
                    } => {
                        DockContextMenu::show_launcher_folder(
                            sx, sy, &mon, &name, tokens, backdrop,
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_launcher(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_launcher(hwnd: HWND) {
    LAUNCHER_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };

        if st.target.is_none() {
            st.bitmaps.clear();
            st.target = st
                .d2d
                .create_hwnd_target(hwnd, st.width_px, st.height_px, st.dpi)
                .ok();
        }
        let Some(rt) = st.target.clone() else {
            return;
        };

        let w = st.width_dip;
        let h = st.height_dip;
        let tokens = st.tokens;
        let pages = total_pages(st.grid_entries.len());

        // Compute footer button hit rects
        let btn_w = 72.0;
        let btn_h = 26.0;
        let footer_top = h - FOOTER_H_DIP;
        let btn_y = footer_top + (FOOTER_H_DIP - btn_h) / 2.0;
        st.prev_btn_rect = (GRID_PAD_X_DIP, btn_y, GRID_PAD_X_DIP + btn_w, btn_y + btn_h);
        st.next_btn_rect = (
            w - GRID_PAD_X_DIP - btn_w,
            btn_y,
            w - GRID_PAD_X_DIP,
            btn_y + btn_h,
        );

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(st.backdrop),
            )));
            if st.style == LauncherStyle::Floating {
                paint_glass_frame(&rt, w, h, 14.0, tokens);
                paint_ambient_glow(&rt, w, h, w * 0.5, 40.0, tokens.accent, 0.18, tokens.is_dark);
            }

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
                .CreateSolidColorBrush(&to_d2d_color(tokens.card_bg), None)
                .ok();

            // Centered Launchpad glass pill search bar
            let pill_w = 430.0_f32.min(w - 60.0);
            let pill_l = (w - pill_w) * 0.5;
            let pill_r = pill_l + pill_w;
            let pill_t = 13.0;
            let pill_b = HEADER_H_DIP - 11.0;
            let pill_rect = D2D_RECT_F {
                left: pill_l,
                top: pill_t,
                right: pill_r,
                bottom: pill_b,
            };
            paint_elevated_card(
                &rt,
                pill_rect,
                16.0,
                tokens.card_bg_elevated,
                if st.query.is_empty() {
                    tokens.card_border
                } else {
                    tokens.accent.with_alpha(0.65)
                },
                tokens,
            );
            let search_icon_b = if st.query.is_empty() {
                text_secondary.as_ref()
            } else {
                accent_brush.as_ref()
            };
            if let Some(sb) = search_icon_b {
                draw_search_icon(&rt, sb, pill_l + 20.0, (pill_t + pill_b) * 0.5, 13.5);
            }

            let (query_text, query_brush) = if st.query.is_empty() {
                ("Search applications…".to_string(), text_secondary.as_ref())
            } else {
                (st.query.clone(), text_primary.as_ref())
            };
            if let Some(qb) = query_brush {
                let q_u16: Vec<u16> = query_text.encode_utf16().collect();
                let rect = D2D_RECT_F {
                    left: pill_l + 38.0,
                    top: pill_t,
                    right: pill_r - 16.0,
                    bottom: pill_b,
                };
                rt.DrawText(
                    &q_u16,
                    &st.input_fmt,
                    &rect,
                    qb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let _ = border_brush.as_ref();

            if let Some(sb) = text_secondary.as_ref() {
                let meta = format!("{} items", st.grid_entries.len());
                let meta_u16: Vec<u16> = meta.encode_utf16().collect();
                let rect = D2D_RECT_F {
                    left: w - 130.0,
                    top: 0.0,
                    right: w - 24.0,
                    bottom: HEADER_H_DIP,
                };
                rt.DrawText(
                    &meta_u16,
                    &st.meta_fmt,
                    &rect,
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Centered Category Filter Pill Bar (All | Apps | Dev | Games | Media | System)
            st.cat_btn_rects.clear();
            let cat_pill_w = 72.0;
            let cat_pill_h = 24.0;
            let cat_gap = 6.0;
            let cat_total_w = (LauncherCategory::ALL.len() as f32) * cat_pill_w
                + ((LauncherCategory::ALL.len() - 1) as f32) * cat_gap;
            let cat_start_x = (w - cat_total_w) * 0.5;
            let cat_y = HEADER_H_DIP + (CAT_BAR_H_DIP - cat_pill_h) * 0.5;
            let accent_fg_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent_fg), None)
                .ok();
            for (ci, &cat) in LauncherCategory::ALL.iter().enumerate() {
                let cx = cat_start_x + (ci as f32) * (cat_pill_w + cat_gap);
                let cr = (cx, cat_y, cx + cat_pill_w, cat_y + cat_pill_h);
                st.cat_btn_rects.push((cr, cat));
                let is_active = st.query.is_empty() && st.active_category == cat;
                let is_hov = st.hovered_cat == Some(cat);
                let crect = D2D_RECT_F {
                    left: cr.0,
                    top: cr.1,
                    right: cr.2,
                    bottom: cr.3,
                };
                if is_active {
                    paint_badge_pill(&rt, crect, 12.0, tokens.accent, Some(tokens.accent));
                } else if is_hov {
                    paint_badge_pill(
                        &rt,
                        crect,
                        12.0,
                        tokens.hover_fill,
                        Some(tokens.card_border),
                    );
                } else {
                    paint_badge_pill(
                        &rt,
                        crect,
                        12.0,
                        tokens.card_bg,
                        Some(tokens.card_border),
                    );
                }
                let fg = if is_active {
                    accent_fg_b.as_ref().or(text_primary.as_ref())
                } else if is_hov {
                    text_primary.as_ref()
                } else {
                    text_secondary.as_ref()
                };
                if let Some(fb) = fg {
                    let lbl: Vec<u16> = cat.label().encode_utf16().collect();
                    rt.DrawText(
                        &lbl,
                        &st.label_fmt,
                        &D2D_RECT_F {
                            left: crect.left,
                            top: crect.top + 3.5,
                            right: crect.right,
                            bottom: crect.bottom,
                        },
                        fb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Grid tiles
            let start = st.page * PAGE_SIZE;
            let count = page_slice_len(st.grid_entries.len(), st.page);

            if count == 0 {
                if let Some(sb) = text_secondary.as_ref() {
                    let msg_u16: Vec<u16> = "No matching applications found".encode_utf16().collect();
                    let rect = D2D_RECT_F {
                        left: 40.0,
                        top: GRID_TOP_DIP + 120.0,
                        right: w - 40.0,
                        bottom: GRID_TOP_DIP + 160.0,
                    };
                    rt.DrawText(
                        &msg_u16,
                        &st.label_fmt,
                        &rect,
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else {
                let entries_slice: Vec<GridEntry> =
                    st.grid_entries[start..start + count].to_vec();
                for (slot, entry) in entries_slice.iter().enumerate() {
                    let (l, t, r, b) = tile_rect_dip(w, h, slot);
                    let is_selected = slot == st.selected_in_page && st.open_folder.is_none();
                    let is_hovered = st.hovered_in_page == Some(slot) && st.open_folder.is_none();
                    let is_drag_target = st.drag_active && is_hovered;

                    let tile_rect = D2D_RECT_F {
                        left: l,
                        top: t,
                        right: r,
                        bottom: b,
                    };
                    if is_drag_target {
                        paint_elevated_card(
                            &rt,
                            tile_rect,
                            14.0,
                            tokens.accent_soft,
                            tokens.accent,
                            tokens,
                        );
                    } else if is_selected {
                        paint_elevated_card(
                            &rt,
                            tile_rect,
                            12.0,
                            tokens.accent_soft,
                            tokens.accent.with_alpha(0.65),
                            tokens,
                        );
                    } else if is_hovered {
                        paint_elevated_card(
                            &rt,
                            tile_rect,
                            12.0,
                            tokens.hover_fill,
                            tokens.card_border,
                            tokens,
                        );
                    }

                    let icon_sz = if st.style == LauncherStyle::Floating {
                        st.icon_size_dip.clamp(38.0, 50.0)
                    } else {
                        st.icon_size_dip.clamp(44.0, 64.0)
                    };
                    let icon_left = l + ((r - l) - icon_sz) / 2.0;
                    let icon_top = t + 8.0;
                    let icon_rect = D2D_RECT_F {
                        left: icon_left,
                        top: icon_top,
                        right: icon_left + icon_sz,
                        bottom: icon_top + icon_sz,
                    };

                    match entry {
                        GridEntry::Folder { name, app_indices } => {
                            paint_elevated_card(
                                &rt,
                                icon_rect,
                                13.0,
                                tokens.card_bg_elevated,
                                tokens.card_border,
                                tokens,
                            );
                            let fpad = 6.0;
                            let fgap = 4.0;
                            let mini = ((icon_sz - fpad * 2.0 - fgap) * 0.5).max(8.0);
                            for (mi, &aidx) in app_indices.iter().take(4).enumerate() {
                                let mc = (mi % 2) as f32;
                                let mr = (mi / 2) as f32;
                                let ml = icon_left + fpad + mc * (mini + fgap);
                                let mt = icon_top + fpad + mr * (mini + fgap);
                                let mrect = D2D_RECT_F {
                                    left: ml,
                                    top: mt,
                                    right: ml + mini,
                                    bottom: mt + mini,
                                };
                                if let Some(app) = st.all_apps.get(aidx).cloned() {
                                    ensure_launcher_bitmap(&rt, st, &app.app_key);
                                    if let Some(bmp) = st.bitmaps.get(&app.app_key) {
                                        rt.DrawBitmap(
                                            bmp,
                                            Some(&mrect),
                                            1.0,
                                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                            None,
                                        );
                                    } else if let Some(tb) = track_brush.as_ref() {
                                        let bg = D2D1_ROUNDED_RECT {
                                            rect: mrect,
                                            radiusX: 4.0,
                                            radiusY: 4.0,
                                        };
                                        rt.FillRoundedRectangle(&bg, tb);
                                    }
                                }
                            }
                            if let Some(pb) = text_primary.as_ref() {
                                let lbl_u16: Vec<u16> = name.encode_utf16().collect();
                                let lbl_rect = D2D_RECT_F {
                                    left: l + 2.0,
                                    top: icon_top + icon_sz + 5.0,
                                    right: r - 2.0,
                                    bottom: b - 2.0,
                                };
                                rt.DrawText(
                                    &lbl_u16,
                                    &st.label_fmt,
                                    &lbl_rect,
                                    pb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                        }
                        GridEntry::App(app_idx) => {
                            let Some(app) = st.all_apps.get(*app_idx).cloned() else {
                                continue;
                            };
                            let is_pinned = st.pinned_keys.contains(&app.app_key);
                            ensure_launcher_bitmap(&rt, st, &app.app_key);
                            if let Some(bmp) = st.bitmaps.get(&app.app_key) {
                                rt.DrawBitmap(
                                    bmp,
                                    Some(&icon_rect),
                                    1.0,
                                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                                    None,
                                );
                            } else {
                                if let Some(tb) = track_brush.as_ref() {
                                    let bg = D2D1_ROUNDED_RECT {
                                        rect: icon_rect,
                                        radiusX: 10.0,
                                        radiusY: 10.0,
                                    };
                                    rt.FillRoundedRectangle(&bg, tb);
                                }
                                if let Some(pb) = text_primary.as_ref() {
                                    let initial: String = app
                                        .name
                                        .chars()
                                        .next()
                                        .map(|c| c.to_uppercase().collect())
                                        .unwrap_or_else(|| "A".to_string());
                                    let init_u16: Vec<u16> = initial.encode_utf16().collect();
                                    rt.DrawText(
                                        &init_u16,
                                        &st.monogram_fmt,
                                        &icon_rect,
                                        pb,
                                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                        DWRITE_MEASURING_MODE_NATURAL,
                                    );
                                }
                            }

                            if is_pinned {
                                if let Some(ab) = accent_brush.as_ref() {
                                    let pin_dot = D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: r - 12.0,
                                            top: t + 6.0,
                                            right: r - 6.0,
                                            bottom: t + 12.0,
                                        },
                                        radiusX: 3.0,
                                        radiusY: 3.0,
                                    };
                                    rt.FillRoundedRectangle(&pin_dot, ab);
                                }
                            }

                            if let Some(pb) = text_primary.as_ref() {
                                let lbl_u16: Vec<u16> = app.name.encode_utf16().collect();
                                let lbl_rect = D2D_RECT_F {
                                    left: l + 2.0,
                                    top: icon_top + icon_sz + 5.0,
                                    right: r - 2.0,
                                    bottom: b - 2.0,
                                };
                                rt.DrawText(
                                    &lbl_u16,
                                    &st.label_fmt,
                                    &lbl_rect,
                                    pb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                        }
                    }
                }
            }

            // Footer: Elevated Prev/Next pills + macOS Launchpad-style Page Indicator Dots
            if st.page > 0 {
                paint_elevated_card(
                    &rt,
                    D2D_RECT_F {
                        left: st.prev_btn_rect.0,
                        top: st.prev_btn_rect.1,
                        right: st.prev_btn_rect.2,
                        bottom: st.prev_btn_rect.3,
                    },
                    13.0,
                    tokens.card_bg_elevated,
                    tokens.card_border,
                    tokens,
                );
            }
            if st.page + 1 < pages {
                paint_elevated_card(
                    &rt,
                    D2D_RECT_F {
                        left: st.next_btn_rect.0,
                        top: st.next_btn_rect.1,
                        right: st.next_btn_rect.2,
                        bottom: st.next_btn_rect.3,
                    },
                    13.0,
                    tokens.card_bg_elevated,
                    tokens.card_border,
                    tokens,
                );
            }

            if let (Some(pb), Some(sb)) = (text_primary.as_ref(), text_secondary.as_ref()) {
                let prev_u16: Vec<u16> = "‹ Prev".encode_utf16().collect();
                let prev_r = D2D_RECT_F {
                    left: st.prev_btn_rect.0,
                    top: st.prev_btn_rect.1 + 4.0,
                    right: st.prev_btn_rect.2,
                    bottom: st.prev_btn_rect.3,
                };
                rt.DrawText(
                    &prev_u16,
                    &st.label_fmt,
                    &prev_r,
                    if st.page > 0 { pb } else { sb },
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );

                let next_u16: Vec<u16> = "Next ›".encode_utf16().collect();
                let next_r = D2D_RECT_F {
                    left: st.next_btn_rect.0,
                    top: st.next_btn_rect.1 + 4.0,
                    right: st.next_btn_rect.2,
                    bottom: st.next_btn_rect.3,
                };
                rt.DrawText(
                    &next_u16,
                    &st.label_fmt,
                    &next_r,
                    if st.page + 1 < pages { pb } else { sb },
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );

                // macOS Launchpad-style page indicator dots (active page expands to a sleek pill)
                if pages <= 12 {
                    let dot_h = 6.0;
                    let active_w = 18.0;
                    let dot_w = 6.0;
                    let gap = 7.0;
                    let total_dots_w = active_w
                        + (pages.saturating_sub(1) as f32) * (dot_w + gap);
                    let mut x = (w - total_dots_w) * 0.5;
                    let cy = footer_top + FOOTER_H_DIP * 0.5;
                    for p in 0..pages {
                        let is_cur = p == st.page;
                        let dw = if is_cur { active_w } else { dot_w };
                        let rr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: x,
                                top: cy - dot_h * 0.5,
                                right: x + dw,
                                bottom: cy + dot_h * 0.5,
                            },
                            radiusX: dot_h * 0.5,
                            radiusY: dot_h * 0.5,
                        };
                        if is_cur {
                            if let Some(ab) = accent_brush.as_ref() {
                                rt.FillRoundedRectangle(&rr, ab);
                            }
                        } else {
                            rt.FillRoundedRectangle(&rr, sb);
                        }
                        x += dw + gap;
                    }
                } else {
                    let page_str = format!("Page {} of {}", st.page + 1, pages);
                    let page_u16: Vec<u16> = page_str.encode_utf16().collect();
                    let page_r = D2D_RECT_F {
                        left: w * 0.3,
                        top: footer_top + 12.0,
                        right: w * 0.7,
                        bottom: h - 4.0,
                    };
                    rt.DrawText(
                        &page_u16,
                        &st.label_fmt,
                        &page_r,
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Expanded macOS-style Folder Glass Popover (drawn over dimmed grid)
            st.folder_tile_rects.clear();
            if let Some(folder_name) = st.open_folder.clone() {
                if let Ok(scrim) = rt.CreateSolidColorBrush(
                    &to_d2d_color(ColorRgba::from_rgba_u8(0, 0, 0, 118)),
                    None,
                ) {
                    rt.FillRectangle(
                        &D2D_RECT_F {
                            left: 0.0,
                            top: 0.0,
                            right: w,
                            bottom: h,
                        },
                        &scrim,
                    );
                }

                let app_indices: Vec<usize> = st
                    .folders
                    .iter()
                    .find(|f| f.name.eq_ignore_ascii_case(&folder_name))
                    .map(|f| {
                        f.apps
                            .iter()
                            .filter_map(|k| {
                                st.all_apps
                                    .iter()
                                    .position(|a| a.app_key.eq_ignore_ascii_case(k))
                            })
                            .collect()
                    })
                    .unwrap_or_default();

                let fcols = 4usize;
                let frows = app_indices.len().max(1).div_ceil(fcols).min(3);
                let panel_w = 500.0_f32.min(w - 60.0);
                let panel_h = (56.0 + (frows as f32) * 108.0 + 18.0).min(h - 80.0);
                let pl = (w - panel_w) * 0.5;
                let pt = (h - panel_h) * 0.5;
                st.folder_panel_rect = (pl, pt, pl + panel_w, pt + panel_h);
                let prect = D2D_RECT_F {
                    left: pl,
                    top: pt,
                    right: pl + panel_w,
                    bottom: pt + panel_h,
                };
                paint_popover_shadow(&rt, prect, 18.0, tokens);
                let panel_bg = if tokens.is_dark {
                    ColorRgba::from_rgba_u8(28, 31, 39, 246)
                } else {
                    ColorRgba::from_rgba_u8(250, 251, 254, 250)
                };
                paint_elevated_card(&rt, prect, 18.0, panel_bg, tokens.card_border, tokens);

                if let Some(pb) = text_primary.as_ref() {
                    let hdr_u16: Vec<u16> = folder_name.encode_utf16().collect();
                    rt.DrawText(
                        &hdr_u16,
                        &st.monogram_fmt,
                        &D2D_RECT_F {
                            left: pl + 20.0,
                            top: pt + 12.0,
                            right: pl + panel_w - 20.0,
                            bottom: pt + 44.0,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                let inner_w = panel_w - 32.0;
                let cell_w = inner_w / (fcols as f32);
                let cell_h = 104.0;
                for (fi, &aidx) in app_indices.iter().take(fcols * 3).enumerate() {
                    let Some(app) = st.all_apps.get(aidx).cloned() else {
                        continue;
                    };
                    let fc = (fi % fcols) as f32;
                    let fr = (fi / fcols) as f32;
                    let tl = pl + 16.0 + fc * cell_w + 4.0;
                    let tt = pt + 52.0 + fr * cell_h + 4.0;
                    let tr = tl + cell_w - 8.0;
                    let tb = tt + cell_h - 8.0;
                    st.folder_tile_rects.push(((tl, tt, tr, tb), aidx));
                    if st.hovered_folder_app == Some(aidx) {
                        paint_elevated_card(
                            &rt,
                            D2D_RECT_F {
                                left: tl,
                                top: tt,
                                right: tr,
                                bottom: tb,
                            },
                            11.0,
                            tokens.hover_fill,
                            tokens.card_border,
                            tokens,
                        );
                    }
                    let isz = 48.0;
                    let il = tl + ((tr - tl) - isz) * 0.5;
                    let it = tt + 8.0;
                    let irect = D2D_RECT_F {
                        left: il,
                        top: it,
                        right: il + isz,
                        bottom: it + isz,
                    };
                    ensure_launcher_bitmap(&rt, st, &app.app_key);
                    if let Some(bmp) = st.bitmaps.get(&app.app_key) {
                        rt.DrawBitmap(
                            bmp,
                            Some(&irect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    if let Some(pb) = text_primary.as_ref() {
                        let lbl_u16: Vec<u16> = app.name.encode_utf16().collect();
                        rt.DrawText(
                            &lbl_u16,
                            &st.label_fmt,
                            &D2D_RECT_F {
                                left: tl + 2.0,
                                top: it + isz + 4.0,
                                right: tr - 2.0,
                                bottom: tb - 2.0,
                            },
                            pb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            if st.drag_active {
                if let Some((src_idx, _, _)) = st.drag_src_app {
                    if let Some(app) = st.all_apps.get(src_idx) {
                        let (dx, dy) = st.drag_cursor_dip;
                        let g_rect = D2D_RECT_F {
                            left: dx - 68.0,
                            top: dy - 16.0,
                            right: dx + 68.0,
                            bottom: dy + 16.0,
                        };
                        paint_badge_pill(
                            &rt,
                            g_rect,
                            10.0,
                            tokens.accent,
                            Some(tokens.accent_fg.with_alpha(0.45)),
                        );
                        if let Some(fg) = accent_fg_b.as_ref().or(text_primary.as_ref()) {
                            let u16s: Vec<u16> = app.name.encode_utf16().collect();
                            rt.DrawText(
                                &u16s,
                                &st.label_fmt,
                                &D2D_RECT_F {
                                    left: g_rect.left + 8.0,
                                    top: g_rect.top + 6.0,
                                    right: g_rect.right - 8.0,
                                    bottom: g_rect.bottom,
                                },
                                fg,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Launcher D2D target lost; recreating immediately");
                    st.target = None;
                    st.bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

unsafe fn ensure_launcher_bitmap(
    rt: &ID2D1HwndRenderTarget,
    st: &mut LauncherState,
    app_key: &str,
) {
    if st.bitmaps.contains_key(app_key) {
        return;
    }
    if let Some(icon_data) = st.icons_bgra.get(app_key) {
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
                D2D_SIZE_U {
                    width: icon_data.width,
                    height: icon_data.height,
                },
                Some(icon_data.bgra.as_ptr() as *const _),
                icon_data.width * 4,
                &props,
            )
        } {
            st.bitmaps.insert(app_key.to_string(), bmp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_apps(n: usize) -> Vec<IndexedApp> {
        (0..n)
            .map(|i| {
                let name = format!("App {i:02}");
                IndexedApp {
                    name_lower: name.to_ascii_lowercase(),
                    name,
                    path: format!("C:\\Apps\\app{i:02}.exe"),
                    app_key: format!("app{i:02}.exe"),
                    category: crate::index::AppCategory::Apps,
                }
            })
            .collect()
    }

    #[test]
    fn launcher_pagination_and_filtering() {
        let apps = sample_apps(45);
        assert_eq!(total_pages(apps.len()), 2);
        assert_eq!(page_slice_len(apps.len(), 0), 24);
        assert_eq!(page_slice_len(apps.len(), 1), 21);
        assert_eq!(page_slice_len(0, 0), 0);
        assert_eq!(total_pages(0), 1);

        let filtered = filter_app_indices(&apps, "app 0");
        // Matches App 00..09 (prefix) + App 10, 20, 30, 40 (subsequence) = 14
        assert_eq!(filtered.len(), 14);
        assert_eq!(filtered[0], 0);

        let exact = filter_app_indices(&apps, "app 07");
        assert_eq!(exact, vec![7]);
    }
}
