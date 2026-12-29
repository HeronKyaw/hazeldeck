use std::cell::RefCell;

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, IDC_ARROW, IDC_HAND, LoadCursorW,
    RegisterClassW, SW_SHOW, SetCursor, SetForegroundWindow, ShowWindow, WM_CLOSE, WM_DESTROY,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WM_SETCURSOR, WNDCLASSW,
    WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, Config, TaskbarMode};
use crate::ipc::{EventBus, ShellEvent, UiAction};
use crate::platform::dpi::{dip_to_px, px_to_dip};
use crate::state::ShellState;

use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::theme::{
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_CONTROL, RADIUS_WINDOW, apply_dwm_surface_style,
    paint_ambient_glow, paint_glass_frame,
};

const CARD_W_DIP: i32 = 520;
const CARD_H_DIP: i32 = 432;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Hit {
    ToggleAutostart,
    ToggleHideTaskbar,
    GetStarted,
    OpenSettings,
    Close,
}

struct OnboardingState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    config: Config,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    dpi: u32,
    width_dip: f32,
    height_dip: f32,
    target: Option<ID2D1HwndRenderTarget>,
    hero_fmt: IDWriteTextFormat,
    title_fmt: IDWriteTextFormat,
    body_fmt: IDWriteTextFormat,
    center_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    hits: Vec<(D2D_RECT_F, Hit)>,
    hovered: Option<Hit>,
}

thread_local! {
    static ONBOARDING: RefCell<Option<OnboardingState>> = const { RefCell::new(None) };
}

pub fn open_onboarding(d2d: D2dContext, bus: EventBus, state: &ShellState) {
    close_onboarding();

    let Some(mon) = state
        .monitors
        .iter()
        .find(|m| m.is_primary)
        .or_else(|| state.monitors.first())
    else {
        return;
    };

    let dpi = mon.dpi.max(96);
    let w_px = dip_to_px(CARD_W_DIP, dpi);
    let h_px = dip_to_px(CARD_H_DIP, dpi);
    let x_px = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
    let y_px = mon.work_area.top + (mon.work_area.height() - h_px) / 2;

    let class_name = w!("HazelDeckOnboardingClass");
    let hinstance = unsafe { GetModuleHandleW(None).unwrap_or_default() };
    let wc = WNDCLASSW {
        lpfnWndProc: Some(onboarding_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassW(&wc);
    }

    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_TOPMOST,
            class_name,
            w!("Welcome to HazelDeck"),
            WS_POPUP,
            x_px,
            y_px,
            w_px,
            h_px,
            None,
            None,
            hinstance,
            None,
        )
    } {
        Ok(h) => h,
        Err(_) => return,
    };

    let backdrop = state.config.general.backdrop;
    apply_dwm_surface_style(hwnd, state.tokens.is_dark, backdrop);

    let Ok(hero_fmt) = d2d.create_text_format(20.0) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    let Ok(title_fmt) = d2d.create_text_format(13.0) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    let Ok(body_fmt) = d2d.create_text_format_weighted(12.0, false) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    let Ok(center_fmt) = d2d.create_text_format(12.5) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    let Ok(icon_fmt) = d2d.create_icon_format(13.0) else {
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return;
    };
    unsafe {
        let _ = hero_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = title_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = body_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = center_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = center_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = icon_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = icon_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }

    let target = d2d
        .create_hwnd_target(hwnd, w_px as u32, h_px as u32, dpi)
        .ok();

    ONBOARDING.with(|cell| {
        *cell.borrow_mut() = Some(OnboardingState {
            hwnd,
            d2d,
            bus,
            config: state.config.clone(),
            tokens: state.tokens,
            backdrop,
            dpi,
            width_dip: CARD_W_DIP as f32,
            height_dip: CARD_H_DIP as f32,
            target,
            hero_fmt,
            title_fmt,
            body_fmt,
            center_fmt,
            icon_fmt,
            hits: Vec::new(),
            hovered: None,
        });
    });

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = InvalidateRect(hwnd, None, false);
    }
}

