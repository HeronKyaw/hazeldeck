use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
    D2D1_BITMAP_PROPERTIES, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::InvalidateRect;

use crate::config::NotificationPosition;
use crate::state::icons::decode_embedded_app_icon;

use super::super::components::{
    ButtonTone, paint_button, paint_capsule_stepper, paint_card_group, paint_icon_badge,
    paint_popover_shadow, paint_scrollbar, paint_segmented_control, paint_toggle_switch,
};
use super::super::d2d::{draw_fluent_glyph, to_d2d_color};
use super::super::icons_vec::draw_hazeldeck_logo;
use super::super::theme::{
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_CHIP, RADIUS_CONTROL, RADIUS_WINDOW,
    paint_ambient_glow, paint_badge_pill, paint_elevated_card, paint_glass_frame,
};
use super::model::{
    ROW_H_DIP, ReadoutTone, SECTION_GAP_DIP, SECTION_HDR_H_DIP, SIDEBAR_GROUP_GAP,
    SIDEBAR_GROUP_HDR_H, SIDEBAR_GROUPS_TOP, SIDEBAR_SEARCH_H, SIDEBAR_SEARCH_TOP, SIDEBAR_TAB_H,
    SIDEBAR_TAB_STEP, SettingControl, SettingRow, SettingsTab, SidebarGroup, build_tab_sections,
    measure_sections_height, search_all_sections,
};
use super::tab_calendar::{paint_calendar_tab, tail_display};
use super::{
    CONTENT_PAD_X, FOOTER_H_DIP, HEADER_H_DIP, HitAction, HitRegion, SETTINGS_STATE, SIDEBAR_W_DIP,
    SettingsState, body_viewport, effective_popup_backdrop, push_clipped_hit,
};

