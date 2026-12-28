use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

use tracing::{debug, warn};
use windows::Win32::Foundation::{COLORREF, D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
    DWRITE_TEXT_ALIGNMENT_TRAILING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GWL_EXSTYLE, GetWindowLongW,
    HWND_TOPMOST, IsWindowVisible, KillTimer, LWA_ALPHA, RegisterClassW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetTimer, SetWindowPos, ShowWindow,
    ShowWindowAsync, WM_DPICHANGED, WM_ERASEBKGND, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::config::{BackdropMode, HudPosition};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, MonitorRect, resolve_active_monitor};
use crate::state::ShellState;

use super::anim::{AnimClock, Spring};
use super::d2d::{D2dContext, to_d2d_color};
use super::icons_vec::{draw_brightness_icon, draw_volume_icon};
use super::theme::{
    FluentTokens, apply_dwm_surface_style, paint_ambient_glow, paint_badge_pill, paint_glass_frame,
};

const HUD_WIDTH_DIP: i32 = 268;
const HUD_HEIGHT_DIP: i32 = 62;
const HUD_BOTTOM_MARGIN_DIP: i32 = 64;
const HUD_TOP_MARGIN_DIP: i32 = 48;
const HUD_RIGHT_MARGIN_DIP: i32 = 20;
const HUD_TIMER_ID: usize = 1;
const HUD_ANIM_TIMER_ID: usize = 2;
const HUD_OSD_SUPPRESS_TIMER_ID: usize = 3;

static SUPPRESS_WINDOWS_OSD: AtomicBool = AtomicBool::new(true);

pub fn set_suppress_windows_osd(suppress: bool) {
    SUPPRESS_WINDOWS_OSD.store(suppress, Ordering::Release);
}

