use std::cell::RefCell;

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION, DWM_TNP_SOURCECLIENTAREAONLY,
    DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize, DwmRegisterThumbnail, DwmUnregisterThumbnail,
    DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, IDC_HAND, LoadCursorW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, resolve_active_monitor};
use crate::platform::win_events::activate_window;
use crate::state::ShellState;

use super::d2d::{D2dContext, to_d2d_color};
use super::theme::{FluentTokens, RADIUS_CARD, apply_dwm_surface_style};
use super::topbar::pretty_app_name;

#[derive(Debug, Clone)]
struct OverviewTile {
    hwnd: isize,
    app_name: String,
    title: String,
    card_dip: (f32, f32, f32, f32),
    #[allow(dead_code)]
    thumb_rect_px: RECT,
}

struct OverviewInner {
    d2d: D2dContext,
    hwnd: HWND,
    target: Option<ID2D1HwndRenderTarget>,
    header_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    visible: bool,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    filter: String,
    all_windows: Vec<(isize, String, String)>,
    tiles: Vec<OverviewTile>,
    thumbs: Vec<isize>,
    selected_idx: usize,
    hovered_idx: Option<usize>,
}

thread_local! {
    static OVERVIEW_STATE: RefCell<Option<OverviewInner>> = const { RefCell::new(None) };
}

/// Mission Control / Window Overview surface using live DWM Thumbnails + keyboard filter-to-focus.
pub struct OverviewSurface;

impl OverviewSurface {
    pub fn init(d2d: D2dContext) -> windows::core::Result<Self> {
        let header_fmt = d2d.create_text_format_weighted(18.0, true)?;
        let title_fmt = d2d.create_text_format_weighted(12.5, true)?;
        let sub_fmt = d2d.create_text_format_weighted(11.0, false)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&sub_fmt);
        unsafe {
            let _ = header_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = header_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(overview_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Overview"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                w!("HazelDeck_Overview"),
                w!("HazelDeck Window Overview"),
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

        OVERVIEW_STATE.with(|cell| {
            *cell.borrow_mut() = Some(OverviewInner {
                d2d,
                hwnd,
                target: None,
                header_fmt,
                title_fmt,
                sub_fmt,
                visible: false,
                dpi: 96,
                width_px: 1,
                height_px: 1,
                width_dip: 1.0,
                height_dip: 1.0,
                tokens: FluentTokens::resolve(
                    crate::config::ThemeMode::Dark,
                    crate::ipc::SystemThemeSnapshot {
                        dark_mode: true,
                        accent_argb: 0xFF0078D4,
                    },
                ),
                backdrop: BackdropMode::Acrylic,
                filter: String::new(),
                all_windows: Vec::new(),
                tiles: Vec::new(),
                thumbs: Vec::new(),
                selected_idx: 0,
                hovered_idx: None,
            });
        });

        Ok(Self)
    }

    pub fn toggle(state: &ShellState) {
        if !state.config.overview.enabled {
            return;
        }
        let is_vis = OVERVIEW_STATE.with(|c| c.borrow().as_ref().is_some_and(|i| i.visible));
        if is_vis {
            Self::hide();
            return;
        }

        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        // Collect all open windows (grouped by app when overview.group_by_app is true)
        let mut windows_list: Vec<(isize, String, String)> = Vec::new();
        for grp in state.mru.groups() {
            let app_name = pretty_app_name(&grp.app_key);
            for &h in &grp.windows {
                let title = state.windows.get_title(h).unwrap_or_default();
                windows_list.push((h, app_name.clone(), title));
            }
        }
        if state.config.overview.group_by_app {
            windows_list.sort_by(|a, b| a.1.to_ascii_lowercase().cmp(&b.1.to_ascii_lowercase()));
        }

        OVERVIEW_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(inner) = borrow.as_mut() else {
                return;
            };
            inner.dpi = mon.dpi;
            inner.width_px = mon.bounds.width().max(1) as u32;
            inner.height_px = mon.bounds.height().max(1) as u32;
            inner.width_dip = (inner.width_px as f32) * 96.0 / (mon.dpi.max(96) as f32);
            inner.height_dip = (inner.height_px as f32) * 96.0 / (mon.dpi.max(96) as f32);
            inner.tokens = state.tokens;
            inner.backdrop = BackdropMode::Acrylic;
            inner.filter.clear();
            inner.all_windows = windows_list;
            inner.selected_idx = 0;
            inner.hovered_idx = None;

            apply_dwm_surface_style(inner.hwnd, state.tokens.is_dark, BackdropMode::Acrylic);
            if let Some(rt) = inner.target.as_ref() {
                unsafe {
                    rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: inner.width_px,
                        height: inner.height_px,
                    });
                }
            }

