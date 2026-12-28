use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
    WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, DockEdge};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::MonitorInfo;
use crate::platform::win_events::{copy_text_to_clipboard, launch_path};

use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::theme::{FluentTokens, RADIUS_CARD, RADIUS_WINDOW, apply_dwm_surface_style, paint_glass_frame};

const WM_MOUSELEAVE: u32 = 0x02A3;
const STACK_W_DIP: f32 = 340.0;
const HEADER_H_DIP: f32 = 42.0;
const FOOTER_H_DIP: f32 = 40.0;
const ROW_H_DIP: f32 = 36.0;
const MAX_VISIBLE_ROWS: usize = 9;
const MAX_SCANNED_ITEMS: usize = 60;

#[derive(Debug, Clone)]
struct FolderEntry {
    name: String,
    path: PathBuf,
    is_dir: bool,
    modified: SystemTime,
    meta_label: String,
}

struct FolderStackInner {
    d2d: D2dContext,
    hwnd: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    title_fmt: IDWriteTextFormat,
    item_fmt: IDWriteTextFormat,
    meta_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    visible: bool,
    dpi: u32,
    width_dip: f32,
    height_dip: f32,
    folder_path: String,
    folder_label: String,
    entries: Vec<FolderEntry>,
    scroll_offset: usize,
    hovered_idx: Option<usize>,
    selected_idx: Option<usize>,
    hovered_footer: bool,
    hovered_grid_toggle: bool,
    grid_mode: bool,
    drag_start_dip: Option<(f32, f32, usize)>,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    tracking_mouse: bool,
}

thread_local! {
    static FOLDER_STACK: RefCell<Option<FolderStackInner>> = const { RefCell::new(None) };
}

/// Fluent popover displaying recent files in a pinned Dock folder stack.
pub struct FolderStackPopup;

impl FolderStackPopup {
    pub fn init(d2d: D2dContext) -> windows::core::Result<Self> {
        let title_fmt = d2d.create_text_format_weighted(13.5, true)?;
        let item_fmt = d2d.create_text_format_weighted(12.5, false)?;
        let meta_fmt = d2d.create_text_format_weighted(10.5, false)?;
        let icon_fmt = d2d.create_icon_format(15.0)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&item_fmt);
        d2d.set_single_line_ellipsis(&meta_fmt);
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = item_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = item_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = meta_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = meta_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(folder_stack_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_FolderStack"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("HazelDeck_FolderStack"),
                w!("HazelDeck Folder Stack"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                hinstance,
                None,
            )?
        };

        FOLDER_STACK.with(|cell| {
            *cell.borrow_mut() = Some(FolderStackInner {
                d2d,
                hwnd,
                target: None,
                title_fmt,
                item_fmt,
                meta_fmt,
                icon_fmt,
                visible: false,
                dpi: 96,
                width_dip: STACK_W_DIP,
                height_dip: 260.0,
                folder_path: String::new(),
                folder_label: String::new(),
                entries: Vec::new(),
                scroll_offset: 0,
                hovered_idx: None,
                selected_idx: None,
                hovered_footer: false,
                hovered_grid_toggle: false,
                grid_mode: false,
                drag_start_dip: None,
                tokens: FluentTokens::resolve(
                    crate::config::ThemeMode::Dark,
                    crate::ipc::SystemThemeSnapshot {
                        dark_mode: true,
                        accent_argb: 0xFF0078D4,
                    },
                ),
                backdrop: BackdropMode::Mica,
                tracking_mouse: false,
            });
        });