pub(super) fn paint_settings(hwnd: HWND) {
    SETTINGS_STATE.with(|cell| {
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
        let Some(rt) = st.target.clone() else {
            return;
        };

        if st.brand_icon.is_none() {
            if let Some(icon) = decode_embedded_app_icon(64) {
                let props = D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                };
                let size_u = D2D_SIZE_U {
                    width: icon.width,
                    height: icon.height,
                };
                let pitch = icon.width * 4;
                st.brand_icon = unsafe {
                    rt.CreateBitmap(size_u, Some(icon.bgra.as_ptr() as *const _), pitch, &props)
                        .ok()
                };
            }
        }

        st.hit_regions.clear();
        st.dropdown_hits.clear();

        let w = st.width_dip;
        let h = st.height_dip;
        let tokens = st.tokens;
        let hovered = st.hovered_action;
        let (body_top, footer_top) = body_viewport(h);
        let viewport_h = (footer_top - body_top).max(1.0);
        let is_searching = !st.search_query.trim().is_empty();

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(
                tokens.backdrop_clear_color(effective_popup_backdrop(st.backdrop)),
            )));
            paint_glass_frame(&rt, w, h, RADIUS_WINDOW, tokens);
            paint_ambient_glow(&rt, w, h, 40.0, 36.0, tokens.accent, 0.17, tokens.is_dark);

            let card_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.card_bg), None)
                .ok();
            let hover_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None)
                .ok();
            let border_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.surface_border), None)
                .ok();
            let divider_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.divider), None)
                .ok();
            let tp = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let ts = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                .ok();
            let accent_b = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent), None)
                .ok();
            let sidebar_bg = rt
                .CreateSolidColorBrush(
                    &to_d2d_color(if tokens.is_dark {
                        ColorRgba::from_rgba_u8(0, 0, 0, 52)
                    } else {
                        ColorRgba::from_rgba_u8(15, 23, 42, 10)
                    }),
                    None,
                )
                .ok();

            // 1. Left Sidebar Background + Hairline Divider
            if let Some(sb) = sidebar_bg.as_ref() {
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: SIDEBAR_W_DIP,
                        bottom: h,
                    },
                    sb,
                );
            }
            if let Some(db) = divider_b.as_ref() {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: SIDEBAR_W_DIP,
                        y: 0.0,
                    },
                    D2D_POINT_2F {
                        x: SIDEBAR_W_DIP,
                        y: h,
                    },
                    db,
                    1.0,
                    None,
                );
            }

            // Sidebar Brand Header (full-color app icon, independent of theme)
            if let Some(bmp) = st.brand_icon.as_ref() {
                let icon_rect = D2D_RECT_F {
                    left: 12.0,
                    top: 16.0,
                    right: 38.0,
                    bottom: 42.0,
                };
                rt.DrawBitmap(
                    bmp,
                    Some(&icon_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            } else if let Some(ab) = accent_b.as_ref() {
                draw_hazeldeck_logo(&rt, ab, 25.0, 29.0, 20.0);
            }
            if let Some(pb) = tp.as_ref() {
                let brand: Vec<u16> = "HazelDeck".encode_utf16().collect();
                rt.DrawText(
                    &brand,
                    &st.brand_fmt,
                    &D2D_RECT_F {
                        left: 44.0,
                        top: 12.0,
                        right: SIDEBAR_W_DIP - 54.0,
                        bottom: 32.0,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if let Some(sb) = ts.as_ref() {
                let sub: Vec<u16> = "Preferences".encode_utf16().collect();
                rt.DrawText(
                    &sub,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: 44.0,
                        top: 30.0,
                        right: SIDEBAR_W_DIP - 14.0,
                        bottom: 46.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let ver_rect = D2D_RECT_F {
                left: SIDEBAR_W_DIP - 48.0,
                top: 15.0,
                right: SIDEBAR_W_DIP - 12.0,
                bottom: 31.0,
            };
            paint_badge_pill(
                &rt,
                ver_rect,
                RADIUS_CHIP,
                tokens.kbd_bg,
                Some(tokens.kbd_border),
            );
            if let Some(sb) = ts.as_ref() {
                let ver_str = format!("v{}", env!("CARGO_PKG_VERSION"));
                let v: Vec<u16> = ver_str.encode_utf16().collect();
                rt.DrawText(
                    &v,
                    &st.badge_fmt,
                    &ver_rect,
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // Sidebar Live Search Box (Ctrl+F)
            let search_r = (
                12.0,
                SIDEBAR_SEARCH_TOP,
                SIDEBAR_W_DIP - 12.0,
                SIDEBAR_SEARCH_TOP + SIDEBAR_SEARCH_H,
            );
            st.hit_regions.push(HitRegion {
                rect: search_r,
                action: HitAction::FocusSearch,
            });
            let search_hov = hovered == Some(HitAction::FocusSearch);
            let search_bd = if st.search_focused {
                tokens.accent
            } else if search_hov {
                tokens.surface_border
            } else {
                tokens.input_border
            };
            paint_elevated_card(
                &rt,
                D2D_RECT_F {
                    left: search_r.0,
                    top: search_r.1,
                    right: search_r.2,
                    bottom: search_r.3,
                },
                RADIUS_CONTROL,
                tokens.input_bg,
                search_bd,
                tokens,
            );
            if let (Some(pb), Some(sb), Some(ab)) = (tp.as_ref(), ts.as_ref(), accent_b.as_ref()) {
                draw_fluent_glyph(
                    &rt,
                    &st.icon_sm_fmt,
                    if st.search_focused || is_searching {
                        ab
                    } else {
                        sb
                    },
                    '\u{E721}',
                    D2D_RECT_F {
                        left: search_r.0 + 6.0,
                        top: search_r.1,
                        right: search_r.0 + 26.0,
                        bottom: search_r.3,
                    },
                );
                let text_right = if is_searching {
                    search_r.2 - 24.0
                } else {
                    search_r.2 - 8.0
                };
                let (disp, brush) = if st.search_query.is_empty() {
                    if st.search_focused {
                        ("|".to_string(), pb)
                    } else {
                        ("Search settings…".to_string(), sb)
                    }
                } else {
                    (
                        tail_display(&st.search_query, 19, st.search_focused),
                        pb,
                    )
                };
                let u16s: Vec<u16> = disp.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: search_r.0 + 28.0,
                        top: search_r.1,
                        right: text_right,
                        bottom: search_r.3,
                    },
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                if is_searching {
                    let clr_r = (search_r.2 - 24.0, search_r.1 + 3.0, search_r.2 - 3.0, search_r.3 - 3.0);
                    st.hit_regions.push(HitRegion {
                        rect: clr_r,
                        action: HitAction::ClearSearch,
                    });
                    let clr_hov = hovered == Some(HitAction::ClearSearch);
                    draw_fluent_glyph(
                        &rt,
                        &st.icon_sm_fmt,
                        if clr_hov { pb } else { sb },
                        '\u{E711}',
                        D2D_RECT_F {
                            left: clr_r.0,
                            top: clr_r.1,
                            right: clr_r.2,
                            bottom: clr_r.3,
                        },
                    );
                }
            }

            // Spring-gliding active sidebar pill (hidden while actively filtering via search)
            if !is_searching {
                let pill_top = st.sidebar_pill_y.value;
                let active_pill_rect = D2D_RECT_F {
                    left: 12.0,
                    top: pill_top,
                    right: SIDEBAR_W_DIP - 12.0,
                    bottom: pill_top + SIDEBAR_TAB_H,
                };
                paint_elevated_card(
                    &rt,
                    active_pill_rect,
                    RADIUS_CONTROL,
                    tokens.card_bg_elevated,
                    tokens.card_border,
                    tokens,
                );
                if let Some(ab) = accent_b.as_ref() {
                    let bar = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: 15.0,
                            top: pill_top + 7.5,
                            right: 18.0,
                            bottom: pill_top + SIDEBAR_TAB_H - 7.5,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&bar, ab);
                }
            }

            // Grouped Sidebar Navigation Tabs
            let mut nav_y = SIDEBAR_GROUPS_TOP;
            for (g_idx, group) in SidebarGroup::ALL.iter().enumerate() {
                if g_idx > 0 {
                    nav_y += SIDEBAR_GROUP_GAP;
                }
                if let Some(sb) = ts.as_ref() {
                    let g_u16: Vec<u16> = group.title().encode_utf16().collect();
                    rt.DrawText(
                        &g_u16,
                        &st.section_fmt,
                        &D2D_RECT_F {
                            left: 16.0,
                            top: nav_y,
                            right: SIDEBAR_W_DIP - 12.0,
                            bottom: nav_y + SIDEBAR_GROUP_HDR_H - 2.0,
                        },
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
                nav_y += SIDEBAR_GROUP_HDR_H;

                for &tab in group.tabs() {
                    let top = nav_y;
                    let bot = top + SIDEBAR_TAB_H;
                    let r = (12.0, top, SIDEBAR_W_DIP - 12.0, bot);
                    let act = HitAction::Tab(tab);
                    st.hit_regions.push(HitRegion {
                        rect: r,
                        action: act,
                    });

                    let selected = !is_searching && tab == st.active_tab;
                    let is_hov = hovered == Some(act);
                    if !selected && is_hov {
                        if let Some(hb) = hover_b.as_ref() {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: r.0,
                                    top: r.1,
                                    right: r.2,
                                    bottom: r.3,
                                },
                                radiusX: RADIUS_CONTROL,
                                radiusY: RADIUS_CONTROL,
                            };
                            rt.FillRoundedRectangle(&rr, hb);
                        }
                    }

                    if let (Some(pb), Some(sb), Some(ab)) =
                        (tp.as_ref(), ts.as_ref(), accent_b.as_ref())
                    {
                        draw_fluent_glyph(
                            &rt,
                            &st.icon_sm_fmt,
                            if selected {
                                ab
                            } else if is_hov {
                                pb
                            } else {
                                sb
                            },
                            tab.icon(),
                            D2D_RECT_F {
                                left: r.0 + 11.0,
                                top: r.1,
                                right: r.0 + 31.0,
                                bottom: r.3,
                            },
                        );
                        let lbl: Vec<u16> = tab.title().encode_utf16().collect();
                        rt.DrawText(
                            &lbl,
                            &st.nav_fmt,
                            &D2D_RECT_F {
                                left: r.0 + 35.0,
                                top: r.1,
                                right: r.2 - 8.0,
                                bottom: r.3,
                            },
                            if selected || is_hov { pb } else { sb },
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                    nav_y += SIDEBAR_TAB_STEP;
                }
            }

            // Sidebar Bottom Link: Edit config.toml
            let toml_r = (12.0, h - 42.0, SIDEBAR_W_DIP - 12.0, h - 12.0);
            st.hit_regions.push(HitRegion {
                rect: toml_r,
                action: HitAction::OpenToml,
            });
            let toml_hov = hovered == Some(HitAction::OpenToml);
            paint_elevated_card(
                &rt,
                D2D_RECT_F {
                    left: toml_r.0,
                    top: toml_r.1,
                    right: toml_r.2,
                    bottom: toml_r.3,
                },
                RADIUS_CONTROL,
                if toml_hov {
                    tokens.card_bg_elevated
                } else {
                    tokens.card_bg
                },
                tokens.card_border,
                tokens,
            );
            if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                let fg = if toml_hov { pb } else { sb };
                draw_fluent_glyph(
                    &rt,
                    &st.icon_sm_fmt,
                    fg,
                    '\u{E8A5}',
                    D2D_RECT_F {
                        left: toml_r.0 + 8.0,
                        top: toml_r.1,
                        right: toml_r.0 + 28.0,
                        bottom: toml_r.3,
                    },
                );
                let txt: Vec<u16> = "Open config.toml".encode_utf16().collect();
                rt.DrawText(
                    &txt,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: toml_r.0 + 32.0,
                        top: toml_r.1,
                        right: toml_r.2 - 8.0,
                        bottom: toml_r.3,
                    },
                    fg,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // 2. Right Content Header + Reset Button + Close Button
            let content_l = SIDEBAR_W_DIP + CONTENT_PAD_X;
            let content_r = w - CONTENT_PAD_X;
            let show_reset = !is_searching && st.active_tab.supports_reset();
            let header_text_r = if show_reset {
                content_r - 128.0
            } else {
                content_r - 40.0
            };
            if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                let (heading_str, sub_str) = if is_searching {
                    (
                        format!("Search: \"{}\"", st.search_query.trim()),
                        "Showing matching settings across all categories".to_string(),
                    )
                } else {
                    (
                        st.active_tab.title().to_string(),
                        st.active_tab.subtitle().to_string(),
                    )
                };
                let heading: Vec<u16> = heading_str.encode_utf16().collect();
                rt.DrawText(
                    &heading,
                    &st.heading_fmt,
                    &D2D_RECT_F {
                        left: content_l,
                        top: 12.0,
                        right: header_text_r,
                        bottom: 40.0,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                let sub: Vec<u16> = sub_str.encode_utf16().collect();
                rt.DrawText(
                    &sub,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: content_l,
                        top: 38.0,
                        right: header_text_r,
                        bottom: 58.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            if show_reset {
                let reset_r = (w - 134.0, 15.0, w - 50.0, 41.0);
                st.hit_regions.push(HitRegion {
                    rect: reset_r,
                    action: HitAction::ResetActiveTab,
                });
                paint_button(
                    &rt,
                    D2D_RECT_F {
                        left: reset_r.0,
                        top: reset_r.1,
                        right: reset_r.2,
                        bottom: reset_r.3,
                    },
                    "Reset Tab",
                    ButtonTone::Ghost,
                    hovered == Some(HitAction::ResetActiveTab),
                    false,
                    &st.badge_fmt,
                    tokens,
                );
            }

            let close_r = (w - 42.0, 14.0, w - 14.0, 42.0);
            st.hit_regions.push(HitRegion {
                rect: close_r,
                action: HitAction::Close,
            });
            let close_hov = hovered == Some(HitAction::Close);
            let close_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: close_r.0,
                    top: close_r.1,
                    right: close_r.2,
                    bottom: close_r.3,
                },
                radiusX: 7.0,
                radiusY: 7.0,
            };
            if close_hov {
                if let Ok(db) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.danger), None) {
                    rt.FillRoundedRectangle(&close_rr, &db);
                }
            }
            let close_fg = if close_hov {
                ColorRgba::from_rgba_u8(255, 255, 255, 255)
            } else {
                tokens.text_secondary
            };
            if let Ok(cfb) = rt.CreateSolidColorBrush(&to_d2d_color(close_fg), None) {
                draw_fluent_glyph(&rt, &st.icon_sm_fmt, &cfb, '\u{E8BB}', close_rr.rect);
            }

            // 3. Scrollable Body Content (Clipped to [body_top, footer_top])
            let clip_rect = D2D_RECT_F {
                left: SIDEBAR_W_DIP + 1.0,
                top: body_top,
                right: w,
                bottom: footer_top,
            };
            rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);

            if !is_searching && st.active_tab == SettingsTab::Calendar {
                let total_h = paint_calendar_tab(
                    &rt,
                    st,
                    content_l,
                    content_r,
                    body_top - st.scroll_y,
                    body_top,
                    footer_top,
                    hovered,
                    tokens,
                );
                st.content_height = total_h;
            } else {
                let sections = if is_searching {
                    search_all_sections(&st.search_query, &st.config)
                } else {
                    build_tab_sections(st.active_tab, &st.config)
                };

                if is_searching && sections.is_empty() {
                    st.content_height = 120.0;
                    let empty_top = body_top + 12.0;
                    let empty_h = 84.0;
                    paint_card_group(
                        &rt,
                        D2D_RECT_F {
                            left: content_l,
                            top: empty_top,
                            right: content_r,
                            bottom: empty_top + empty_h,
                        },
                        &[],
                        0.0,
                        0.0,
                        tokens,
                    );
                    paint_icon_badge(
                        &rt,
                        D2D_RECT_F {
                            left: content_l + 16.0,
                            top: empty_top + (empty_h - 32.0) * 0.5,
                            right: content_l + 48.0,
                            bottom: empty_top + (empty_h + 32.0) * 0.5,
                        },
                        8.5,
                        '\u{E721}',
                        &st.icon_fmt,
                        tokens.card_bg_elevated,
                        Some(tokens.card_border),
                        tokens.text_secondary,
                    );
                    if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                        let t1: Vec<u16> = "No matching settings found".encode_utf16().collect();
                        rt.DrawText(
                            &t1,
                            &st.label_fmt,
                            &D2D_RECT_F {
                                left: content_l + 60.0,
                                top: empty_top + 18.0,
                                right: content_r - 16.0,
                                bottom: empty_top + 38.0,
                            },
                            pb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                        let t2: Vec<u16> =
                            "Try keywords like dock, opacity, glass, battery, everything, or taskbar."
                                .encode_utf16()
                                .collect();
                        rt.DrawText(
                            &t2,
                            &st.sub_fmt,
                            &D2D_RECT_F {
                                left: content_l + 60.0,
                                top: empty_top + 40.0,
                                right: content_r - 16.0,
                                bottom: empty_top + 60.0,
                            },
                            sb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                } else {
                    st.content_height = measure_sections_height(&sections);
                    let max_scroll = (st.content_height - viewport_h).max(0.0);
                    if st.scroll_y > max_scroll {
                        st.scroll_y = max_scroll;
                        st.scroll_target_y = max_scroll;
                    }

                    let mut cur_y = body_top + 4.0 - st.scroll_y;
                    for (sec_idx, sec) in sections.iter().enumerate() {
                        if cur_y + SECTION_HDR_H_DIP >= body_top && cur_y <= footer_top {
                            if let Some(sb) = ts.as_ref() {
                                let title_u16: Vec<u16> = sec.title.encode_utf16().collect();
                                rt.DrawText(
                                    &title_u16,
                                    &st.section_fmt,
                                    &D2D_RECT_F {
                                        left: content_l + 4.0,
                                        top: cur_y,
                                        right: content_r,
                                        bottom: cur_y + SECTION_HDR_H_DIP - 2.0,
                                    },
                                    sb,
                                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                    DWRITE_MEASURING_MODE_NATURAL,
                                );
                            }
                        }
                        cur_y += SECTION_HDR_H_DIP;

                        let card_top = cur_y;
                        let mut div_ys = Vec::with_capacity(sec.rows.len().saturating_sub(1));
                        let mut card_h = 0.0;
                        for (r_i, row) in sec.rows.iter().enumerate() {
                            card_h += row.height();
                            if r_i + 1 < sec.rows.len() {
                                div_ys.push(card_top + card_h);
                            }
                        }
                        let card_bot = card_top + card_h;

                        if card_bot >= body_top && card_top <= footer_top {
                            paint_card_group(
                                &rt,
                                D2D_RECT_F {
                                    left: content_l,
                                    top: card_top,
                                    right: content_r,
                                    bottom: card_bot,
                                },
                                &div_ys,
                                54.0,
                                14.0,
                                tokens,
                            );
                        }

                        let mut row_y = card_top;
                        for row in &sec.rows {
                            let row_h = row.height();
                            let row_b = row_y + row_h;
                            if row_b >= body_top && row_y <= footer_top {
                                paint_setting_row(
                                    &rt,
                                    st,
                                    row,
                                    content_l,
                                    content_r,
                                    row_y,
                                    row_b,
                                    body_top,
                                    footer_top,
                                    hovered,
                                    tokens,
                                    tp.as_ref(),
                                    ts.as_ref(),
                                    accent_b.as_ref(),
                                    hover_b.as_ref(),
                                    border_b.as_ref(),
                                    card_b.as_ref(),
                                );
                            }
                            row_y = row_b;
                        }

                        cur_y = card_bot;
                        if sec_idx + 1 < sections.len() {
                            cur_y += SECTION_GAP_DIP;
                        }
                    }
                }
            }

            paint_scrollbar(
                &rt,
                w - 7.0,
                body_top,
                footer_top,
                st.scroll_y,
                st.content_height,
                tokens,
            );

            rt.PopAxisAlignedClip();

            // 4. Minimal Footer Bar
            if let Some(db) = divider_b.as_ref() {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: content_l,
                        y: footer_top,
                    },
                    D2D_POINT_2F {
                        x: content_r,
                        y: footer_top,
                    },
                    db,
                    1.0,
                    None,
                );
            }

            let status_y = footer_top + FOOTER_H_DIP * 0.5;
            let (dot_col, status_msg) = if st.save_flash_secs > 0.0 {
                (
                    tokens.success,
                    st.status_note
                        .as_deref()
                        .unwrap_or("Saved & applied instantly"),
                )
            } else if let Some(note) = st.status_note.as_deref() {
                (tokens.accent, note)
            } else {
                (
                    tokens.success.with_alpha(0.75),
                    "All changes apply & save instantly · Ctrl+F to search",
                )
            };
            if let Ok(db) = rt.CreateSolidColorBrush(&to_d2d_color(dot_col), None) {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: content_l + 5.0,
                            y: status_y,
                        },
                        radiusX: 3.5,
                        radiusY: 3.5,
                    },
                    &db,
                );
            }
            if let Some(sb) = ts.as_ref() {
                let s_u16: Vec<u16> = status_msg.encode_utf16().collect();
                rt.DrawText(
                    &s_u16,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: content_l + 16.0,
                        top: footer_top,
                        right: content_r - 94.0,
                        bottom: h,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            let esc_rect = D2D_RECT_F {
                left: content_r - 78.0,
                top: status_y - 10.0,
                right: content_r,
                bottom: status_y + 10.0,
            };
            paint_badge_pill(
                &rt,
                esc_rect,
                RADIUS_CHIP,
                tokens.kbd_bg,
                Some(tokens.kbd_border),
            );
            if let Some(sb) = ts.as_ref() {
                let txt: Vec<u16> = "Esc to close".encode_utf16().collect();
                rt.DrawText(
                    &txt,
                    &st.badge_fmt,
                    &esc_rect,
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            // 5. Elevated Floating Dropdown Overlay
            if let Some(dd) = st.open_dropdown.clone() {
                let item_h = 34.0;
                let pad_y = 6.0;
                let full_h = (dd.options.len() as f32) * item_h + pad_y * 2.0;
                let anim_h = (full_h * (0.45 + 0.55 * dd.anim)).max(item_h);

                let open_upward = dd.anchor.3 + full_h + 8.0 > footer_top;
                let menu_top = if open_upward {
                    (dd.anchor.1 - anim_h - 4.0).max(HEADER_H_DIP)
                } else {
                    dd.anchor.3 + 4.0
                };
                let menu_rect = D2D_RECT_F {
                    left: dd.anchor.0 - 6.0,
                    top: menu_top,
                    right: dd.anchor.2 + 2.0,
                    bottom: menu_top + anim_h,
                };

                paint_popover_shadow(&rt, menu_rect, RADIUS_CARD, tokens);

                let menu_bg_col = if tokens.is_dark {
                    ColorRgba::from_rgba_u8(30, 33, 41, 250)
                } else {
                    ColorRgba::from_rgba_u8(252, 253, 255, 252)
                };
                paint_elevated_card(
                    &rt,
                    menu_rect,
                    RADIUS_CARD,
                    menu_bg_col,
                    tokens.card_border,
                    tokens,
                );

                for (opt_idx, opt_label) in dd.options.iter().enumerate() {
                    let oy = menu_top + pad_y + (opt_idx as f32) * item_h;
                    let ob = oy + item_h;
                    if ob > menu_rect.bottom + 2.0 {
                        break;
                    }
                    let opt_r = (menu_rect.left + 6.0, oy, menu_rect.right - 6.0, ob);
                    let act = HitAction::DropdownOption(dd.key, opt_idx);
                    st.dropdown_hits.push(HitRegion {
                        rect: opt_r,
                        action: act,
                    });
                    let is_sel = opt_idx == dd.selected_idx;
                    let is_hov = hovered == Some(act);
                    if is_hov || is_sel {
                        let fill_col = if is_hov {
                            tokens.hover_fill
                        } else {
                            tokens.accent_soft
                        };
                        if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill_col), None) {
                            let orr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: opt_r.0,
                                    top: opt_r.1 + 1.5,
                                    right: opt_r.2,
                                    bottom: opt_r.3 - 1.5,
                                },
                                radiusX: RADIUS_CONTROL,
                                radiusY: RADIUS_CONTROL,
                            };
                            rt.FillRoundedRectangle(&orr, &fb);
                        }
                    }
                    if let (Some(pb), Some(ab)) = (tp.as_ref(), accent_b.as_ref()) {
                        if is_sel {
                            draw_fluent_glyph(
                                &rt,
                                &st.icon_sm_fmt,
                                ab,
                                '\u{E73E}',
                                D2D_RECT_F {
                                    left: opt_r.0 + 4.0,
                                    top: opt_r.1,
                                    right: opt_r.0 + 24.0,
                                    bottom: opt_r.3,
                                },
                            );
                        }
                        let o_u16: Vec<u16> = opt_label.encode_utf16().collect();
                        rt.DrawText(
                            &o_u16,
                            &st.label_fmt,
                            &D2D_RECT_F {
                                left: opt_r.0 + 26.0,
                                top: opt_r.1,
                                right: opt_r.2 - 8.0,
                                bottom: opt_r.3,
                            },
                            pb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("Settings D2D target lost; recreating immediately");
                    st.target = None;
                    st.brand_icon = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
unsafe fn paint_setting_row(
    rt: &ID2D1HwndRenderTarget,
    st: &mut SettingsState,
    row: &SettingRow,
    content_l: f32,
    content_r: f32,
    row_y: f32,
    row_b: f32,
    clip_top: f32,
    clip_bot: f32,
    hovered: Option<HitAction>,
    tokens: FluentTokens,
    tp: Option<&ID2D1SolidColorBrush>,
    ts: Option<&ID2D1SolidColorBrush>,
    accent_b: Option<&ID2D1SolidColorBrush>,
    hover_b: Option<&ID2D1SolidColorBrush>,
    border_b: Option<&ID2D1SolidColorBrush>,
    card_b: Option<&ID2D1SolidColorBrush>,
) {
    let row_h = row_b - row_y;

    let draw_row_header = |icon: char,
                           label: &str,
                           desc: &str,
                           right_limit: f32,
                           badge_tint: Option<ColorRgba>| {
        let badge_sz = 28.0;
        let badge_l = content_l + 14.0;
        let badge_t = row_y + (row_h.min(ROW_H_DIP) - badge_sz) * 0.5;
        let badge_rect = D2D_RECT_F {
            left: badge_l,
            top: badge_t,
            right: badge_l + badge_sz,
            bottom: badge_t + badge_sz,
        };
        let (bg, fg) = if let Some(c) = badge_tint {
            (c.with_alpha(if tokens.is_dark { 0.22 } else { 0.14 }), c)
        } else {
            (tokens.accent_soft, tokens.accent)
        };
        unsafe {
            paint_icon_badge(
                rt,
                badge_rect,
                7.5,
                icon,
                &st.icon_sm_fmt,
                bg,
                Some(fg.with_alpha(0.28)),
                fg,
            );
            let text_l = badge_l + badge_sz + 12.0;
            if let Some(pb) = tp {
                let l_u16: Vec<u16> = label.encode_utf16().collect();
                rt.DrawText(
                    &l_u16,
                    &st.label_fmt,
                    &D2D_RECT_F {
                        left: text_l,
                        top: row_y + 8.0,
                        right: right_limit,
                        bottom: row_y + 28.0,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
            if !desc.is_empty() {
                if let Some(sb) = ts {
                    let d_u16: Vec<u16> = desc.encode_utf16().collect();
                    rt.DrawText(
                        &d_u16,
                        &st.sub_fmt,
                        &D2D_RECT_F {
                            left: text_l,
                            top: row_y + 27.0,
                            right: right_limit,
                            bottom: row_y + 46.0,
                        },
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
    };

    match &row.control {
        SettingControl::Switch { get, .. } => {
            let value = get(&st.config);
            let sw_w = 44.0;
            let sw_h = 24.0;
            let sw_l = content_r - 14.0 - sw_w;
            let sw_t = row_y + (row_h - sw_h) * 0.5;
            let act = HitAction::Toggle(row.key);
            push_clipped_hit(
                &mut st.hit_regions,
                (content_l, row_y, content_r, row_b),
                clip_top,
                clip_bot,
                act,
            );
            let is_hov = hovered == Some(act);
            if is_hov {
                if let Some(hb) = hover_b {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: content_l + 4.0,
                            top: row_y + 3.0,
                            right: content_r - 4.0,
                            bottom: row_b - 3.0,
                        },
                        radiusX: RADIUS_CONTROL,
                        radiusY: RADIUS_CONTROL,
                    };
                    unsafe {
                        rt.FillRoundedRectangle(&rr, hb);
                    }
                }
            }
            draw_row_header(row.icon, row.label, row.desc, sw_l - 12.0, None);
            let anim_t = *st
                .switch_anim
                .entry(row.key)
                .or_insert(if value { 1.0 } else { 0.0 });
            unsafe {
                paint_toggle_switch(
                    rt,
                    D2D_RECT_F {
                        left: sw_l,
                        top: sw_t,
                        right: sw_l + sw_w,
                        bottom: sw_t + sw_h,
                    },
                    anim_t,
                    is_hov,
                    tokens,
                );
            }
        }
        SettingControl::Segmented {
            options,
            width_dip,
            get,
            ..
        } => {
            let selected_idx = get(&st.config);
            let seg_h = 32.0;
            let seg_r = content_r - 14.0;
            let seg_l = seg_r - *width_dip;
            let seg_t = row_y + (row_h - seg_h) * 0.5;
            draw_row_header(row.icon, row.label, row.desc, seg_l - 12.0, None);

            let pad = 2.5;
            let inner_w = (*width_dip - pad * 2.0).max(1.0);
            let each_w = inner_w / (options.len().max(1) as f32);
            let mut hov_idx = None;
            for i in 0..options.len() {
                let sl = seg_l + pad + (i as f32) * each_w;
                let act = HitAction::Segment(row.key, i);
                push_clipped_hit(
                    &mut st.hit_regions,
                    (sl, seg_t, sl + each_w, seg_t + seg_h),
                    clip_top,
                    clip_bot,
                    act,
                );
                if hovered == Some(act) {
                    hov_idx = Some(i);
                }
            }
            unsafe {
                paint_segmented_control(
                    rt,
                    D2D_RECT_F {
                        left: seg_l,
                        top: seg_t,
                        right: seg_r,
                        bottom: seg_t + seg_h,
                    },
                    options,
                    selected_idx,
                    hov_idx,
                    &st.value_fmt,
                    tokens,
                );
            }
        }
        SettingControl::Dropdown { options, get, .. } => {
            let selected_idx = get(&st.config);
            let value = options.get(selected_idx).copied().unwrap_or("");
            let btn_w = 166.0;
            let btn_h = 32.0;
            let btn = (
                content_r - 14.0 - btn_w,
                row_y + (row_h - btn_h) * 0.5,
                content_r - 14.0,
                row_y + (row_h + btn_h) * 0.5,
            );
            let act = HitAction::DropdownTrigger(row.key);
            push_clipped_hit(&mut st.hit_regions, btn, clip_top, clip_bot, act);
            draw_row_header(row.icon, row.label, row.desc, btn.0 - 12.0, None);

            let is_open = st
                .open_dropdown
                .as_ref()
                .map(|d| d.key == row.key)
                .unwrap_or(false);
            let is_hov = hovered == Some(act);
            let fill = if is_open || is_hov {
                tokens.card_bg_elevated
            } else {
                tokens.input_bg
            };
            let bd = if is_open {
                tokens.accent
            } else {
                tokens.input_border
            };
            unsafe {
                paint_elevated_card(
                    rt,
                    D2D_RECT_F {
                        left: btn.0,
                        top: btn.1,
                        right: btn.2,
                        bottom: btn.3,
                    },
                    RADIUS_CONTROL,
                    fill,
                    bd,
                    tokens,
                );
                if let (Some(pb), Some(sb)) = (tp, ts) {
                    let v_u16: Vec<u16> = value.encode_utf16().collect();
                    rt.DrawText(
                        &v_u16,
                        &st.sub_fmt,
                        &D2D_RECT_F {
                            left: btn.0 + 10.0,
                            top: btn.1,
                            right: btn.2 - 26.0,
                            bottom: btn.3,
                        },
                        pb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm_fmt,
                        sb,
                        if is_open { '\u{E70E}' } else { '\u{E70D}' },
                        D2D_RECT_F {
                            left: btn.2 - 26.0,
                            top: btn.1,
                            right: btn.2 - 6.0,
                            bottom: btn.3,
                        },
                    );
                }
            }
        }
        SettingControl::Stepper { format, .. } => {
            let value = format(&st.config);
            let cap_w = 124.0;
            let cap_h = 32.0;
            let cap_rect = D2D_RECT_F {
                left: content_r - 14.0 - cap_w,
                top: row_y + (row_h - cap_h) * 0.5,
                right: content_r - 14.0,
                bottom: row_y + (row_h + cap_h) * 0.5,
            };
            draw_row_header(row.icon, row.label, row.desc, cap_rect.left - 12.0, None);
            let m_act = HitAction::StepperDec(row.key);
            let p_act = HitAction::StepperInc(row.key);
            let (m_rect, p_rect) = unsafe {
                paint_capsule_stepper(
                    rt,
                    cap_rect,
                    &value,
                    hovered == Some(m_act),
                    hovered == Some(p_act),
                    &st.value_fmt,
                    tokens,
                )
            };
            push_clipped_hit(
                &mut st.hit_regions,
                (m_rect.left, m_rect.top, m_rect.right, m_rect.bottom),
                clip_top,
                clip_bot,
                m_act,
            );
            push_clipped_hit(
                &mut st.hit_regions,
                (p_rect.left, p_rect.top, p_rect.right, p_rect.bottom),
                clip_top,
                clip_bot,
                p_act,
            );
        }
        SettingControl::Action { button, tone, kind } => {
            let btn_w = 132.0;
            let btn_h = 32.0;
            let btn_rect = D2D_RECT_F {
                left: content_r - 14.0 - btn_w,
                top: row_y + (row_h - btn_h) * 0.5,
                right: content_r - 14.0,
                bottom: row_y + (row_h + btn_h) * 0.5,
            };
            let act = HitAction::ActionBtn(*kind);
            push_clipped_hit(
                &mut st.hit_regions,
                (btn_rect.left, btn_rect.top, btn_rect.right, btn_rect.bottom),
                clip_top,
                clip_bot,
                act,
            );
            let tint = if *tone == ButtonTone::Danger {
                Some(tokens.danger)
            } else {
                None
            };
            draw_row_header(row.icon, row.label, row.desc, btn_rect.left - 12.0, tint);
            unsafe {
                paint_button(
                    rt,
                    btn_rect,
                    button,
                    *tone,
                    hovered == Some(act),
                    false,
                    &st.value_fmt,
                    tokens,
                );
            }
        }
        SettingControl::Readout { value, tone } => {
            let pill_w = 186.0;
            let pill_h = 26.0;
            let pill_rect = D2D_RECT_F {
                left: content_r - 14.0 - pill_w,
                top: row_y + (row_h - pill_h) * 0.5,
                right: content_r - 14.0,
                bottom: row_y + (row_h + pill_h) * 0.5,
            };
            let (icon_tint, fill_col, border_col, text_col) = match tone {
                ReadoutTone::Neutral => (
                    None,
                    tokens.card_bg_elevated,
                    tokens.card_border,
                    tokens.text_secondary,
                ),
                ReadoutTone::Success => (
                    Some(tokens.success),
                    tokens.success_soft,
                    tokens.success.with_alpha(0.45),
                    tokens.success,
                ),
                ReadoutTone::Warning => (
                    Some(tokens.warning),
                    tokens.warning_soft,
                    tokens.warning.with_alpha(0.45),
                    tokens.warning,
                ),
            };
            draw_row_header(row.icon, row.label, row.desc, pill_rect.left - 12.0, icon_tint);
            unsafe {
                paint_badge_pill(
                    rt,
                    pill_rect,
                    RADIUS_CONTROL,
                    fill_col,
                    Some(border_col),
                );
                if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(text_col), None) {
                    let v_u16: Vec<u16> = value.encode_utf16().collect();
                    rt.DrawText(
                        &v_u16,
                        &st.badge_fmt,
                        &pill_rect,
                        &sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
        }
        SettingControl::Hotkey { get, .. } => {
            let val = get(&st.config);
            let is_recording = st.recording_hotkey == Some(row.key);
            let all_bindings = super::model::all_hotkey_bindings(&st.config);
            let conflict = crate::platform::hotkey::check_hotkey_conflict(
                row.key,
                &val,
                &all_bindings,
            );
            let has_clear = !val.trim().is_empty() && !is_recording && row.key != "hotkeys.recovery";
            let clear_w = if has_clear { 26.0 } else { 0.0 };
            let clear_gap = if has_clear { 6.0 } else { 0.0 };
            let pill_w = 172.0;
            let pill_h = 30.0;
            let pill_right = content_r - 14.0 - clear_w - clear_gap;
            let pill_rect = D2D_RECT_F {
                left: pill_right - pill_w,
                top: row_y + (row_h - pill_h) * 0.5,
                right: pill_right,
                bottom: row_y + (row_h + pill_h) * 0.5,
            };
            let rec_act = HitAction::HotkeyRecord(row.key);
            push_clipped_hit(
                &mut st.hit_regions,
                (pill_rect.left, pill_rect.top, pill_rect.right, pill_rect.bottom),
                clip_top,
                clip_bot,
                rec_act,
            );

            let (desc_text, icon_tint) = if let Some(ref warn_msg) = conflict {
                (warn_msg.as_str(), Some(tokens.warning))
            } else {
                (row.desc, if is_recording { Some(tokens.accent) } else { None })
            };
            draw_row_header(row.icon, row.label, desc_text, pill_rect.left - 12.0, icon_tint);

            let (fill_col, border_col, text_col, label_txt) = if is_recording {
                (
                    tokens.accent.with_alpha(0.22),
                    tokens.accent,
                    tokens.accent,
                    "Press shortcut… (Esc)".to_string(),
                )
            } else if conflict.is_some() {
                (
                    tokens.warning.with_alpha(0.16),
                    tokens.warning,
                    tokens.warning,
                    val.clone(),
                )
            } else if val.trim().is_empty() {
                (
                    if hovered == Some(rec_act) {
                        tokens.hover_fill
                    } else {
                        tokens.card_bg_elevated
                    },
                    tokens.card_border,
                    tokens.text_secondary,
                    "Unbound · Click to set".to_string(),
                )
            } else {
                (
                    if hovered == Some(rec_act) {
                        tokens.hover_fill
                    } else {
                        tokens.card_bg_elevated
                    },
                    if hovered == Some(rec_act) {
                        tokens.accent.with_alpha(0.65)
                    } else {
                        tokens.card_border
                    },
                    tokens.text_primary,
                    val,
                )
            };
            unsafe {
                paint_badge_pill(rt, pill_rect, 7.0, fill_col, Some(border_col));
                if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(text_col), None) {
                    let lbl_u16: Vec<u16> = label_txt.encode_utf16().collect();
                    rt.DrawText(
                        &lbl_u16,
                        &st.badge_fmt,
                        &pill_rect,
                        &tb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }

            if has_clear {
                let clr_rect = D2D_RECT_F {
                    left: content_r - 14.0 - clear_w,
                    top: pill_rect.top,
                    right: content_r - 14.0,
                    bottom: pill_rect.bottom,
                };
                let clr_act = HitAction::HotkeyClear(row.key);
                push_clipped_hit(
                    &mut st.hit_regions,
                    (clr_rect.left, clr_rect.top, clr_rect.right, clr_rect.bottom),
                    clip_top,
                    clip_bot,
                    clr_act,
                );
                let clr_bg = if hovered == Some(clr_act) {
                    tokens.danger.with_alpha(0.22)
                } else {
                    tokens.card_bg_elevated
                };
                unsafe {
                    paint_badge_pill(rt, clr_rect, 7.0, clr_bg, Some(tokens.card_border));
                    if let Ok(cb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None) {
                        let x_u16: Vec<u16> = "×".encode_utf16().collect();
                        rt.DrawText(
                            &x_u16,
                            &st.value_fmt,
                            &clr_rect,
                            &cb,
                            D2D1_DRAW_TEXT_OPTIONS_CLIP,
                            DWRITE_MEASURING_MODE_NATURAL,
                        );
                    }
                }
            }
        }
        SettingControl::PositionGrid { selected } => {
            let grid_w = 180.0;
            let grid_h = 106.0;
            let grid_l = content_r - grid_w - 14.0;
            let grid_t = row_y + (row_h - grid_h) * 0.5;
            let sub = format!("Anchored to {} — click any cell to preview", selected.label());
            draw_row_header(row.icon, row.label, &sub, grid_l - 14.0, None);

            unsafe {
                paint_elevated_card(
                    rt,
                    D2D_RECT_F {
                        left: grid_l,
                        top: grid_t,
                        right: grid_l + grid_w,
                        bottom: grid_t + grid_h,
                    },
                    RADIUS_CARD - 1.0,
                    tokens.input_bg,
                    tokens.input_border,
                    tokens,
                );
            }

            let accent_fg_b = unsafe {
                rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent_fg), None)
                    .ok()
            };
            let pad = 7.0;
            let gap = 5.0;
            let cell_w = (grid_w - pad * 2.0 - gap * 2.0) / 3.0;
            let cell_h = (grid_h - pad * 2.0 - gap * 2.0) / 3.0;

            for (r_idx, row_cells) in NotificationPosition::GRID.iter().enumerate() {
                for (c_idx, &pos) in row_cells.iter().enumerate() {
                    let cl = grid_l + pad + (c_idx as f32) * (cell_w + gap);
                    let ct = grid_t + pad + (r_idx as f32) * (cell_h + gap);
                    let cell_rect = (cl, ct, cl + cell_w, ct + cell_h);
                    let act = HitAction::SetNotifPosition(pos);
                    push_clipped_hit(&mut st.hit_regions, cell_rect, clip_top, clip_bot, act);
                    let is_sel = *selected == pos;
                    let is_hov = hovered == Some(act);
                    let cell_rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: cl,
                            top: ct,
                            right: cl + cell_w,
                            bottom: ct + cell_h,
                        },
                        radiusX: 5.5,
                        radiusY: 5.5,
                    };
                    unsafe {
                        if is_sel {
                            if let Some(ab) = accent_b {
                                rt.FillRoundedRectangle(&cell_rr, ab);
                            }
                            if let Some(fg) = accent_fg_b.as_ref().or(tp) {
                                let pill = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: cl + 7.0,
                                        top: ct + cell_h * 0.5 - 3.0,
                                        right: cl + cell_w - 7.0,
                                        bottom: ct + cell_h * 0.5 + 3.0,
                                    },
                                    radiusX: 2.5,
                                    radiusY: 2.5,
                                };
                                rt.FillRoundedRectangle(&pill, fg);
                            }
                        } else {
                            let bg = if is_hov { hover_b } else { card_b };
                            if let Some(b) = bg {
                                rt.FillRoundedRectangle(&cell_rr, b);
                            }
                            if let Some(bb) = border_b {
                                rt.DrawRoundedRectangle(&cell_rr, bb, 0.8, None);
                            }
                        }
                    }
                }
            }
        }
    }
}