            unsafe {
                let _ = SetWindowPos(
                    inner.hwnd,
                    HWND_TOPMOST,
                    mon.bounds.left,
                    mon.bounds.top,
                    inner.width_px as i32,
                    inner.height_px as i32,
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(inner.hwnd, SW_SHOW);
                let _ = SetForegroundWindow(inner.hwnd);
                let _ = SetFocus(inner.hwnd);
            }
            inner.visible = true;
            rebuild_overview_layout_and_thumbs(inner);
            unsafe {
                let _ = InvalidateRect(inner.hwnd, None, false);
            }
        });
    }

    pub fn hide() {
        OVERVIEW_STATE.with(|cell| {
            if let Some(inner) = cell.borrow_mut().as_mut() {
                hide_overview_inner(inner);
            }
        });
    }

    #[allow(dead_code)]
    pub fn is_visible() -> bool {
        OVERVIEW_STATE.with(|c| c.borrow().as_ref().is_some_and(|i| i.visible))
    }

    /// Checks whether the cursor is in the configured hot corner on `mon`.
    #[allow(dead_code)]
    pub fn check_hot_corner(mon: &MonitorInfo, corner: crate::config::OverviewHotCorner) -> bool {
        use crate::config::OverviewHotCorner;
        use windows::Win32::Foundation::POINT;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
        if corner == OverviewHotCorner::None {
            return false;
        }
        let mut pt = POINT::default();
        if unsafe { GetCursorPos(&mut pt).is_err() } {
            return false;
        }
        let tol = 4;
        match corner {
            OverviewHotCorner::None => false,
            OverviewHotCorner::TopLeft => {
                pt.x <= mon.bounds.left + tol && pt.y <= mon.bounds.top + tol
            }
            OverviewHotCorner::TopRight => {
                pt.x >= mon.bounds.right - tol && pt.y <= mon.bounds.top + tol
            }
            OverviewHotCorner::BottomLeft => {
                pt.x <= mon.bounds.left + tol && pt.y >= mon.bounds.bottom - tol
            }
            OverviewHotCorner::BottomRight => {
                pt.x >= mon.bounds.right - tol && pt.y >= mon.bounds.bottom - tol
            }
        }
    }
}

impl Drop for OverviewSurface {
    fn drop(&mut self) {
        OVERVIEW_STATE.with(|cell| {
            if let Some(mut inner) = cell.borrow_mut().take() {
                unregister_all_thumbs(&mut inner);
                unsafe {
                    let _ = DestroyWindow(inner.hwnd);
                }
            }
        });
    }
}

fn hide_overview_inner(inner: &mut OverviewInner) {
    unregister_all_thumbs(inner);
    if inner.visible {
        unsafe {
            let _ = ShowWindow(inner.hwnd, SW_HIDE);
        }
        inner.visible = false;
    }
}

fn unregister_all_thumbs(inner: &mut OverviewInner) {
    for t in inner.thumbs.drain(..) {
        unsafe {
            let _ = DwmUnregisterThumbnail(t);
        }
    }
}

