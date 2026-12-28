use std::cell::RefCell;
use std::collections::HashMap;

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
    DWRITE_TEXT_ALIGNMENT_CENTER, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, KillTimer,
    LoadCursorW, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SetTimer, SetWindowPos, ShowWindow, WM_ERASEBKGND, WM_LBUTTONDOWN, WM_PAINT, WM_TIMER,
    WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::config::BackdropMode;
use crate::ipc::IconData;
use crate::platform::dpi::dip_to_px;
use crate::platform::kbd_hook::reset_switcher_active;
use crate::platform::monitors::resolve_active_monitor;
use crate::platform::win_events::activate_window;
use crate::state::ShellState;
use crate::state::icons::dpi_to_bucket;

use super::anim::{AnimClock, Spring};
use super::d2d::{D2dContext, to_d2d_color};
use super::theme::{
    FluentTokens, apply_dwm_surface_style, paint_ambient_glow, paint_elevated_card,
    paint_glass_frame,
};
use super::topbar::pretty_app_name;

const SWITCHER_PAD_DIP: f32 = 16.0;
const SWITCHER_GAP_DIP: f32 = 12.0;
const SWITCHER_LABEL_H_DIP: f32 = 24.0;
const SWITCHER_ANIM_TIMER_ID: usize = 81;

#[derive(Clone)]
struct SwitcherItem {
    app_key: String,
    label: String,
    top_hwnd: isize,
    icon_bgra: Option<IconData>,
    rect_dip: (f32, f32, f32, f32),
}

struct SwitcherState {
    hwnd: HWND,
    d2d: D2dContext,
    monogram_fmt: IDWriteTextFormat,
    label_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    bitmaps: HashMap<String, ID2D1Bitmap>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    width_dip: f32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    visible: bool,
    items: Vec<SwitcherItem>,
    selected_idx: usize,
    sel_x: Spring,
    anim_clock: AnimClock,
    anim_running: bool,
}

thread_local! {
    static SWITCHER_STATE: RefCell<Option<SwitcherState>> = const { RefCell::new(None) };
}

/// Icon-only macOS-style app-grouped MRU `Alt+Tab` switcher.
pub struct SwitcherSurface;