        Ok(Self)
    }

    pub fn toggle(
        folder_path: &str,
        monitor: &MonitorInfo,
        anchor_x_px: i32,
        anchor_y_px: i32,
        edge: DockEdge,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        FOLDER_STACK.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(inner) = borrow.as_mut() else {
                return;
            };

            if inner.visible && inner.folder_path.eq_ignore_ascii_case(folder_path) {
                hide_inner(inner);
                return;
            }

            let expanded = expand_env_path(folder_path);
            let path = PathBuf::from(&expanded);
            let label = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| expanded.clone());

            inner.folder_path = expanded;
            inner.folder_label = label;
            inner.entries = scan_recent_entries(&path);
            inner.scroll_offset = 0;
            inner.hovered_idx = None;
            inner.selected_idx = if inner.entries.is_empty() { None } else { Some(0) };
            inner.hovered_footer = false;
            inner.hovered_grid_toggle = false;
            inner.drag_start_dip = None;
            inner.dpi = monitor.dpi;
            inner.tokens = tokens;
            inner.backdrop = backdrop;

            let rows = inner.entries.len().clamp(1, MAX_VISIBLE_ROWS);
            let h_dip = HEADER_H_DIP + (rows as f32) * ROW_H_DIP + FOOTER_H_DIP + 12.0;
            inner.width_dip = STACK_W_DIP;
            inner.height_dip = h_dip;

            let w_px = dip_to_px(inner.width_dip.ceil() as i32, monitor.dpi).max(1);
            let h_px = dip_to_px(inner.height_dip.ceil() as i32, monitor.dpi).max(1);
            let gap_px = dip_to_px(10, monitor.dpi);

            let (mut x_px, mut y_px) = match edge {
                DockEdge::Bottom => (anchor_x_px - w_px / 2, anchor_y_px - h_px - gap_px),
                DockEdge::Left => (anchor_x_px + gap_px, anchor_y_px - h_px / 2),
                DockEdge::Right => (anchor_x_px - w_px - gap_px, anchor_y_px - h_px / 2),
            };
            x_px = x_px.clamp(monitor.work_area.left + 8, (monitor.work_area.right - w_px - 8).max(monitor.work_area.left + 8));
            y_px = y_px.clamp(monitor.work_area.top + 8, (monitor.work_area.bottom - h_px - 8).max(monitor.work_area.top + 8));

            apply_dwm_surface_style(inner.hwnd, tokens.is_dark, backdrop);
            if let Some(rt) = inner.target.as_ref() {
                unsafe {
                    rt.SetDpi(monitor.dpi as f32, monitor.dpi as f32);
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: w_px as u32,
                        height: h_px as u32,
                    });
                }
            }

            unsafe {
                let _ = SetWindowPos(
                    inner.hwnd,
                    HWND_TOPMOST,
                    x_px,
                    y_px,
                    w_px,
                    h_px,
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(inner.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(inner.hwnd);
                let _ = SetFocus(inner.hwnd);
                let _ = InvalidateRect(inner.hwnd, None, false);
            }
            inner.visible = true;
        });
    }

    pub fn hide() {
        FOLDER_STACK.with(|cell| {
            if let Some(inner) = cell.borrow_mut().as_mut() {
                hide_inner(inner);
            }
        });
    }
}

impl Drop for FolderStackPopup {
    fn drop(&mut self) {
        FOLDER_STACK.with(|cell| {
            if let Some(inner) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(inner.hwnd);
                }
            }
        });
    }
}

fn hide_inner(inner: &mut FolderStackInner) {
    if inner.visible {
        unsafe {
            let _ = ShowWindow(inner.hwnd, SW_HIDE);
        }
        inner.visible = false;
        inner.drag_start_dip = None;
    }
}

pub fn expand_env_path(raw: &str) -> String {
    let mut s = raw.to_string();
    if let Ok(up) = std::env::var("USERPROFILE") {
        s = s.replace("%USERPROFILE%", &up);
    }
    if let Ok(ad) = std::env::var("APPDATA") {
        s = s.replace("%APPDATA%", &ad);
    }
    s
}

fn scan_recent_entries(dir: &Path) -> Vec<FolderEntry> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten().take(256) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.eq_ignore_ascii_case("desktop.ini") {
            continue;
        }
        let path = entry.path();
        let meta = entry.metadata().ok();
        let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
        let modified = meta
            .as_ref()
            .and_then(|m| m.modified().ok())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        let meta_label = if is_dir {
            "Folder".to_string()
        } else {
            format_size(size)
        };
        out.push(FolderEntry {
            name,
            path,
            is_dir,
            modified,
            meta_label,
        });
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out.truncate(MAX_SCANNED_ITEMS);
    out
}

fn format_size(bytes: u64) -> String {
    const KB: u64 = 1024;
    const MB: u64 = 1024 * KB;
    const GB: u64 = 1024 * MB;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.1} MB", bytes as f64 / MB as f64)
    } else if bytes >= KB {
        format!("{} KB", (bytes + KB - 1) / KB)
    } else {
        format!("{bytes} B")
    }
}