fn rebuild_overview_layout_and_thumbs(inner: &mut OverviewInner) {
    unregister_all_thumbs(inner);
    inner.tiles.clear();

    let q = inner.filter.trim().to_ascii_lowercase();
    let filtered: Vec<(isize, String, String)> = inner
        .all_windows
        .iter()
        .filter(|(_, app, title)| {
            q.is_empty()
                || app.to_ascii_lowercase().contains(&q)
                || title.to_ascii_lowercase().contains(&q)
        })
        .take(16)
        .cloned()
        .collect();

    let n = filtered.len();
    if n == 0 {
        inner.selected_idx = 0;
        return;
    }
    if inner.selected_idx >= n {
        inner.selected_idx = n - 1;
    }

    let cols = match n {
        1 => 1,
        2 => 2,
        3..=6 => 3,
        _ => 4,
    };
    let rows = (n + cols - 1) / cols;

    let pad_x = 64.0f32;
    let top_bar = 84.0f32;
    let pad_bottom = 56.0f32;
    let gap = 24.0f32;
    let avail_w = (inner.width_dip - pad_x * 2.0 - gap * (cols.saturating_sub(1) as f32)).max(120.0);
    let avail_h = (inner.height_dip - top_bar - pad_bottom - gap * (rows.saturating_sub(1) as f32)).max(100.0);

    let card_w = (avail_w / cols as f32).min(460.0);
    let card_h = (avail_h / rows as f32).min(300.0);
    let total_grid_w = card_w * cols as f32 + gap * (cols.saturating_sub(1) as f32);
    let total_grid_h = card_h * rows as f32 + gap * (rows.saturating_sub(1) as f32);
    let start_x = (inner.width_dip - total_grid_w) * 0.5;
    let start_y = top_bar + (inner.height_dip - top_bar - pad_bottom - total_grid_h).max(0.0) * 0.5;

    for (idx, (src_hwnd, app_name, title)) in filtered.into_iter().enumerate() {
        let r = idx / cols;
        let c = idx % cols;
        let x0 = start_x + (c as f32) * (card_w + gap);
        let y0 = start_y + (r as f32) * (card_h + gap);
        let x1 = x0 + card_w;
        let y1 = y0 + card_h;

        let thumb_l = dip_to_px((x0 + 10.0).round() as i32, inner.dpi);
        let thumb_t = dip_to_px((y0 + 10.0).round() as i32, inner.dpi);
        let thumb_r = dip_to_px((x1 - 10.0).round() as i32, inner.dpi);
        let thumb_b = dip_to_px((y1 - 40.0).round() as i32, inner.dpi);

        let mut dest_rc = RECT {
            left: thumb_l,
            top: thumb_t,
            right: thumb_r.max(thumb_l + 1),
            bottom: thumb_b.max(thumb_t + 1),
        };

        if let Ok(thumb) = unsafe { DwmRegisterThumbnail(inner.hwnd, HWND(src_hwnd as *mut _)) } {
            if let Ok(src_sz) = unsafe { DwmQueryThumbnailSourceSize(thumb) } {
                if src_sz.cx > 0 && src_sz.cy > 0 {
                    let avail_tw = (dest_rc.right - dest_rc.left) as f32;
                    let avail_th = (dest_rc.bottom - dest_rc.top) as f32;
                    let scale = (avail_tw / src_sz.cx as f32).min(avail_th / src_sz.cy as f32);
                    let dw = (src_sz.cx as f32 * scale).round() as i32;
                    let dh = (src_sz.cy as f32 * scale).round() as i32;
                    let cx = (dest_rc.left + dest_rc.right) / 2;
                    let cy = (dest_rc.top + dest_rc.bottom) / 2;
                    dest_rc = RECT {
                        left: cx - dw / 2,
                        top: cy - dh / 2,
                        right: cx + dw / 2,
                        bottom: cy + dh / 2,
                    };
                }
            }
            let props = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION
                    | DWM_TNP_VISIBLE
                    | DWM_TNP_OPACITY
                    | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: dest_rc,
                opacity: 255,
                fVisible: true.into(),
                fSourceClientAreaOnly: false.into(),
                ..Default::default()
            };
            unsafe {
                let _ = DwmUpdateThumbnailProperties(thumb, &props);
            }
            inner.thumbs.push(thumb);
        }

        inner.tiles.push(OverviewTile {
            hwnd: src_hwnd,
            app_name,
            title,
            card_dip: (x0, y0, x1, y1),
            thumb_rect_px: dest_rc,
        });
    }
}

