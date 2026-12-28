use std::cell::RefCell;

use tracing::{info, warn};
use windows::Win32::Devices::Display::{
    SDC_APPLY, SDC_TOPOLOGY_CLONE, SDC_TOPOLOGY_EXTEND, SDC_TOPOLOGY_EXTERNAL,
    SDC_TOPOLOGY_INTERNAL, SetDisplayConfig,
};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, LoadCursorW,
    RegisterClassW, SW_HIDE, SW_SHOW, SWP_SHOWWINDOW, SetForegroundWindow, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_PAINT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::ipc::ProjectionMode;
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::resolve_active_monitor;
use crate::state::ShellState;

use super::components::paint_icon_badge;
use super::d2d::{D2dContext, to_d2d_color};
use super::theme::{
    FluentTokens, RADIUS_CARD, apply_dwm_surface_style, paint_elevated_card, paint_glass_frame,
};

const PROJ_W_DIP: i32 = 368;
const PROJ_H_DIP: i32 = 318;
const HEADER_H_DIP: f32 = 46.0;
const ROW_H_DIP: f32 = 58.0;
const PAD_X_DIP: f32 = 14.0;

const MODES: [(ProjectionMode, char, &str, &str); 4] = [
    (
        ProjectionMode::PcScreenOnly,
        '\u{E7F4}',
        "PC Screen Only",
        "Use primary display only",
    ),
    (
        ProjectionMode::Duplicate,
        '\u{E7F8}',
        "Duplicate",
        "Mirror same image on all displays",
    ),
    (
        ProjectionMode::Extend,
        '\u{E7F7}',
        "Extend",
        "Expand desktop across all monitors",
    ),
    (
        ProjectionMode::SecondScreenOnly,
        '\u{E7F3}',
        "Second Screen Only",
        "Use external display only",
    ),
];

struct ProjectionState {
    hwnd: HWND,
    d2d: D2dContext,
    header_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    sub_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    visible: bool,
    selected_idx: usize,
}

thread_local! {
    static PROJ_STATE: RefCell<Option<ProjectionState>> = const { RefCell::new(None) };
}

/// Fluent glass `Win + P` Display Projection overlay replacing stock Windows `DisplaySwitch`.
pub struct ProjectionSurface;