impl SwitcherSurface {
    pub fn init(d2d: D2dContext, state: &ShellState) -> windows::core::Result<Self> {
        let monogram_fmt = d2d.create_text_format_weighted(20.0, true)?;
        let label_fmt = d2d.create_text_format_weighted(12.5, true)?;
        d2d.set_single_line_ellipsis(&label_fmt);
        unsafe {
            let _ = monogram_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = monogram_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = label_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
            let _ = label_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(switcher_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Switcher"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Switcher"),
                w!("HazelDeck Switcher"),
                WS_POPUP,
                0,
                0,
                100,
                100,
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

        SWITCHER_STATE.with(|cell| {
            *cell.borrow_mut() = Some(SwitcherState {
                hwnd,
                d2d,
                monogram_fmt,
                label_fmt,
                target: None,
                bitmaps: HashMap::new(),
                dpi: 96,
                width_px: 100,
                height_px: 100,
                width_dip: 100.0,
                height_dip: 100.0,
                tokens: state.tokens,
                backdrop: state.config.general.backdrop,
                visible: false,
                items: Vec::new(),
                selected_idx: 0,
                sel_x: Spring::snappy(SWITCHER_PAD_DIP),
                anim_clock: AnimClock::new(),
                anim_running: false,
            });
        });

        Ok(Self)
    }

    pub fn step(&self, reverse: bool, state: &ShellState) {
        if !state.config.switcher.enabled {
            reset_switcher_active();
            return;
        }

        let Some(mon) =
            resolve_active_monitor(&state.monitors, state.config.monitors.active_overlay_target)
        else {
            reset_switcher_active();
            return;
        };

        enum StepAction {
            None,
            Show {
                hwnd: HWND,
                left: i32,
                top: i32,
                w_px: i32,
                h_px: i32,
            },
            Repaint(HWND),
        }

        let action = SWITCHER_STATE.with(|cell| {
            let Ok(mut borrow) = cell.try_borrow_mut() else {
                return StepAction::None;
            };
            let Some(st) = borrow.as_mut() else {
                return StepAction::None;
            };

            if !st.visible {
                let icon_size = state.config.switcher.icon_size_dip as f32;
                let tile_size = icon_size + 16.0;
                let bucket = dpi_to_bucket(mon.dpi);
                let primary_bucket = dpi_to_bucket(
                    state
                        .monitors
                        .iter()
                        .find(|m| m.is_primary)
                        .map(|m| m.dpi)
                        .unwrap_or(96),
                );

                let mut items: Vec<SwitcherItem> = state
                    .mru
                    .groups()
                    .iter()
                    .filter_map(|g| {
                        let top_hwnd = *g.windows.first()?;
                        let icon_bgra = state
                            .icons
                            .get(&g.app_key, bucket)
                            .or_else(|| state.icons.get(&g.app_key, primary_bucket))
                            .cloned();
                        Some(SwitcherItem {
                            label: pretty_app_name(&g.app_key),
                            app_key: g.app_key.clone(),
                            top_hwnd,
                            icon_bgra,
                            rect_dip: (0.0, 0.0, 0.0, 0.0),
                        })
                    })
                    .collect();

                if items.is_empty() {
                    reset_switcher_active();
                    return StepAction::None;
                }

                let count = items.len();
                let w_dip = SWITCHER_PAD_DIP * 2.0
                    + (count as f32) * tile_size
                    + ((count.saturating_sub(1)) as f32) * SWITCHER_GAP_DIP;
                let h_dip = SWITCHER_PAD_DIP * 2.0 + tile_size + SWITCHER_LABEL_H_DIP;

                for (i, item) in items.iter_mut().enumerate() {
                    let l = SWITCHER_PAD_DIP + (i as f32) * (tile_size + SWITCHER_GAP_DIP);
                    let t = SWITCHER_PAD_DIP;
                    item.rect_dip = (l, t, l + tile_size, t + tile_size);
                }

                let w_px = dip_to_px(w_dip.ceil() as i32, mon.dpi).max(1);
                let h_px = dip_to_px(h_dip.ceil() as i32, mon.dpi).max(1);
                let left = mon.work_area.left + (mon.work_area.width() - w_px) / 2;
                let top = mon.work_area.top + (mon.work_area.height() - h_px) / 2;

                let size_changed =
                    st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
                st.dpi = mon.dpi;
                st.width_px = w_px as u32;
                st.height_px = h_px as u32;
                st.width_dip = w_dip;
                st.height_dip = h_dip;
                st.tokens = state.tokens;
                st.backdrop = state.config.general.backdrop;
                st.items = items;
                st.selected_idx = if count == 1 {
                    0
                } else if reverse {
                    count - 1
                } else {
                    1
                };
                if let Some(sel_item) = st.items.get(st.selected_idx) {
                    st.sel_x.snap(sel_item.rect_dip.0);
                }
                st.anim_running = false;
                st.visible = true;

                apply_dwm_surface_style(st.hwnd, st.tokens.is_dark, st.backdrop);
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

                StepAction::Show {
                    hwnd: st.hwnd,
                    left,
                    top,
                    w_px,
                    h_px,
                }
            } else if !st.items.is_empty() {
                st.selected_idx = next_index(st.selected_idx, st.items.len(), reverse);
                if let Some(sel_item) = st.items.get(st.selected_idx) {
                    st.sel_x.set_target(sel_item.rect_dip.0);
                    if !st.anim_running {
                        st.anim_running = true;
                        st.anim_clock.reset();
                        unsafe {
                            let _ = SetTimer(st.hwnd, SWITCHER_ANIM_TIMER_ID, 16, None);
                        }
                    }
                }
                StepAction::Repaint(st.hwnd)
            } else {
                StepAction::None
            }
        });

        match action {
            StepAction::Show {
                hwnd,
                left,
                top,
                w_px,
                h_px,
            } => unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    left,
                    top,
                    w_px,
                    h_px,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let _ = InvalidateRect(hwnd, None, false);
            },
            StepAction::Repaint(hwnd) => unsafe {
                let _ = InvalidateRect(hwnd, None, false);
            },
            StepAction::None => {}
        }
    }

