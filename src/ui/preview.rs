use std::cell::RefCell;

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize,
    DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
    RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::MonitorInfo;
use crate::platform::win_events::activate_window;

use super::d2d::{D2dContext, to_d2d_color};
use super::theme::{FluentTokens, apply_dwm_surface_style, paint_elevated_card, paint_glass_frame};

const WM_MOUSELEAVE: u32 = 0x02A3;
const CARD_W_DIP: i32 = 224;
const CARD_MIN_W_DIP: i32 = 160;
const CARD_GAP_DIP: i32 = 8;
const OUTER_PAD_DIP: i32 = 10;
const TITLE_H_DIP: i32 = 18;
const TITLE_THUMB_GAP_DIP: i32 = 6;
const THUMB_MAX_H_DIP: i32 = 132;
const THUMB_MIN_H_DIP: i32 = 56;
const MAX_CARDS: usize = 4;

struct PreviewCard {
    target_hwnd: isize,
    title: String,
    thumb_handle: isize,
    card_rect_dip: (f32, f32, f32, f32),
    thumb_rect_dip: (f32, f32, f32, f32),
}

struct PreviewState {
    hwnd: HWND,
    d2d: D2dContext,
    title_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    cards: Vec<PreviewCard>,
    hovered_idx: Option<usize>,
    mouse_inside: bool,
    visible: bool,
}

thread_local! {
    static PREVIEW_STATE: RefCell<Option<PreviewState>> = const { RefCell::new(None) };
}

/// Fluent DWM live window thumbnail preview popup triggered by hovering Dock icons.
pub struct PreviewPopup;

impl PreviewPopup {
    pub fn init(d2d: D2dContext, tokens: FluentTokens, backdrop: BackdropMode) -> windows::core::Result<Self> {
        let title_fmt = d2d.create_text_format_weighted(11.0, false)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        unsafe {
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(preview_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Preview"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Preview"),
                w!("HazelDeck Preview"),
                WS_POPUP,
                0,
                0,
                CARD_W_DIP + OUTER_PAD_DIP * 2,
                THUMB_MAX_H_DIP + TITLE_H_DIP + TITLE_THUMB_GAP_DIP + OUTER_PAD_DIP * 2,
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
        apply_dwm_surface_style(hwnd, tokens.is_dark, eff_backdrop);

        PREVIEW_STATE.with(|cell| {
            *cell.borrow_mut() = Some(PreviewState {
                hwnd,
                d2d,
                title_fmt,
                target: None,
                dpi: 96,
                width_px: (CARD_W_DIP + OUTER_PAD_DIP * 2) as u32,
                height_px: (THUMB_MAX_H_DIP + TITLE_H_DIP + TITLE_THUMB_GAP_DIP + OUTER_PAD_DIP * 2)
                    as u32,
                width_dip: (CARD_W_DIP + OUTER_PAD_DIP * 2) as f32,
                height_dip: (THUMB_MAX_H_DIP + TITLE_H_DIP + TITLE_THUMB_GAP_DIP + OUTER_PAD_DIP * 2)
                    as f32,
                tokens,
                backdrop,
                cards: Vec::new(),
                hovered_idx: None,
                mouse_inside: false,
                visible: false,
            });
        });

        Ok(Self)
    }

    pub fn show(
        anchor_center_x_px: i32,
        anchor_top_y_px: i32,
        mon: &MonitorInfo,
        windows_list: &[(isize, String)],
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        if windows_list.is_empty() {
            Self::hide();
            return;
        }

        let count = windows_list.len().min(MAX_CARDS);
        let single = count == 1;
        let inner_pad = if single { 0 } else { 6 };

        // For single-window previews, fit BOTH width and height to the live DWM thumbnail's
        // actual aspect ratio so all 4 sides have identical symmetric OUTER_PAD_DIP padding.
        let (card_w_dip, thumb_slot_w_dip, thumb_slot_h_dip) = if single {
            let src = HWND(windows_list[0].0 as *mut _);
            let mut fit_w = CARD_W_DIP;
            let mut fit_h = 124_i32;
            PREVIEW_STATE.with(|cell| {
                if let Some(st) = cell.borrow().as_ref() {
                    if let Ok(th) = unsafe { DwmRegisterThumbnail(st.hwnd, src) } {
                        if let Ok(sz) = unsafe { DwmQueryThumbnailSourceSize(th) } {
                            if sz.cx > 0 && sz.cy > 0 {
                                let scale = (CARD_W_DIP as f32 / sz.cx as f32)
                                    .min(THUMB_MAX_H_DIP as f32 / sz.cy as f32);
                                let raw_w = (sz.cx as f32 * scale).round() as i32;
                                let raw_h = (sz.cy as f32 * scale).round() as i32;
                                fit_w = raw_w.clamp(CARD_MIN_W_DIP, CARD_W_DIP);
                                fit_h = raw_h.clamp(THUMB_MIN_H_DIP, THUMB_MAX_H_DIP);
                            }
                        }
                        unsafe {
                            let _ = DwmUnregisterThumbnail(th);
                        }
                    }
                }
            });
            (fit_w, fit_w, fit_h)
        } else {
            (CARD_W_DIP, CARD_W_DIP - inner_pad * 2, 116)
        };

        let card_h_dip =
            inner_pad + TITLE_H_DIP + TITLE_THUMB_GAP_DIP + thumb_slot_h_dip + inner_pad;
        let total_w_dip =
            OUTER_PAD_DIP * 2 + (count as i32) * card_w_dip + ((count as i32) - 1) * CARD_GAP_DIP;
        let total_h_dip = OUTER_PAD_DIP * 2 + card_h_dip;

        let total_w_px = dip_to_px(total_w_dip, mon.dpi).max(1);
        let total_h_px = dip_to_px(total_h_dip, mon.dpi).max(1);
        let gap_above_px = dip_to_px(10, mon.dpi);

        let mut left = anchor_center_x_px - total_w_px / 2;
        let min_left = mon.work_area.left + dip_to_px(8, mon.dpi);
        let max_left = mon.work_area.right - total_w_px - dip_to_px(8, mon.dpi);
        left = left.clamp(min_left, max_left.max(min_left));
        let top = (anchor_top_y_px - total_h_px - gap_above_px).max(mon.work_area.top + 8);

        PREVIEW_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return;
            };

            clear_thumbnails(&mut st.cards);
            let eff_backdrop = match backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, tokens.is_dark, eff_backdrop);