impl ProjectionSurface {
    pub fn init(d2d: D2dContext, state: &ShellState) -> windows::core::Result<Self> {
        let header_fmt = d2d.create_text_format_weighted(14.0, true)?;
        let title_fmt = d2d.create_text_format_weighted(13.0, true)?;
        let sub_fmt = d2d.create_text_format_weighted(11.0, false)?;
        let icon_fmt = d2d.create_icon_format(18.0)?;
        d2d.set_single_line_ellipsis(&title_fmt);
        d2d.set_single_line_ellipsis(&sub_fmt);
        unsafe {
            let _ = header_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = header_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = title_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = sub_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = sub_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(projection_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Projection"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Projection"),
                w!("HazelDeck Project"),
                WS_POPUP,
                0,
                0,
                PROJ_W_DIP,
                PROJ_H_DIP,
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

        PROJ_STATE.with(|cell| {
            *cell.borrow_mut() = Some(ProjectionState {
                hwnd,
                d2d,
                header_fmt,
                title_fmt,
                sub_fmt,
                icon_fmt,
                target: None,
                dpi: 96,
                width_px: PROJ_W_DIP as u32,
                height_px: PROJ_H_DIP as u32,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                visible: false,
                selected_idx: 2, // Extend default
            });
        });

        Ok(Self)
    }

    /// Shows the Projection overlay or cycles to the next mode if already visible (just like Win+P).
    pub fn toggle_or_step(&self, state: &ShellState) {
        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        let w_px = dip_to_px(PROJ_W_DIP, mon.dpi).max(1);
        let h_px = dip_to_px(PROJ_H_DIP, mon.dpi).max(1);
        let left = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
        let top = mon.work_area.top + (mon.work_area.height() - h_px) / 2;

        let show_hwnd = PROJ_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;

            if st.visible {
                st.selected_idx = (st.selected_idx + 1) % MODES.len();
            } else {
                st.visible = true;
                st.selected_idx = if state.monitors.len() > 1 { 2 } else { 0 };
            }

            let size_changed =
                st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
            st.dpi = mon.dpi;
            st.width_px = w_px as u32;
            st.height_px = h_px as u32;
            st.tokens = state.tokens;
            st.backdrop = state.config.general.backdrop;
            let eff_backdrop = match st.backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, eff_backdrop);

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
            Some(st.hwnd)
        });

        if let Some(hwnd) = show_hwnd {
            unsafe {
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, left, top, w_px, h_px, SWP_SHOWWINDOW);
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetFocus(hwnd);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn reset_gpu_target(&self) {
        PROJ_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().as_mut() {
                st.target = None;
            }
        });
    }

    pub fn hide() {
        let hwnd_opt = PROJ_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hwnd_opt {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for ProjectionSurface {
    fn drop(&mut self) {
        PROJ_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

pub fn apply_projection_mode(mode: ProjectionMode) {
    let flag = match mode {
        ProjectionMode::PcScreenOnly => SDC_TOPOLOGY_INTERNAL,
        ProjectionMode::Duplicate => SDC_TOPOLOGY_CLONE,
        ProjectionMode::Extend => SDC_TOPOLOGY_EXTEND,
        ProjectionMode::SecondScreenOnly => SDC_TOPOLOGY_EXTERNAL,
    };
    let rc = unsafe { SetDisplayConfig(None, None, SDC_APPLY | flag) };
    if rc == 0 {
        info!(?mode, "applied display projection topology via SetDisplayConfig");
    } else {
        warn!(?mode, win32_err = rc, "SetDisplayConfig failed");
    }
}

unsafe extern "system" fn projection_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                ProjectionSurface::hide();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                ProjectionSurface::hide();
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let mode = PROJ_STATE.with(|cell| {
                    cell.borrow()
                        .as_ref()
                        .map(|st| MODES[st.selected_idx].0)
                });
                ProjectionSurface::hide();
                if let Some(m) = mode {
                    apply_projection_mode(m);
                }
                return LRESULT(0);
            }
            if vk == VK_DOWN.0 || vk == VK_UP.0 {
                PROJ_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if vk == VK_DOWN.0 {
                            st.selected_idx = (st.selected_idx + 1) % MODES.len();
                        } else {
                            st.selected_idx = if st.selected_idx == 0 {
                                MODES.len() - 1
                            } else {
                                st.selected_idx - 1
                            };
                        }
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            PROJ_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                    if y_dip >= HEADER_H_DIP {
                        let idx = ((y_dip - HEADER_H_DIP) / ROW_H_DIP) as usize;
                        if idx < MODES.len() && idx != st.selected_idx {
                            st.selected_idx = idx;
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
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let chosen = PROJ_STATE.with(|cell| {
                let borrow = cell.borrow();
                let st = borrow.as_ref()?;
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                if y_dip >= HEADER_H_DIP {
                    let idx = ((y_dip - HEADER_H_DIP) / ROW_H_DIP) as usize;
                    return MODES.get(idx).map(|m| m.0);
                }
                None
            });
            if let Some(m) = chosen {
                ProjectionSurface::hide();
                apply_projection_mode(m);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_projection(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_projection(hwnd: HWND) {
    PROJ_STATE.with(|cell| {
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

        let w = PROJ_W_DIP as f32;
        let h = PROJ_H_DIP as f32;
        let tokens = st.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(tokens.backdrop_clear_color(st.backdrop))));
            paint_glass_frame(rt, w, h, 14.0, tokens);

            let tp = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None).ok();
            let ts = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None).ok();
            let accent = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None).ok();
            let divider = rt.CreateSolidColorBrush(&to_d2d_color(tokens.divider), None).ok();

            if let Some(pb) = tp.as_ref() {
                let hdr: Vec<u16> = "Project Display".encode_utf16().collect();
                rt.DrawText(
                    &hdr,
                    &st.header_fmt,
                    &D2D_RECT_F {
                        left: PAD_X_DIP + 4.0,
                        top: 6.0,
                        right: w - PAD_X_DIP,
                        bottom: HEADER_H_DIP,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            for (idx, (_, glyph, title, sub)) in MODES.iter().enumerate() {
                let top = HEADER_H_DIP + (idx as f32) * ROW_H_DIP;
                let rect = D2D_RECT_F {
                    left: PAD_X_DIP,
                    top: top + 3.0,
                    right: w - PAD_X_DIP,
                    bottom: top + ROW_H_DIP - 5.0,
                };
                let selected = idx == st.selected_idx;
                paint_elevated_card(
                    rt,
                    rect,
                    RADIUS_CARD,
                    if selected {
                        tokens.accent_soft
                    } else {
                        tokens.card_bg
                    },
                    if selected {
                        tokens.accent.with_alpha(0.55)
                    } else {
                        tokens.card_border
                    },
                    tokens,
                );
                if selected {
                    if let Some(ab) = accent.as_ref() {
                        let bar = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.left + 4.0,
                                top: rect.top + 12.0,
                                right: rect.left + 7.0,
                                bottom: rect.bottom - 12.0,
                            },
                            radiusX: 1.5,
                            radiusY: 1.5,
                        };
                        rt.FillRoundedRectangle(&bar, ab);
                    }
                }
                let badge_sz = 34.0;
                let badge_l = rect.left + 14.0;
                let badge_t = (rect.top + rect.bottom - badge_sz) * 0.5;
                let badge_rect = D2D_RECT_F {
                    left: badge_l,
                    top: badge_t,
                    right: badge_l + badge_sz,
                    bottom: badge_t + badge_sz,
                };
                paint_icon_badge(
                    rt,
                    badge_rect,
                    8.5,
                    *glyph,
                    &st.icon_fmt,
                    if selected {
                        tokens.accent
                    } else {
                        tokens.card_bg_elevated
                    },
                    Some(if selected {
                        tokens.accent
                    } else {
                        tokens.card_border
                    }),
                    if selected {
                        tokens.accent_fg
                    } else {
                        tokens.text_primary
                    },
                );
                if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                    let t_u16: Vec<u16> = title.encode_utf16().collect();
                    let s_u16: Vec<u16> = sub.encode_utf16().collect();
                    rt.DrawText(
                        &t_u16,
                        &st.title_fmt,
                        &D2D_RECT_F {
                            left: badge_rect.right + 12.0,
                            top: rect.top + 6.0,
                            right: rect.right - 12.0,
                            bottom: rect.top + 26.0,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    rt.DrawText(
                        &s_u16,
                        &st.sub_fmt,
                        &D2D_RECT_F {
                            left: badge_rect.right + 12.0,
                            top: rect.top + 25.0,
                            right: rect.right - 12.0,
                            bottom: rect.bottom - 4.0,
                        },
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Subtle keyboard hint footer
            let footer_y = HEADER_H_DIP + (MODES.len() as f32) * ROW_H_DIP + 4.0;
            if let Some(dv) = divider.as_ref() {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: PAD_X_DIP,
                        y: footer_y,
                    },
                    D2D_POINT_2F {
                        x: w - PAD_X_DIP,
                        y: footer_y,
                    },
                    dv,
                    1.0,
                    None,
                );
            }
            if let Some(sb) = ts.as_ref() {
                let hint: Vec<u16> = "↑↓ Select   ·   ↵ Apply   ·   Esc Close"
                    .encode_utf16()
                    .collect();
                rt.DrawText(
                    &hint,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: PAD_X_DIP + 4.0,
                        top: footer_y + 2.0,
                        right: w - PAD_X_DIP,
                        bottom: h - 4.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Projection D2D target lost; recreating immediately");
                    st.target = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}