    pub fn commit(&self) {
        let result: Option<(HWND, Option<isize>)> = SWITCHER_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            let target = st.items.get(st.selected_idx).map(|it| it.top_hwnd);
            Some((st.hwnd, target))
        });
        reset_switcher_active();
        if let Some((sw_hwnd, target)) = result {
            unsafe {
                let _ = KillTimer(sw_hwnd, SWITCHER_ANIM_TIMER_ID);
                let _ = ShowWindow(sw_hwnd, SW_HIDE);
            }
            if let Some(hwnd) = target {
                activate_window(hwnd);
            }
        }
    }

    pub fn cancel(&self) {
        Self::hide();
    }

    pub fn cycle_same_app(reverse: bool, state: &ShellState) {
        let Some(active_group) = state.mru.groups().first() else {
            return;
        };
        if active_group.windows.len() < 2 {
            return;
        }
        let target_idx = if reverse {
            active_group.windows.len() - 1
        } else {
            1
        };
        if let Some(&target_hwnd) = active_group.windows.get(target_idx) {
            activate_window(target_hwnd);
        }
    }

    pub fn reset_gpu_target(&self) {
        SWITCHER_STATE.with(|cell| {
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
        reset_switcher_active();
        let hide_hwnd: Option<HWND> = SWITCHER_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            Some(st.hwnd)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = KillTimer(hwnd, SWITCHER_ANIM_TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for SwitcherSurface {
    fn drop(&mut self) {
        reset_switcher_active();
        SWITCHER_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = KillTimer(st.hwnd, SWITCHER_ANIM_TIMER_ID);
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn next_index(current: usize, len: usize, reverse: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if reverse {
        if current == 0 { len - 1 } else { current - 1 }
    } else {
        (current + 1) % len
    }
}

unsafe extern "system" fn switcher_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER => {
            if wparam.0 == SWITCHER_ANIM_TIMER_ID {
                let keep = SWITCHER_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        if !st.visible {
                            st.anim_running = false;
                            return false;
                        }
                        let dt = st.anim_clock.tick_dt();
                        let moving = st.sel_x.step(dt);
                        if !moving {
                            st.anim_running = false;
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
                        let _ = KillTimer(hwnd, SWITCHER_ANIM_TIMER_ID);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x_px = (lparam.0 & 0xFFFF) as i16 as f32;
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let clicked: Option<(HWND, isize)> = SWITCHER_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let st = borrow.as_mut()?;
                let x_dip = x_px * 96.0 / (st.dpi.max(96) as f32);
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                let hit = st.items.iter().find(|it| {
                    let (l, t, r, b) = it.rect_dip;
                    x_dip >= l && x_dip <= r && y_dip >= t && y_dip <= b
                })?;
                st.visible = false;
                Some((st.hwnd, hit.top_hwnd))
            });
            reset_switcher_active();
            if let Some((sw_hwnd, target)) = clicked {
                unsafe {
                    let _ = ShowWindow(sw_hwnd, SW_HIDE);
                }
                activate_window(target);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_switcher(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_switcher(hwnd: HWND) {
    SWITCHER_STATE.with(|cell| {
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
        let Some(rt) = st.target.as_ref() else {
            return;
        };

        let tokens = st.tokens;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(st.backdrop),
            )));
            paint_glass_frame(rt, st.width_dip, st.height_dip, 14.0, tokens);
            paint_ambient_glow(
                rt,
                st.width_dip,
                st.height_dip,
                st.sel_x.value + 36.0,
                st.height_dip * 0.5,
                tokens.accent,
                0.22,
                tokens.is_dark,
            );

            let text_primary = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let _ = D2D1_ROUNDED_RECT::default();

            // Smooth spring-gliding selection highlight behind active app tile
            if let Some(first) = st.items.first() {
                let tile_w = first.rect_dip.2 - first.rect_dip.0;
                let tile_t = first.rect_dip.1;
                let tile_b = first.rect_dip.3;
                let sx = st.sel_x.value;
                paint_elevated_card(
                    rt,
                    D2D_RECT_F {
                        left: sx,
                        top: tile_t,
                        right: sx + tile_w,
                        bottom: tile_b,
                    },
                    13.0,
                    tokens.accent_soft,
                    tokens.accent.with_alpha(0.75),
                    tokens,
                );
            }

            for (idx, item) in st.items.iter().enumerate() {
                let (l, t, r, b) = item.rect_dip;
                let selected = idx == st.selected_idx;

                if !st.bitmaps.contains_key(&item.app_key) {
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
                            st.bitmaps.insert(item.app_key.clone(), bmp);
                        }
                    }
                }

                // Subtle scale-up on the currently selected app icon
                let inset = if selected { 7.5 } else { 10.5 };
                let icon_rect = D2D_RECT_F {
                    left: l + inset,
                    top: t + inset,
                    right: r - inset,
                    bottom: b - inset,
                };
                if let Some(bmp) = st.bitmaps.get(&item.app_key) {
                    rt.DrawBitmap(
                        bmp,
                        Some(&icon_rect),
                        if selected { 1.0 } else { 0.86 },
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                } else if let Some(tp) = text_primary.as_ref() {
                    let ch: Vec<u16> = item
                        .label
                        .chars()
                        .next()
                        .unwrap_or('A')
                        .to_string()
                        .encode_utf16()
                        .collect();
                    rt.DrawText(
                        &ch,
                        &st.monogram_fmt,
                        &icon_rect,
                        tp,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            // Centered active app name label beneath the icon row
            if let (Some(sel_item), Some(tp)) = (st.items.get(st.selected_idx), text_primary.as_ref())
            {
                let lbl: Vec<u16> = sel_item.label.encode_utf16().collect();
                let lbl_rect = D2D_RECT_F {
                    left: SWITCHER_PAD_DIP,
                    top: st.height_dip - SWITCHER_LABEL_H_DIP - 6.0,
                    right: st.width_dip - SWITCHER_PAD_DIP,
                    bottom: st.height_dip - 4.0,
                };
                rt.DrawText(
                    &lbl,
                    &st.label_fmt,
                    &lbl_rect,
                    tp,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Switcher D2D target lost; recreating immediately");
                    st.target = None;
                    st.bitmaps.clear();
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switcher_index_wraps_forward_and_backward() {
        assert_eq!(next_index(0, 4, false), 1);
        assert_eq!(next_index(3, 4, false), 0);
        assert_eq!(next_index(0, 4, true), 3);
        assert_eq!(next_index(2, 4, true), 1);
    }
}