pub fn should_suppress_windows_osd() -> bool {
    SUPPRESS_WINDOWS_OSD.load(Ordering::Acquire)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HudKind {
    Volume { level: f32, muted: bool },
    Brightness { level: u8 },
}

struct HudRenderState {
    kind: HudKind,
    tokens: FluentTokens,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    target: Option<ID2D1HwndRenderTarget>,
    label_fmt: IDWriteTextFormat,
    value_fmt: IDWriteTextFormat,
    level_spring: Spring,
    anim_clock: AnimClock,
    anim_running: bool,
    visible: bool,
}

thread_local! {
    static HUD_DRAW: RefCell<Option<(HWND, HudRenderState)>> = const { RefCell::new(None) };
    static HUD_D2D: RefCell<Option<D2dContext>> = const { RefCell::new(None) };
}

/// Click-through, focus-safe Fluent Volume & Brightness HUD surface.
pub struct HudSurface {
    hwnd: HWND,
    last_backdrop: BackdropMode,
    last_dark: bool,
}

impl HudSurface {
    pub fn create(d2d: D2dContext, state: &ShellState) -> windows::core::Result<Self> {
        let label_fmt = d2d.create_text_format(13.0)?;
        let value_fmt = d2d.create_text_format(13.0)?;
        unsafe {
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = value_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_TRAILING);
            let _ = value_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        HUD_D2D.with(|cell| {
            *cell.borrow_mut() = Some(d2d);
        });

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let class_name = w!("HazelDeck_HUD");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(hud_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let mut ex_style = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        if state.config.hud.click_through {
            ex_style |= WS_EX_TRANSPARENT;
        }

        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class_name,
                w!("HazelDeck HUD"),
                WS_POPUP,
                0,
                0,
                HUD_WIDTH_DIP,
                HUD_HEIGHT_DIP,
                HWND::default(),
                None,
                hinstance,
                None,
            )?
        };

        unsafe {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 244, LWA_ALPHA);
        }
        apply_dwm_surface_style(hwnd, state.tokens.is_dark, state.config.general.backdrop);

        HUD_DRAW.with(|cell| {
            *cell.borrow_mut() = Some((
                hwnd,
                HudRenderState {
                    kind: HudKind::Volume {
                        level: state.audio.level,
                        muted: state.audio.muted,
                    },
                    tokens: state.tokens,
                    dpi: 96,
                    width_px: HUD_WIDTH_DIP as u32,
                    height_px: HUD_HEIGHT_DIP as u32,
                    target: None,
                    label_fmt,
                    value_fmt,
                    level_spring: Spring::snappy(state.audio.level.clamp(0.0, 1.0)),
                    anim_clock: AnimClock::new(),
                    anim_running: false,
                    visible: false,
                },
            ));
        });

        Ok(Self {
            hwnd,
            last_backdrop: state.config.general.backdrop,
            last_dark: state.tokens.is_dark,
        })
    }

    pub fn sync_theme(&mut self, state: &ShellState) {
        set_suppress_windows_osd(state.config.hud.enabled);
        if self.last_dark != state.tokens.is_dark
            || self.last_backdrop != state.config.general.backdrop
        {
            self.last_dark = state.tokens.is_dark;
            self.last_backdrop = state.config.general.backdrop;
            apply_dwm_surface_style(self.hwnd, self.last_dark, self.last_backdrop);
        }
        HUD_DRAW.with(|cell| {
            if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                draw.tokens = state.tokens;
            }
        });
    }

    pub fn show(&mut self, kind: HudKind, state: &ShellState) {
        if !state.config.hud.enabled {
            return;
        }

        let Some(monitor) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            return;
        };

        if state.config.hud.suppress_in_fullscreen && state.is_monitor_fullscreen(monitor) {
            debug!(monitor = %monitor.id, "HUD suppressed by fullscreen_bypass");
            return;
        }

        self.sync_theme(state);

        let dock_clearance_dip = if state.config.monitors.default_dock
            != crate::config::SurfacePlacement::None
            && !state.config.dock.auto_hide
        {
            (state.config.monitors.dock_height_dip as i32) + 38
        } else {
            HUD_BOTTOM_MARGIN_DIP
        };
        let rect = compute_hud_rect(monitor, state.config.hud.position, dock_clearance_dip);
        let w_px = rect.width().max(1) as u32;
        let h_px = rect.height().max(1) as u32;

        let target_pct = match kind {
            HudKind::Volume { level, .. } => level.clamp(0.0, 1.0),
            HudKind::Brightness { level } => (level.min(100) as f32) / 100.0,
        };

        let start_anim = HUD_DRAW.with(|cell| {
            if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                let was_visible = draw.visible;
                let kind_switched = std::mem::discriminant(&draw.kind) != std::mem::discriminant(&kind);
                draw.kind = kind;
                draw.tokens = state.tokens;
                draw.visible = true;
                if !was_visible || kind_switched {
                    draw.level_spring.snap(target_pct);
                } else {
                    draw.level_spring.set_target(target_pct);
                }
                if draw.dpi != monitor.dpi || draw.width_px != w_px || draw.height_px != h_px {
                    draw.dpi = monitor.dpi;
                    draw.width_px = w_px;
                    draw.height_px = h_px;
                    if let Some(rt) = draw.target.as_ref() {
                        unsafe {
                            rt.SetDpi(monitor.dpi as f32, monitor.dpi as f32);
                            let _ = rt.Resize(&D2D_SIZE_U {
                                width: w_px,
                                height: h_px,
                            });
                        }
                    }
                }
                let need = !draw.level_spring.is_settled() && !draw.anim_running;
                if need {
                    draw.anim_running = true;
                    draw.anim_clock.reset();
                }
                need
            } else {
                false
            }
        });

        // Hide Windows' stock Brightness/Volume OSD host (Windows 10 NativeHWNDHost and
        // Windows 11 XamlExplorerHostIslandWindow) immediately and while our HUD is visible.
        suppress_stock_windows_osd();

        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                rect.left,
                rect.top,
                rect.width(),
                rect.height(),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            if start_anim {
                let _ = SetTimer(self.hwnd, HUD_ANIM_TIMER_ID, 16, None);
            }
            let _ = SetTimer(self.hwnd, HUD_OSD_SUPPRESS_TIMER_ID, 20, None);
            let _ = InvalidateRect(self.hwnd, None, false);
            let _ = SetTimer(self.hwnd, HUD_TIMER_ID, state.config.hud.timeout_ms, None);
        }
    }

    pub fn reset_gpu_target(&self) {
        HUD_DRAW.with(|cell| {
            if let Some(draw) = cell.borrow_mut().as_mut() {
                draw.1.target = None;
            }
        });
    }

    pub fn hide(&self) {
        HUD_DRAW.with(|cell| {
            if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                draw.visible = false;
                draw.anim_running = false;
            }
        });
        unsafe {
            let _ = KillTimer(self.hwnd, HUD_TIMER_ID);
            let _ = KillTimer(self.hwnd, HUD_ANIM_TIMER_ID);
            let _ = KillTimer(self.hwnd, HUD_OSD_SUPPRESS_TIMER_ID);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }
}