unsafe extern "system" fn overview_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                OverviewSurface::hide();
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hand = OVERVIEW_STATE.with(|c| c.borrow().as_ref().is_some_and(|i| i.hovered_idx.is_some()));
            unsafe {
                let _ = SetCursor(LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let repaint = OVERVIEW_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(inner) = borrow.as_mut() else {
                    return false;
                };
                let x_dip = x_px * 96.0 / inner.dpi.max(96) as f32;
                let y_dip = y_px * 96.0 / inner.dpi.max(96) as f32;
                let hit = inner.tiles.iter().position(|t| {
                    let (l, top, r, b) = t.card_dip;
                    x_dip >= l && x_dip <= r && y_dip >= top && y_dip <= b
                });
                if hit != inner.hovered_idx {
                    inner.hovered_idx = hit;
                    if let Some(idx) = hit {
                        inner.selected_idx = idx;
                    }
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
        WM_LBUTTONDOWN => {
            let target = OVERVIEW_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let inner = borrow.as_mut()?;
                let hit = inner.hovered_idx;
                let res = hit.and_then(|idx| inner.tiles.get(idx).map(|t| t.hwnd));
                hide_overview_inner(inner);
                res
            });
            if let Some(h) = target {
                activate_window(h);
            }
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    OVERVIEW_STATE.with(|cell| {
                        if let Some(inner) = cell.borrow_mut().as_mut() {
                            inner.filter.push(ch);
                            inner.selected_idx = 0;
                            rebuild_overview_layout_and_thumbs(inner);
                        }
                    });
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
                OverviewSurface::hide();
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let target = OVERVIEW_STATE.with(|cell| {
                    let mut borrow = cell.borrow_mut();
                    let inner = borrow.as_mut()?;
                    let h = inner.tiles.get(inner.selected_idx).map(|t| t.hwnd);
                    hide_overview_inner(inner);
                    h
                });
                if let Some(h) = target {
                    activate_window(h);
                }
                return LRESULT(0);
            }
            if vk == VK_BACK.0 {
                OVERVIEW_STATE.with(|cell| {
                    if let Some(inner) = cell.borrow_mut().as_mut() {
                        inner.filter.pop();
                        inner.selected_idx = 0;
                        rebuild_overview_layout_and_thumbs(inner);
                    }
                });
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
                return LRESULT(0);
            }
            if matches!(vk, x if x == VK_LEFT.0 || x == VK_RIGHT.0 || x == VK_UP.0 || x == VK_DOWN.0) {
                OVERVIEW_STATE.with(|cell| {
                    if let Some(inner) = cell.borrow_mut().as_mut() {
                        let n = inner.tiles.len();
                        if n > 0 {
                            if vk == VK_RIGHT.0 || vk == VK_DOWN.0 {
                                inner.selected_idx = (inner.selected_idx + 1) % n;
                            } else {
                                inner.selected_idx = if inner.selected_idx == 0 { n - 1 } else { inner.selected_idx - 1 };
                            }
                        }
                    }
                });
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            paint_overview(hwnd);
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_overview(hwnd: HWND) {
    let mut ps = PAINTSTRUCT::default();
    unsafe {
        BeginPaint(hwnd, &mut ps);
    }

    OVERVIEW_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(inner) = borrow.as_mut() else {
            return;
        };
        if inner.target.is_none() {
            match inner
                .d2d
                .create_hwnd_target(hwnd, inner.width_px, inner.height_px, inner.dpi)
            {
                Ok(rt) => inner.target = Some(rt),
                Err(err) => {
                    warn!(error = %err, "Overview render target failed");
                    return;
                }
            }
        }
        let Some(rt) = inner.target.as_ref() else {
            return;
        };

        unsafe {
            rt.BeginDraw();
            let t = inner.tokens;
            rt.Clear(Some(&to_d2d_color(t.surface_bg.with_alpha(0.76))));

            // Top header / live filter prompt
            let header_text = if inner.filter.is_empty() {
                format!("Window Overview ({})  ·  Type to filter  ·  Esc to close", inner.tiles.len())
            } else {
                format!("Filter: {}  ({} matches)", inner.filter, inner.tiles.len())
            };
            let hdr_w: Vec<u16> = header_text.encode_utf16().collect();
            if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_primary), None) {
                rt.DrawText(
                    &hdr_w,
                    &inner.header_fmt,
                    &D2D_RECT_F {
                        left: 24.0,
                        top: 20.0,
                        right: inner.width_dip - 24.0,
                        bottom: 64.0,
                    },
                    &tb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            for (idx, tile) in inner.tiles.iter().enumerate() {
                let (l, top, r, b) = tile.card_dip;
                let selected = idx == inner.selected_idx || inner.hovered_idx == Some(idx);
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: l,
                        top,
                        right: r,
                        bottom: b,
                    },
                    radiusX: RADIUS_CARD,
                    radiusY: RADIUS_CARD,
                };
                if let Ok(bg_b) = rt.CreateSolidColorBrush(
                    &to_d2d_color(if selected { t.card_bg_elevated } else { t.card_bg }),
                    None,
                ) {
                    rt.FillRoundedRectangle(&rr, &bg_b);
                }
                let border_col = if selected { t.accent } else { t.surface_border };
                if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(border_col), None) {
                    rt.DrawRoundedRectangle(&rr, &bb, if selected { 2.0 } else { 1.0 }, None);
                }

                let app_w: Vec<u16> = tile.app_name.encode_utf16().collect();
                if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_primary), None) {
                    rt.DrawText(
                        &app_w,
                        &inner.title_fmt,
                        &D2D_RECT_F {
                            left: l + 12.0,
                            top: b - 36.0,
                            right: r - 12.0,
                            bottom: b - 18.0,
                        },
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                let title_w: Vec<u16> = tile.title.encode_utf16().collect();
                if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(t.text_secondary), None) {
                    rt.DrawText(
                        &title_w,
                        &inner.sub_fmt,
                        &D2D_RECT_F {
                            left: l + 12.0,
                            top: b - 19.0,
                            right: r - 12.0,
                            bottom: b - 4.0,
                        },
                        &sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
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