pub fn close_onboarding() {
    let hwnd = ONBOARDING.with(|cell| cell.borrow_mut().take().map(|s| s.hwnd));
    if let Some(h) = hwnd {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn rect_has(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn paint_onboarding(hwnd: HWND) {
    ONBOARDING.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };
        if st.target.is_none() {
            let w_px = dip_to_px(CARD_W_DIP, st.dpi) as u32;
            let h_px = dip_to_px(CARD_H_DIP, st.dpi) as u32;
            st.target = st.d2d.create_hwnd_target(hwnd, w_px, h_px, st.dpi).ok();
        }
        let Some(rt) = st.target.clone() else {
            return;
        };

        st.hits.clear();
        let w = st.width_dip;
        let h = st.height_dip;
        let pad = 22.0;
        let tokens = st.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(tokens.backdrop_clear_color(st.backdrop))));
            paint_glass_frame(&rt, w, h, RADIUS_WINDOW, tokens);
            paint_ambient_glow(&rt, w, h, 80.0, 48.0, tokens.accent, 0.22, tokens.is_dark);

            let tp = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None).ok();
            let ts = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None).ok();
            let card = rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_bg), None).ok();
            let border = rt.CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None).ok();
            let accent = rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None).ok();
            let accent_soft = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent.with_alpha(0.16)), None)
                .ok();
            let hover = rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_bg_elevated), None).ok();
            let white = rt
                .CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFFFFFFFF)), None)
                .ok();

            // Close button
            let close_r = D2D_RECT_F {
                left: w - 42.0,
                top: 14.0,
                right: w - 14.0,
                bottom: 42.0,
            };
            st.hits.push((close_r, Hit::Close));
            if st.hovered == Some(Hit::Close) {
                if let Some(hb) = hover.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: close_r,
                            radiusX: 7.0,
                            radiusY: 7.0,
                        },
                        hb,
                    );
                }
            }
            if let Some(b) = ts.as_ref() {
                draw_fluent_glyph(&rt, &st.icon_fmt, b, '\u{E711}', close_r);
            }

            // Header
            if let Some(b) = tp.as_ref() {
                let hdr: Vec<u16> = "Welcome to HazelDeck".encode_utf16().collect();
                rt.DrawText(
                    &hdr,
                    &st.hero_fmt,
                    &D2D_RECT_F {
                        left: pad,
                        top: 18.0,
                        right: w - 50.0,
                        bottom: 48.0,
                    },
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if let Some(b) = ts.as_ref() {
                let sub: Vec<u16> = format!(
                    "v{} · Native Windows 11 desktop shell with zero WebView overhead",
                    env!("CARGO_PKG_VERSION")
                )
                .encode_utf16()
                .collect();
                rt.DrawText(
                    &sub,
                    &st.body_fmt,
                    &D2D_RECT_F {
                        left: pad,
                        top: 46.0,
                        right: w - pad,
                        bottom: 68.0,
                    },
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Shortcuts card
            let sc_top = 78.0;
            let sc_bot = 250.0;
            let sc_rect = D2D_RECT_F {
                left: pad,
                top: sc_top,
                right: w - pad,
                bottom: sc_bot,
            };
            if let Some(cb) = card.as_ref() {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sc_rect,
                        radiusX: RADIUS_CARD,
                        radiusY: RADIUS_CARD,
                    },
                    cb,
                );
            }
            if let Some(bd) = border.as_ref() {
                rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: sc_rect,
                        radiusX: RADIUS_CARD,
                        radiusY: RADIUS_CARD,
                    },
                    bd,
                    1.0,
                    None,
                );
            }

            let shortcuts = [
                ("Alt + Space", "Spotlight Search (apps, files, math, todo ...)"),
                ("Win + Shift + 4 / 5", "Screenshot, Quick Markup & MP4 Recording"),
                ("Ctrl + Alt + Arrows / C", "Snap active window left, right, max, or center"),
                ("Ctrl + Alt + Shift + R", "Emergency Recovery — restore Windows taskbar"),
            ];
            for (i, (keys, desc)) in shortcuts.iter().enumerate() {
                let ry = sc_top + 12.0 + i as f32 * 39.0;
                let pill_r = D2D_RECT_F {
                    left: pad + 12.0,
                    top: ry,
                    right: pad + 178.0,
                    bottom: ry + 28.0,
                };
                if let Some(ab) = accent_soft.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: pill_r,
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        ab,
                    );
                }
                if let Some(fg) = accent.as_ref().or(tp.as_ref()) {
                    let kw: Vec<u16> = keys.encode_utf16().collect();
                    rt.DrawText(
                        &kw,
                        &st.center_fmt,
                        &pill_r,
                        fg,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                if let Some(b) = tp.as_ref() {
                    let dw: Vec<u16> = desc.encode_utf16().collect();
                    rt.DrawText(
                        &dw,
                        &st.body_fmt,
                        &D2D_RECT_F {
                            left: pad + 188.0,
                            top: ry,
                            right: w - pad - 10.0,
                            bottom: ry + 28.0,
                        },
                        b,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Quick toggles
            let hide_tb = st.config.taskbar.mode == TaskbarMode::HiddenWithAppbar;
            let toggles = [
                (
                    Hit::ToggleAutostart,
                    st.config.general.start_with_windows,
                    "Start HazelDeck automatically when signing in to Windows",
                ),
                (
                    Hit::ToggleHideTaskbar,
                    hide_tb,
                    "Hide stock Windows taskbar (AppBar mode; Ctrl+Alt+Shift+R restores)",
                ),
            ];
            for (i, (hit, checked, label)) in toggles.iter().enumerate() {
                let ty = sc_bot + 14.0 + i as f32 * 40.0;
                let row_r = D2D_RECT_F {
                    left: pad,
                    top: ty,
                    right: w - pad,
                    bottom: ty + 34.0,
                };
                st.hits.push((row_r, *hit));
                if st.hovered == Some(*hit) {
                    if let Some(hb) = hover.as_ref() {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: row_r,
                                radiusX: 8.0,
                                radiusY: 8.0,
                            },
                            hb,
                        );
                    }
                }
                let cb_r = D2D_RECT_F {
                    left: pad + 8.0,
                    top: ty + 8.0,
                    right: pad + 26.0,
                    bottom: ty + 26.0,
                };
                if *checked {
                    if let Some(ab) = accent.as_ref() {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: cb_r,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            ab,
                        );
                    }
                    if let Some(wb) = white.as_ref() {
                        draw_fluent_glyph(&rt, &st.icon_fmt, wb, '\u{E73E}', cb_r);
                    }
                } else if let Some(bd) = ts.as_ref() {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: cb_r,
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        bd,
                        1.4,
                        None,
                    );
                }
                if let Some(b) = tp.as_ref() {
                    let lw: Vec<u16> = label.encode_utf16().collect();
                    rt.DrawText(
                        &lw,
                        &st.title_fmt,
                        &D2D_RECT_F {
                            left: pad + 36.0,
                            top: ty,
                            right: w - pad - 8.0,
                            bottom: ty + 34.0,
                        },
                        b,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Divider + Footer buttons
            let div_y = h - 66.0;
            if let Some(bd) = border.as_ref() {
                rt.DrawLine(
                    D2D_POINT_2F { x: pad, y: div_y },
                    D2D_POINT_2F { x: w - pad, y: div_y },
                    bd,
                    1.0,
                    None,
                );
            }

            let btn_top = h - 52.0;
            let btn_bot = h - 18.0;
            let set_r = D2D_RECT_F {
                left: pad,
                top: btn_top,
                right: pad + 132.0,
                bottom: btn_bot,
            };
            st.hits.push((set_r, Hit::OpenSettings));
            if let Some(bg) = if st.hovered == Some(Hit::OpenSettings) {
                hover.as_ref()
            } else {
                card.as_ref()
            } {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: set_r,
                        radiusX: RADIUS_CONTROL,
                        radiusY: RADIUS_CONTROL,
                    },
                    bg,
                );
            }
            if let Some(b) = tp.as_ref() {
                let sw: Vec<u16> = "Open Settings".encode_utf16().collect();
                rt.DrawText(
                    &sw,
                    &st.center_fmt,
                    &set_r,
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            let go_r = D2D_RECT_F {
                left: w - pad - 140.0,
                top: btn_top,
                right: w - pad,
                bottom: btn_bot,
            };
            st.hits.push((go_r, Hit::GetStarted));
            if let Some(ab) = accent.as_ref() {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: go_r,
                        radiusX: RADIUS_CONTROL,
                        radiusY: RADIUS_CONTROL,
                    },
                    ab,
                );
            }
            if let Some(wb) = white.as_ref() {
                let gw: Vec<u16> = "Get Started".encode_utf16().collect();
                rt.DrawText(
                    &gw,
                    &st.center_fmt,
                    &go_r,
                    wb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    st.target = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

fn commit_and_close(open_settings_after: bool) {
    let payload = ONBOARDING.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let st = borrow.as_mut()?;
        st.config.general.onboarding_completed = true;
        Some((st.bus.clone(), Box::new(st.config.clone())))
    });
    close_onboarding();
    if let Some((bus, cfg)) = payload {
        bus.emit(ShellEvent::Ui(UiAction::SaveConfig(cfg)));
        if open_settings_after {
            bus.emit(ShellEvent::Ui(UiAction::OpenSettings));
        }
    }
}

unsafe extern "system" fn onboarding_wnd_proc(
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
            paint_onboarding(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            let hovering = ONBOARDING.with(|cell| cell.borrow().as_ref().and_then(|s| s.hovered).is_some());
            unsafe {
                let _ = SetCursor(
                    LoadCursorW(None, if hovering { IDC_HAND } else { IDC_ARROW }).unwrap_or_default(),
                );
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let repaint = ONBOARDING.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return false;
                };
                let x = px_to_dip(x_px, st.dpi);
                let y = px_to_dip(y_px, st.dpi);
                let next = st.hits.iter().find(|(r, _)| rect_has(*r, x, y)).map(|(_, h)| *h);
                if next != st.hovered {
                    st.hovered = next;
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
            let x_px = (lparam.0 & 0xFFFF) as i16 as i32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
            let hit = ONBOARDING.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let x = px_to_dip(x_px, st.dpi);
                let y = px_to_dip(y_px, st.dpi);
                let h = st.hits.iter().find(|(r, _)| rect_has(*r, x, y)).map(|(_, h)| *h)?;
                match h {
                    Hit::ToggleAutostart => {
                        st.config.general.start_with_windows = !st.config.general.start_with_windows;
                    }
                    Hit::ToggleHideTaskbar => {
                        if st.config.taskbar.mode == TaskbarMode::HiddenWithAppbar {
                            st.config.taskbar.mode = TaskbarMode::AutoHideDevGate;
                        } else {
                            st.config.taskbar.allow_permanent_hide = true;
                            st.config.taskbar.mode = TaskbarMode::HiddenWithAppbar;
                        }
                    }
                    _ => {}
                }
                Some(h)
            });
            match hit {
                Some(Hit::ToggleAutostart | Hit::ToggleHideTaskbar) => unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                },
                Some(Hit::GetStarted | Hit::Close) => commit_and_close(false),
                Some(Hit::OpenSettings) => commit_and_close(true),
                None => {}
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 || vk == VK_RETURN.0 {
                commit_and_close(false);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            commit_and_close(false);
            LRESULT(0)
        }
        WM_DESTROY => {
            ONBOARDING.with(|cell| {
                let _ = cell.borrow_mut().take();
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