            st.dpi = mon.dpi;
            st.width_px = total_w_px as u32;
            st.height_px = total_h_px as u32;
            st.width_dip = total_w_dip as f32;
            st.height_dip = total_h_dip as f32;
            st.tokens = tokens;
            st.backdrop = backdrop;
            st.hovered_idx = None;
            st.visible = true;

            if let Some(rt) = st.target.as_ref() {
                unsafe {
                    rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: st.width_px,
                        height: st.height_px,
                    });
                }
            }

            unsafe {
                let _ = SetWindowPos(
                    st.hwnd,
                    HWND_TOPMOST,
                    left,
                    top,
                    total_w_px,
                    total_h_px,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(st.hwnd, SW_SHOWNOACTIVATE);
            }

            for (idx, (target_raw, title)) in windows_list.iter().take(MAX_CARDS).enumerate() {
                let card_x_dip = OUTER_PAD_DIP + (idx as i32) * (card_w_dip + CARD_GAP_DIP);
                let card_y_dip = OUTER_PAD_DIP;

                let thumb_area_left = dip_to_px(card_x_dip + inner_pad, mon.dpi);
                let thumb_area_top =
                    dip_to_px(card_y_dip + inner_pad + TITLE_H_DIP + TITLE_THUMB_GAP_DIP, mon.dpi);
                let thumb_area_w = dip_to_px(thumb_slot_w_dip, mon.dpi).max(1);
                let thumb_area_h = dip_to_px(thumb_slot_h_dip, mon.dpi).max(1);

                let (thumb_handle, dst_rect_px) = register_scaled_thumbnail(
                    st.hwnd,
                    HWND(*target_raw as *mut _),
                    thumb_area_left,
                    thumb_area_top,
                    thumb_area_w,
                    thumb_area_h,
                );
                let px_to_dip = 96.0 / (mon.dpi.max(96) as f32);

                st.cards.push(PreviewCard {
                    target_hwnd: *target_raw,
                    title: title.clone(),
                    thumb_handle,
                    card_rect_dip: (
                        card_x_dip as f32,
                        card_y_dip as f32,
                        (card_x_dip + card_w_dip) as f32,
                        (card_y_dip + card_h_dip) as f32,
                    ),
                    thumb_rect_dip: (
                        dst_rect_px.left as f32 * px_to_dip,
                        dst_rect_px.top as f32 * px_to_dip,
                        dst_rect_px.right as f32 * px_to_dip,
                        dst_rect_px.bottom as f32 * px_to_dip,
                    ),
                });
            }

            unsafe {
                let _ = InvalidateRect(st.hwnd, None, false);
            }
        });
    }

    pub fn is_mouse_inside() -> bool {
        PREVIEW_STATE.with(|cell| {
            cell.borrow()
                .as_ref()
                .map(|st| st.visible && st.mouse_inside)
                .unwrap_or(false)
        })
    }

    pub fn hide() {
        let hide_hwnd: Option<HWND> = PREVIEW_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            clear_thumbnails(&mut st.cards);
            st.visible = false;
            st.mouse_inside = false;
            st.hovered_idx = None;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for PreviewPopup {
    fn drop(&mut self) {
        PREVIEW_STATE.with(|cell| {
            if let Some(mut st) = cell.borrow_mut().take() {
                clear_thumbnails(&mut st.cards);
                unsafe {
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn clear_thumbnails(cards: &mut Vec<PreviewCard>) {
    for card in cards.drain(..) {
        if card.thumb_handle != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(card.thumb_handle);
            }
        }
    }
}

fn register_scaled_thumbnail(
    dest_hwnd: HWND,
    src_hwnd: HWND,
    left: i32,
    top: i32,
    max_w: i32,
    max_h: i32,
) -> (isize, RECT) {
    let fallback_rc = RECT {
        left,
        top,
        right: left + max_w,
        bottom: top + max_h,
    };
    let Ok(thumb) = (unsafe { DwmRegisterThumbnail(dest_hwnd, src_hwnd) }) else {
        return (0, fallback_rc);
    };

    let (dst_left, dst_top, dst_right, dst_bottom) =
        if let Ok(size) = unsafe { DwmQueryThumbnailSourceSize(thumb) } {
            if size.cx > 0 && size.cy > 0 {
                let scale = (max_w as f32 / size.cx as f32).min(max_h as f32 / size.cy as f32);
                let w = ((size.cx as f32) * scale).round() as i32;
                let h = ((size.cy as f32) * scale).round() as i32;
                let x = left + (max_w - w) / 2;
                let y = top + (max_h - h) / 2;
                (x, y, x + w, y + h)
            } else {
                (left, top, left + max_w, top + max_h)
            }
        } else {
            (left, top, left + max_w, top + max_h)
        };

    let dst_rc = RECT {
        left: dst_left,
        top: dst_top,
        right: dst_right,
        bottom: dst_bottom,
    };

    let props = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION
            | DWM_TNP_VISIBLE
            | DWM_TNP_OPACITY
            | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: dst_rc,
        opacity: 255,
        fVisible: true.into(),
        fSourceClientAreaOnly: false.into(),
        ..Default::default()
    };

    if unsafe { DwmUpdateThumbnailProperties(thumb, &props) }.is_err() {
        unsafe {
            let _ = DwmUnregisterThumbnail(thumb);
        }
        return (0, fallback_rc);
    }

    (thumb, dst_rc)
}

unsafe extern "system" fn preview_wndproc(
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
            let repaint = PREVIEW_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                if !st.mouse_inside {
                    st.mouse_inside = true;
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
                let x_dip = x_px * 96.0 / (st.dpi.max(96) as f32);
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                let new_hover = st.cards.iter().position(|c| {
                    let (l, t, r, b) = c.card_rect_dip;
                    x_dip >= l && x_dip <= r && y_dip >= t && y_dip <= b
                });
                if new_hover != st.hovered_idx {
                    st.hovered_idx = new_hover;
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
        WM_MOUSELEAVE => {
            PreviewPopup::hide();
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let clicked = PREVIEW_STATE.with(|cell| {
                let borrow = cell.borrow();
                let st = borrow.as_ref()?;
                let x_dip = x_px * 96.0 / (st.dpi.max(96) as f32);
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                st.cards
                    .iter()
                    .find(|c| {
                        let (l, t, r, b) = c.card_rect_dip;
                        x_dip >= l && x_dip <= r && y_dip >= t && y_dip <= b
                    })
                    .map(|c| c.target_hwnd)
            });
            if let Some(target) = clicked {
                PreviewPopup::hide();
                activate_window(target);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_preview(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_preview(hwnd: HWND) {
    PREVIEW_STATE.with(|cell| {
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

        let tokens = st.tokens;
        let single = st.cards.len() == 1;
        unsafe {
            let cur_px = rt.GetPixelSize();
            if cur_px.width != st.width_px || cur_px.height != st.height_px {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: st.width_px,
                    height: st.height_px,
                });
            }
            let target_dpi = st.dpi.max(96) as f32;
            rt.SetDpi(target_dpi, target_dpi);

            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(st.backdrop),
            )));
            paint_glass_frame(rt, st.width_dip, st.height_dip, 12.0, tokens);

            let text_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let frame_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                .ok();
            let hover_frame_brush = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent.with_alpha(0.8)), None)
                .ok();

            for (idx, card) in st.cards.iter().enumerate() {
                let (l, t, r, b) = card.card_rect_dip;
                let (tl, tt, tr, tb_y) = card.thumb_rect_dip;
                let is_hovered = st.hovered_idx == Some(idx);

                // Avoid chunky card-inside-a-card double frame when previewing a single window;
                // only draw inner cards to separate multiple window previews.
                if !single {
                    let card_rect = D2D_RECT_F {
                        left: l,
                        top: t,
                        right: r,
                        bottom: b,
                    };
                    if is_hovered {
                        paint_elevated_card(
                            rt,
                            card_rect,
                            8.0,
                            tokens.accent_soft,
                            tokens.accent.with_alpha(0.75),
                            tokens,
                        );
                    } else {
                        paint_elevated_card(
                            rt,
                            card_rect,
                            8.0,
                            tokens.card_bg,
                            tokens.card_border,
                            tokens,
                        );
                    }
                }

                // Crisp 1px framing around the live DWM thumbnail
                let thumb_frame = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: tl - 0.5,
                        top: tt - 0.5,
                        right: tr + 0.5,
                        bottom: tb_y + 0.5,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                if is_hovered && single {
                    if let Some(hb) = hover_frame_brush.as_ref() {
                        rt.DrawRoundedRectangle(&thumb_frame, hb, 1.25, None);
                    }
                } else if let Some(fb) = frame_brush.as_ref() {
                    rt.DrawRoundedRectangle(&thumb_frame, fb, 1.0, None);
                }

                if let Some(tb) = text_brush.as_ref() {
                    let title_text = if card.title.is_empty() {
                        "Window"
                    } else {
                        card.title.as_str()
                    };
                    let title_w: Vec<u16> = title_text.encode_utf16().collect();
                    let pad_x = if single { 0.0 } else { 6.0 };
                    let top_off = if single { 0.0 } else { 6.0 };
                    let title_rect = D2D_RECT_F {
                        left: l + pad_x,
                        top: t + top_off,
                        right: r - pad_x,
                        bottom: t + top_off + TITLE_H_DIP as f32,
                    };
                    rt.DrawText(
                        &title_w,
                        &st.title_fmt,
                        &title_rect,
                        tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Preview D2D target lost; recreating on next paint");
                    st.target = None;
                }
            }
        }
    });
}