unsafe extern "system" fn folder_stack_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                FolderStackPopup::hide();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hand = FOLDER_STACK.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .is_some_and(|i| i.hovered_idx.is_some() || i.hovered_footer || i.hovered_grid_toggle)
            });
            unsafe {
                let _ = SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let mut copy_drag_path: Option<String> = None;

            let need_paint = FOLDER_STACK.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(inner) = borrow.as_mut() else {
                    return false;
                };
                if !inner.tracking_mouse {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                    inner.tracking_mouse = true;
                }
                let x_dip = x_px * 96.0 / inner.dpi.max(96) as f32;
                let y_dip = y_px * 96.0 / inner.dpi.max(96) as f32;

                // Drag-out detection: if user drags a file row past 24 DIP, copy its path & open parent or drop-out.
                if let Some((sx, sy, idx)) = inner.drag_start_dip {
                    if (x_dip - sx).hypot(y_dip - sy) > 24.0 {
                        inner.drag_start_dip = None;
                        if let Some(ent) = inner.entries.get(idx) {
                            copy_drag_path = Some(ent.path.to_string_lossy().into_owned());
                        }
                    }
                }

                let old_h = (inner.hovered_idx, inner.hovered_footer, inner.hovered_grid_toggle);
                inner.hovered_grid_toggle = y_dip >= 8.0 && y_dip <= HEADER_H_DIP - 6.0 && x_dip >= inner.width_dip - 64.0 && x_dip <= inner.width_dip - 12.0;
                inner.hovered_footer = y_dip >= inner.height_dip - FOOTER_H_DIP;
                inner.hovered_idx = if y_dip >= HEADER_H_DIP && y_dip < inner.height_dip - FOOTER_H_DIP {
                    let row = ((y_dip - HEADER_H_DIP) / ROW_H_DIP).floor() as usize;
                    let idx = inner.scroll_offset + row;
                    if idx < inner.entries.len() {
                        Some(idx)
                    } else {
                        None
                    }
                } else {
                    None
                };

                old_h != (inner.hovered_idx, inner.hovered_footer, inner.hovered_grid_toggle)
            });

            if let Some(path) = copy_drag_path {
                copy_text_to_clipboard(&path);
            }
            if need_paint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            FOLDER_STACK.with(|cell| {
                if let Some(inner) = cell.borrow_mut().as_mut() {
                    inner.tracking_mouse = false;
                    inner.hovered_idx = None;
                    inner.hovered_footer = false;
                    inner.hovered_grid_toggle = false;
                }
            });
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) as u16) as i16;
            FOLDER_STACK.with(|cell| {
                if let Some(inner) = cell.borrow_mut().as_mut() {
                    let max_off = inner.entries.len().saturating_sub(MAX_VISIBLE_ROWS);
                    if delta < 0 {
                        inner.scroll_offset = (inner.scroll_offset + 2).min(max_off);
                    } else {
                        inner.scroll_offset = inner.scroll_offset.saturating_sub(2);
                    }
                }
            });
            unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            FOLDER_STACK.with(|cell| {
                if let Some(inner) = cell.borrow_mut().as_mut() {
                    let x_dip = x_px * 96.0 / inner.dpi.max(96) as f32;
                    let y_dip = y_px * 96.0 / inner.dpi.max(96) as f32;
                    if let Some(idx) = inner.hovered_idx {
                        inner.drag_start_dip = Some((x_dip, y_dip, idx));
                        inner.selected_idx = Some(idx);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let launch_target = FOLDER_STACK.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(inner) = borrow.as_mut() else {
                    return None;
                };
                inner.drag_start_dip = None;
                if inner.hovered_grid_toggle {
                    inner.grid_mode = !inner.grid_mode;
                    return None;
                }
                if inner.hovered_footer {
                    let p = inner.folder_path.clone();
                    hide_inner(inner);
                    return Some(p);
                }
                if let Some(idx) = inner.hovered_idx {
                    if let Some(ent) = inner.entries.get(idx) {
                        let p = ent.path.to_string_lossy().into_owned();
                        hide_inner(inner);
                        return Some(p);
                    }
                }
                None
            });
            if let Some(path) = launch_target {
                launch_path(&path);
            } else {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            let mut to_launch: Option<String> = None;
            if vk == VK_ESCAPE.0 {
                FolderStackPopup::hide();
                return LRESULT(0);
            }
            FOLDER_STACK.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(inner) = borrow.as_mut() else {
                    return;
                };
                let count = inner.entries.len();
                if count == 0 {
                    return;
                }
                if vk == VK_DOWN.0 {
                    let next = inner.selected_idx.map(|i| (i + 1).min(count - 1)).unwrap_or(0);
                    inner.selected_idx = Some(next);
                    if next >= inner.scroll_offset + MAX_VISIBLE_ROWS {
                        inner.scroll_offset = next + 1 - MAX_VISIBLE_ROWS;
                    }
                } else if vk == VK_UP.0 {
                    let prev = inner.selected_idx.map(|i| i.saturating_sub(1)).unwrap_or(0);
                    inner.selected_idx = Some(prev);
                    if prev < inner.scroll_offset {
                        inner.scroll_offset = prev;
                    }
                } else if vk == VK_RETURN.0 {
                    if let Some(idx) = inner.selected_idx {
                        if let Some(ent) = inner.entries.get(idx) {
                            to_launch = Some(ent.path.to_string_lossy().into_owned());
                            hide_inner(inner);
                        }
                    }
                }
            });
            if let Some(p) = to_launch {
                launch_path(&p);
            } else {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint_folder_stack(hwnd);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_folder_stack(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        BeginPaint(hwnd, &mut ps);
    }

    FOLDER_STACK.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(inner) = borrow.as_mut() else {
            return;
        };

        let w_px = dip_to_px(inner.width_dip.ceil() as i32, inner.dpi).max(1) as u32;
        let h_px = dip_to_px(inner.height_dip.ceil() as i32, inner.dpi).max(1) as u32;

        if inner.target.is_none() {
            match inner.d2d.create_hwnd_target(hwnd, w_px, h_px, inner.dpi) {
                Ok(rt) => inner.target = Some(rt),
                Err(err) => {
                    warn!(error = %err, "FolderStackPopup render target failed");
                    return;
                }
            }
        }
        let Some(rt) = inner.target.as_ref() else {
            return;
        };

        unsafe {
            rt.BeginDraw();
            let w = inner.width_dip;
            let h = inner.height_dip;
            let t = inner.tokens;

            paint_glass_frame(rt, w, h, RADIUS_WINDOW, t);

            // Header
            let title_w: Vec<u16> = inner.folder_label.encode_utf16().collect();
            if let Ok(text_brush) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_primary), None) {
                rt.DrawText(
                    &title_w,
                    &inner.title_fmt,
                    &D2D_RECT_F {
                        left: 16.0,
                        top: 6.0,
                        right: w - 70.0,
                        bottom: HEADER_H_DIP,
                    },
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // View toggle pill (List / Grid)
            let toggle_rect = D2D_RECT_F {
                left: w - 62.0,
                top: 10.0,
                right: w - 14.0,
                bottom: HEADER_H_DIP - 8.0,
            };
            if let Ok(bg_b) = rt.CreateSolidColorBrush(
                &to_d2d_color(if inner.hovered_grid_toggle { t.hover_fill } else { t.card_bg }),
                None,
            ) {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: toggle_rect,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    },
                    &bg_b,
                );
            }
            if let Ok(sub_b) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_secondary), None) {
                let lbl: Vec<u16> = (if inner.grid_mode { "List" } else { "Recent" })
                    .encode_utf16()
                    .collect();
                rt.DrawText(
                    &lbl,
                    &inner.meta_fmt,
                    &D2D_RECT_F {
                        left: toggle_rect.left,
                        top: toggle_rect.top,
                        right: toggle_rect.right - 6.0,
                        bottom: toggle_rect.bottom,
                    },
                    &sub_b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Separator
            if let Ok(sep_b) = rt.CreateSolidColorBrush(&to_d2d_color(t.surface_border), None) {
                rt.DrawLine(
                    D2D_POINT_2F { x: 12.0, y: HEADER_H_DIP },
                    D2D_POINT_2F { x: w - 12.0, y: HEADER_H_DIP },
                    &sep_b,
                    1.0,
                    None,
                );
            }

            // Entries
            if inner.entries.is_empty() {
                let empty_w: Vec<u16> = "Folder is empty".encode_utf16().collect();
                if let Ok(sub_b) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_secondary), None) {
                    rt.DrawText(
                        &empty_w,
                        &inner.item_fmt,
                        &D2D_RECT_F {
                            left: 16.0,
                            top: HEADER_H_DIP + 4.0,
                            right: w - 16.0,
                            bottom: HEADER_H_DIP + ROW_H_DIP,
                        },
                        &sub_b,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            } else {
                let start = inner.scroll_offset;
                let end = (start + MAX_VISIBLE_ROWS).min(inner.entries.len());
                for (vis_i, idx) in (start..end).enumerate() {
                    let ent = &inner.entries[idx];
                    let y0 = HEADER_H_DIP + 4.0 + (vis_i as f32) * ROW_H_DIP;
                    let row_rect = D2D_RECT_F {
                        left: 10.0,
                        top: y0 + 2.0,
                        right: w - 10.0,
                        bottom: y0 + ROW_H_DIP - 2.0,
                    };
                    let active = inner.hovered_idx == Some(idx) || inner.selected_idx == Some(idx);
                    if active {
                        if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(t.hover_fill), None) {
                            rt.FillRoundedRectangle(
                                &D2D1_ROUNDED_RECT {
                                    rect: row_rect,
                                    radiusX: RADIUS_CARD,
                                    radiusY: RADIUS_CARD,
                                },
                                &hb,
                            );
                        }
                    }

                    let glyph = if ent.is_dir { '\u{E8B7}' } else { '\u{E8A5}' };
                    let icon_col = if ent.is_dir { t.accent } else { t.text_secondary };
                    if let Ok(ib) = rt.CreateSolidColorBrush(&to_d2d_color(icon_col), None) {
                        draw_fluent_glyph(
                            rt,
                            &inner.icon_fmt,
                            &ib,
                            glyph,
                            D2D_RECT_F {
                                left: 18.0,
                                top: row_rect.top,
                                right: 40.0,
                                bottom: row_rect.bottom,
                            },
                        );
                    }

                    let name_w: Vec<u16> = ent.name.encode_utf16().collect();
                    if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_primary), None) {
                        rt.DrawText(
                            &name_w,
                            &inner.item_fmt,
                            &D2D_RECT_F {
                                left: 42.0,
                                top: row_rect.top,
                                right: w - 78.0,
                                bottom: row_rect.bottom,
                            },
                            &tb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }

                    let meta_w: Vec<u16> = ent.meta_label.encode_utf16().collect();
                    if let Ok(mb) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_secondary), None) {
                        rt.DrawText(
                            &meta_w,
                            &inner.meta_fmt,
                            &D2D_RECT_F {
                                left: w - 76.0,
                                top: row_rect.top,
                                right: w - 18.0,
                                bottom: row_rect.bottom,
                            },
                            &mb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            // Footer: "Open in Explorer"
            let fy = h - FOOTER_H_DIP;
            if let Ok(sep_b) = rt.CreateSolidColorBrush(&to_d2d_color(t.surface_border), None) {
                rt.DrawLine(
                    D2D_POINT_2F { x: 12.0, y: fy },
                    D2D_POINT_2F { x: w - 12.0, y: fy },
                    &sep_b,
                    1.0,
                    None,
                );
            }
            let foot_rect = D2D_RECT_F {
                left: 10.0,
                top: fy + 4.0,
                right: w - 10.0,
                bottom: h - 6.0,
            };
            if inner.hovered_footer {
                if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(t.hover_fill), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: foot_rect,
                            radiusX: RADIUS_CARD,
                            radiusY: RADIUS_CARD,
                        },
                        &hb,
                    );
                }
            }
            if let Ok(ab) = rt.CreateSolidColorBrush(&to_d2d_color(t.accent), None) {
                draw_fluent_glyph(
                    rt,
                    &inner.icon_fmt,
                    &ab,
                    '\u{E8DA}',
                    D2D_RECT_F {
                        left: 18.0,
                        top: foot_rect.top,
                        right: 40.0,
                        bottom: foot_rect.bottom,
                    },
                );
            }
            let open_w: Vec<u16> = "Open in Explorer".encode_utf16().collect();
            if let Ok(ab) = rt.CreateSolidColorBrush(&to_d2d_color(t.accent), None) {
                rt.DrawText(
                    &open_w,
                    &inner.item_fmt,
                    &D2D_RECT_F {
                        left: 42.0,
                        top: foot_rect.top,
                        right: w - 18.0,
                        bottom: foot_rect.bottom,
                    },
                    &ab,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    inner.target = None;
                }
            }
        }
    });

    unsafe {
        let _ = EndPaint(hwnd, &ps);
    }
}