/// Finds and hides Windows' stock Brightness/Volume OSD window on demand while HazelDeck's
/// HUD is visible (zero idle background polling):
/// - Windows 10 / 11 21H2: `NativeHWNDHost` containing `DirectUIHWND`
/// - Windows 11 22H2–24H2+: `XamlExplorerHostIslandWindow` with `WS_EX_NOACTIVATE`
///   (HardwareConfirmator OSD never activates/steals focus, distinguishing it from Task View,
///   Alt+Tab, and Snap Layouts) using cross-process `ShowWindowAsync` + `SWP_HIDEWINDOW`.
fn suppress_stock_windows_osd() {
    unsafe {
        // 1. Legacy Windows 10 / early Windows 11 OSD
        let mut prev = HWND::default();
        while let Ok(host) = FindWindowExW(HWND::default(), prev, w!("NativeHWNDHost"), None) {
            if host.0.is_null() {
                break;
            }
            if IsWindowVisible(host).as_bool() {
                let has_dui = FindWindowExW(host, HWND::default(), w!("DirectUIHWND"), None)
                    .map(|c| !c.0.is_null())
                    .unwrap_or(false);
                if has_dui {
                    let _ = ShowWindowAsync(host, SW_HIDE);
                    let _ = SetWindowPos(
                        host,
                        HWND::default(),
                        -32000,
                        -32000,
                        0,
                        0,
                        SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
            }
            prev = host;
        }

        // 2. Modern Windows 11 (22H2/23H2/24H2+) XAML Island Hardware OSD
        let mut prev_xaml = HWND::default();
        while let Ok(host) =
            FindWindowExW(HWND::default(), prev_xaml, w!("XamlExplorerHostIslandWindow"), None)
        {
            if host.0.is_null() {
                break;
            }
            if IsWindowVisible(host).as_bool() {
                let ex_style = GetWindowLongW(host, GWL_EXSTYLE) as u32;
                let is_non_activating = (ex_style & WS_EX_NOACTIVATE.0) != 0;
                if is_non_activating {
                    let _ = ShowWindowAsync(host, SW_HIDE);
                    let _ = SetWindowPos(
                        host,
                        HWND::default(),
                        -32000,
                        -32000,
                        0,
                        0,
                        SWP_HIDEWINDOW | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
                    );
                }
            }
            prev_xaml = host;
        }
    }
}

impl Drop for HudSurface {
    fn drop(&mut self) {
        self.hide();
        HUD_DRAW.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
        HUD_D2D.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn compute_hud_rect(
    mon: &MonitorInfo,
    pos: HudPosition,
    bottom_clearance_dip: i32,
) -> MonitorRect {
    match pos {
        HudPosition::BottomCenter => {
            let margin = bottom_clearance_dip.max(HUD_BOTTOM_MARGIN_DIP);
            mon.centered_bottom_overlay_rect(HUD_WIDTH_DIP, HUD_HEIGHT_DIP, margin)
        }
        HudPosition::TopRight => {
            let w = dip_to_px(HUD_WIDTH_DIP, mon.dpi);
            let h = dip_to_px(HUD_HEIGHT_DIP, mon.dpi);
            let right = mon.work_area.right - dip_to_px(HUD_RIGHT_MARGIN_DIP, mon.dpi);
            let top = mon.work_area.top + dip_to_px(HUD_TOP_MARGIN_DIP, mon.dpi);
            MonitorRect {
                left: right - w,
                top,
                right,
                bottom: top + h,
            }
        }
    }
}

unsafe extern "system" fn hud_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            if wparam.0 == HUD_TIMER_ID {
                HUD_DRAW.with(|cell| {
                    if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                        draw.visible = false;
                        draw.anim_running = false;
                    }
                });
                unsafe {
                    let _ = KillTimer(hwnd, HUD_TIMER_ID);
                    let _ = KillTimer(hwnd, HUD_ANIM_TIMER_ID);
                    let _ = KillTimer(hwnd, HUD_OSD_SUPPRESS_TIMER_ID);
                    let _ = ShowWindow(hwnd, SW_HIDE);
                }
            } else if wparam.0 == HUD_OSD_SUPPRESS_TIMER_ID {
                suppress_stock_windows_osd();
            } else if wparam.0 == HUD_ANIM_TIMER_ID {
                let keep = HUD_DRAW.with(|cell| {
                    if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                        if !draw.visible {
                            draw.anim_running = false;
                            return false;
                        }
                        let dt = draw.anim_clock.tick_dt();
                        let moving = draw.level_spring.step(dt);
                        if !moving {
                            draw.anim_running = false;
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
                        let _ = KillTimer(hwnd, HUD_ANIM_TIMER_ID);
                    }
                }
            }
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            HUD_DRAW.with(|cell| {
                if let Some((_, draw)) = cell.borrow_mut().as_mut() {
                    draw.dpi = new_dpi;
                    if let Some(rt) = draw.target.as_ref() {
                        unsafe {
                            rt.SetDpi(new_dpi as f32, new_dpi as f32);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_hud(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_hud(hwnd: HWND) {
    HUD_DRAW.with(|draw_cell| {
        let mut draw_borrow = draw_cell.borrow_mut();
        let Some((_, draw)) = draw_borrow.as_mut() else {
            return;
        };

        if draw.target.is_none() {
            let created = HUD_D2D.with(|d2d_cell| {
                d2d_cell.borrow().as_ref().and_then(|ctx| {
                    ctx.create_hwnd_target(hwnd, draw.width_px, draw.height_px, draw.dpi)
                        .ok()
                })
            });
            draw.target = created;
        }

        let Some(rt) = draw.target.as_ref() else {
            return;
        };

        let w = HUD_WIDTH_DIP as f32;
        let h = HUD_HEIGHT_DIP as f32;
        let tokens = draw.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(tokens.glass_tint)));
            paint_glass_frame(rt, w, h, tokens.corner_radius_dip, tokens);
            paint_ambient_glow(rt, w, h, 31.0, h * 0.5, tokens.accent, 0.24, tokens.is_dark);

            let (label, value_text, dimmed) = match draw.kind {
                HudKind::Volume { level, muted } => {
                    let p = (level * 100.0).round().clamp(0.0, 100.0) as u8;
                    if muted {
                        ("Muted", format!("{p}%"), true)
                    } else {
                        ("Volume", format!("{p}%"), false)
                    }
                }
                HudKind::Brightness { level } => {
                    let p = level.min(100);
                    ("Brightness", format!("{p}%"), false)
                }
            };
            let pct = draw.level_spring.value.clamp(0.0, 1.0);

            // Left circular/squircle tinted icon badge
            let badge_l = 13.0;
            let badge_sz = 36.0;
            let badge_t = (h - badge_sz) * 0.5;
            let badge_rect = D2D_RECT_F {
                left: badge_l,
                top: badge_t,
                right: badge_l + badge_sz,
                bottom: badge_t + badge_sz,
            };
            paint_badge_pill(
                rt,
                badge_rect,
                10.0,
                if dimmed {
                    tokens.card_bg
                } else {
                    tokens.accent_soft
                },
                Some(if dimmed {
                    tokens.card_border
                } else {
                    tokens.accent.with_alpha(0.35)
                }),
            );

            let icon_color = if dimmed {
                tokens.text_secondary
            } else {
                tokens.accent
            };
            if let Ok(icon_brush) = rt.CreateSolidColorBrush(&to_d2d_color(icon_color), None) {
                let icx = badge_l + badge_sz * 0.5;
                let icy = h * 0.5;
                match draw.kind {
                    HudKind::Volume { level, muted } => {
                        draw_volume_icon(rt, &icon_brush, icx, icy, 16.0, level, muted);
                    }
                    HudKind::Brightness { .. } => {
                        draw_brightness_icon(rt, &icon_brush, icx, icy, 16.0);
                    }
                }
            }

            let content_left = badge_l + badge_sz + 12.0;
            let content_right = w - 16.0;
            if let (Ok(text_brush), Ok(sub_brush)) = (
                rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None),
                rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None),
            ) {
                let label_w: Vec<u16> = label.encode_utf16().collect();
                let value_w: Vec<u16> = value_text.encode_utf16().collect();
                let header_rect = D2D_RECT_F {
                    left: content_left,
                    top: 11.0,
                    right: content_right,
                    bottom: 31.0,
                };
                rt.DrawText(
                    &label_w,
                    &draw.label_fmt,
                    &header_rect,
                    &text_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
                rt.DrawText(
                    &value_w,
                    &draw.value_fmt,
                    &header_rect,
                    &sub_brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Modern thick capsule progress bar with spring-animated fill
            let bar_left = content_left;
            let bar_right = content_right;
            let bar_top = 39.0;
            let bar_bottom = 47.0;
            let bar_radius = 4.0;

            if let Ok(track_brush) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.track_bg), None) {
                let track = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_left,
                        top: bar_top,
                        right: bar_right,
                        bottom: bar_bottom,
                    },
                    radiusX: bar_radius,
                    radiusY: bar_radius,
                };
                rt.FillRoundedRectangle(&track, &track_brush);
                if let Ok(bd) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.card_border), None) {
                    rt.DrawRoundedRectangle(&track, &bd, 0.7, None);
                }
            }

            let fill_color = if dimmed {
                tokens.text_secondary
            } else {
                tokens.accent
            };
            let fill_width = (bar_right - bar_left) * pct;
            if fill_width > 1.0 {
                if let Ok(fill_brush) = rt.CreateSolidColorBrush(&to_d2d_color(fill_color), None) {
                    let fill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_left,
                            top: bar_top,
                            right: (bar_left + fill_width).max(bar_left + 8.0).min(bar_right),
                            bottom: bar_bottom,
                        },
                        radiusX: bar_radius,
                        radiusY: bar_radius,
                    };
                    rt.FillRoundedRectangle(&fill, &fill_brush);
                }
            }

            let _ = D2D_POINT_2F::default();
            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("D2D render target lost (device reset); recreating immediately");
                    draw.target = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}
