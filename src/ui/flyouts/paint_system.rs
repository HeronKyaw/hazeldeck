use super::*;

pub(super) unsafe fn paint_notifications(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let accent_fg = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent_fg), None)
            .ok()
    };

    // Header row
    let hdr_top = 12.0;
    let hdr_bot = 40.0;
    let unread = st.notifications.unread_count;
    let dnd = st.notifications.do_not_disturb;
    let header_title = if unread > 0 {
        format!("Notifications ({unread})")
    } else {
        "Notifications".to_string()
    };

    // Right-to-left header action buttons (Do Not Disturb, Clear all)
    let mut rx = w - pad;

    // Do Not Disturb toggle button
    let dnd_r = (rx - 28.0, hdr_top, rx, hdr_bot);
    let dnd_idx = st.hits.len();
    st.hits.push((dnd_r, HitId::NotifToggleDnd));
    let dnd_rect = D2D_RECT_F {
        left: dnd_r.0,
        top: dnd_r.1,
        right: dnd_r.2,
        bottom: dnd_r.3,
    };
    if dnd {
        unsafe {
            draw_card(rt, dnd_rect, pal.accent.as_ref(), None);
        }
    } else if st.hovered_hit == Some(dnd_idx) {
        unsafe {
            draw_card(rt, dnd_rect, pal.hover.as_ref(), pal.border.as_ref());
        }
    }
    let dnd_icon_brush = if dnd {
        accent_fg.as_ref().or(pal.tp.as_ref())
    } else {
        pal.tp.as_ref()
    };
    if let Some(ib) = dnd_icon_brush {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                ib,
                if dnd { GLYPH_BELL_OFF } else { GLYPH_BELL },
                dnd_rect,
            );
        }
    }
    rx = dnd_r.0 - 6.0;

    // Clear all button (when non-empty)
    if !st.notifications.items.is_empty() {
        let clr_w = 64.0;
        let clr_r = (rx - clr_w, hdr_top + 2.0, rx, hdr_bot - 2.0);
        let clr_idx = st.hits.len();
        st.hits.push((clr_r, HitId::NotifClearAll));
        let bg = if st.hovered_hit == Some(clr_idx) {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        };
        let clr_rect = D2D_RECT_F {
            left: clr_r.0,
            top: clr_r.1,
            right: clr_r.2,
            bottom: clr_r.3,
        };
        unsafe {
            draw_card(rt, clr_rect, bg, pal.border.as_ref());
        }
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_text(rt, "Clear all", &st.center_fmt, pb, clr_rect);
            }
        }
        rx = clr_r.0 - 6.0;
    }

    // Header title
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                &header_title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 2.0,
                    top: hdr_top,
                    right: (rx - 4.0).max(pad + 60.0),
                    bottom: hdr_bot,
                },
            );
        }
    }

    // Divider below header
    if let Some(bb) = pal.border.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: pad, y: 46.0 },
                D2D_POINT_2F { x: w - pad, y: 46.0 },
                bb,
                1.0,
                None,
            );
        }
    }

    // Body area: notification cards or empty state
    let list_top = 54.0;
    let footer_top = h - 44.0;
    let items_len = st.notifications.items.len();

    if items_len == 0 {
        let mid_y = (list_top + footer_top) * 0.5;
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_md,
                    sb,
                    if dnd { GLYPH_BELL_OFF } else { GLYPH_BELL },
                    D2D_RECT_F {
                        left: pad,
                        top: mid_y - 44.0,
                        right: w - pad,
                        bottom: mid_y - 12.0,
                    },
                );
            }
        }
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "You're all caught up",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad,
                        top: mid_y - 8.0,
                        right: w - pad,
                        bottom: mid_y + 14.0,
                    },
                );
            }
        }
        if let Some(sb) = pal.ts.as_ref() {
            let sub = if dnd {
                "Do Not Disturb is active"
            } else {
                "New Windows notifications appear here"
            };
            unsafe {
                draw_text(
                    rt,
                    sub,
                    &st.center_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: mid_y + 14.0,
                        right: w - pad,
                        bottom: mid_y + 34.0,
                    },
                );
            }
        }
    } else {
        let visible_cap = 4usize;
        let card_h = 76.0;
        let card_gap = 8.0;
        let has_scroll = items_len > visible_cap;
        let card_right = if has_scroll { w - pad - 8.0 } else { w - pad };
        let start = st.notif_scroll.min(items_len.saturating_sub(visible_cap));
        let end = (start + visible_cap).min(items_len);

        let slice = st.notifications.items[start..end].to_vec();
        for (i, item) in slice.iter().enumerate() {
            let top = list_top + (i as f32) * (card_h + card_gap);
            let bot = top + card_h;
            let card_rect = D2D_RECT_F {
                left: pad,
                top,
                right: card_right,
                bottom: bot,
            };

            let dismiss_r = (card_right - 26.0, top + 4.0, card_right - 4.0, top + 24.0);
            let dismiss_idx = st.hits.len();
            st.hits.push((dismiss_r, HitId::NotifDismiss(item.id)));
            let dismiss_hovered = st.hovered_hit == Some(dismiss_idx);

            let card_hit_idx = st.hits.len();
            st.hits.push((
                (pad, top, card_right, bot),
                HitId::NotifActivate {
                    id: item.id,
                    primary_id: item.primary_id.clone(),
                    app_name: item.app_name.clone(),
                    launch_url: item.launch_url.clone(),
                },
            ));
            let card_bg = if st.hovered_hit == Some(card_hit_idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            };

            unsafe {
                draw_card(rt, card_rect, card_bg, pal.border.as_ref());
            }

            // Left icon badge (real app icon if cached, else Fluent category icon in tinted badge)
            let icon_size = 32.0;
            let icon_left = pad + 10.0;
            let icon_top = top + (card_h - icon_size) * 0.5;
            let icon_rect = D2D_RECT_F {
                left: icon_left,
                top: icon_top,
                right: icon_left + icon_size,
                bottom: icon_top + icon_size,
            };
            let matched_key =
                find_notification_icon_key(&st.icon_cache, &item.app_name, &item.primary_id);
            let mut drew_bitmap = false;
            if let Some(key) = matched_key {
                if let Some(bmp) = unsafe { get_or_create_icon_bitmap(rt, st, &key) } {
                    unsafe {
                        rt.DrawBitmap(
                            &bmp,
                            Some(&icon_rect),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    drew_bitmap = true;
                }
            }
            if !drew_bitmap {
                let (glyph, tint) =
                    notification_category_icon(&item.app_name, &item.title, &item.primary_id);
                let badge_bg = unsafe {
                    rt.CreateSolidColorBrush(
                        &to_d2d_color(ColorRgba {
                            r: tint.r,
                            g: tint.g,
                            b: tint.b,
                            a: if st.tokens.is_dark { 0.24 } else { 0.16 },
                        }),
                        None,
                    )
                    .ok()
                };
                let glyph_fg = unsafe {
                    rt.CreateSolidColorBrush(&to_d2d_color(tint), None).ok()
                };
                unsafe {
                    draw_card(
                        rt,
                        icon_rect,
                        badge_bg.as_ref().or(pal.hover.as_ref()),
                        pal.border.as_ref(),
                    );
                }
                if let Some(fg) = glyph_fg
                    .as_ref()
                    .or(pal.accent.as_ref())
                    .or(pal.tp.as_ref())
                {
                    unsafe {
                        draw_fluent_glyph(rt, &st.icon_sm, fg, glyph, icon_rect);
                    }
                }
            }

            let text_left = icon_left + icon_size + 10.0;

            // App name (top-left) + relative time (top-right before dismiss X)
            if let Some(ab) = pal.accent.as_ref().or(pal.ts.as_ref()) {
                unsafe {
                    draw_text(
                        rt,
                        &item.app_name,
                        &st.sub_fmt,
                        ab,
                        D2D_RECT_F {
                            left: text_left,
                            top: top + 6.0,
                            right: card_right - 84.0,
                            bottom: top + 22.0,
                        },
                    );
                }
            }
            if let Some(sb) = pal.ts.as_ref() {
                unsafe {
                    draw_text(
                        rt,
                        &item.time_label,
                        &st.right_fmt,
                        sb,
                        D2D_RECT_F {
                            left: card_right - 84.0,
                            top: top + 6.0,
                            right: card_right - 28.0,
                            bottom: top + 22.0,
                        },
                    );
                }
            }

            // Dismiss X button
            let dismiss_rect = D2D_RECT_F {
                left: dismiss_r.0,
                top: dismiss_r.1,
                right: dismiss_r.2,
                bottom: dismiss_r.3,
            };
            if dismiss_hovered {
                unsafe {
                    draw_card(rt, dismiss_rect, pal.hover.as_ref(), None);
                }
            }
            if let Some(xb) = if dismiss_hovered {
                pal.tp.as_ref()
            } else {
                pal.ts.as_ref()
            } {
                unsafe {
                    draw_fluent_glyph(rt, &st.icon_sm, xb, GLYPH_CLOSE, dismiss_rect);
                }
            }

            // Title
            let title_text = if item.title.is_empty() {
                item.app_name.as_str()
            } else {
                item.title.as_str()
            };
            if let Some(pb) = pal.tp.as_ref() {
                unsafe {
                    draw_text(
                        rt,
                        title_text,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: text_left,
                            top: top + 24.0,
                            right: card_right - 10.0,
                            bottom: top + 44.0,
                        },
                    );
                }
            }

            // Body snippet
            if !item.body.is_empty() {
                if let Some(sb) = pal.ts.as_ref() {
                    unsafe {
                        draw_text(
                            rt,
                            &item.body,
                            &st.sub_fmt,
                            sb,
                            D2D_RECT_F {
                                left: text_left,
                                top: top + 45.0,
                                right: card_right - 10.0,
                                bottom: bot - 6.0,
                            },
                        );
                    }
                }
            }
        }

        // Subtle scrollbar thumb when scrollable
        if has_scroll {
            let track_top = list_top + 2.0;
            let track_h = (footer_top - 10.0 - track_top).max(40.0);
            let thumb_h = (track_h * (visible_cap as f32 / items_len as f32)).max(24.0);
            let max_scroll = items_len.saturating_sub(visible_cap).max(1) as f32;
            let frac = (start as f32 / max_scroll).clamp(0.0, 1.0);
            let thumb_top = track_top + frac * (track_h - thumb_h);
            if let Some(sb) = pal.ts.as_ref() {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: w - pad - 4.0,
                        top: thumb_top,
                        right: w - pad - 1.0,
                        bottom: thumb_top + thumb_h,
                    },
                    radiusX: 1.5,
                    radiusY: 1.5,
                };
                unsafe {
                    rt.FillRoundedRectangle(&rr, sb);
                }
            }
        }
    }

    // Footer divider
    if let Some(bb) = pal.border.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: pad,
                    y: footer_top - 4.0,
                },
                D2D_POINT_2F {
                    x: w - pad,
                    y: footer_top - 4.0,
                },
                bb,
                1.0,
                None,
            );
        }
    }

    // Footer button: "Notification Settings" (Win+N opens HazelDeck's own center)
    let f_top = footer_top + 2.0;
    let f_bot = h - 10.0;
    let set_r = (pad, f_top, w - pad, f_bot);
    let set_idx = st.hits.len();
    st.hits.push((set_r, HitId::NotifSettings));
    let set_rect = D2D_RECT_F {
        left: set_r.0,
        top: set_r.1,
        right: set_r.2,
        bottom: set_r.3,
    };
    unsafe {
        draw_card(
            rt,
            set_rect,
            if st.hovered_hit == Some(set_idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            },
            pal.border.as_ref(),
        );
    }
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_SETTINGS,
                D2D_RECT_F {
                    left: set_r.0 + 10.0,
                    top: f_top,
                    right: set_r.0 + 30.0,
                    bottom: f_bot,
                },
            );
            draw_text(
                rt,
                "Notification Settings",
                &st.sub_fmt,
                pb,
                D2D_RECT_F {
                    left: set_r.0 + 34.0,
                    top: f_top,
                    right: set_r.2 - 10.0,
                    bottom: f_bot,
                },
            );
        }
    }
}


pub(super) unsafe fn paint_language_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let pal = unsafe { make_palette(rt, st.tokens) };

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_GLOBE,
                D2D_RECT_F {
                    left: pad,
                    top: 12.0,
                    right: pad + 24.0,
                    bottom: 38.0,
                },
            );
            draw_text(
                rt,
                "Input Language",
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 28.0,
                    top: 12.0,
                    right: w - pad,
                    bottom: 38.0,
                },
            );
        }
    }

    let mut y = 46.0;
    let layouts: Vec<_> = st.input_language.layouts.iter().take(7).cloned().collect();
    for layout in &layouts {
        let row_h = 38.0;
        let row_r = (pad, y, w - pad, y + row_h);
        let idx = st.hits.len();
        st.hits.push((row_r, HitId::SelectLanguage(layout.hkl)));
        let rect = D2D_RECT_F {
            left: row_r.0,
            top: row_r.1,
            right: row_r.2,
            bottom: row_r.3,
        };
        let bg = if layout.is_active {
            pal.accent.as_ref()
        } else if st.hovered_hit == Some(idx) {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        };
        let fg = if layout.is_active {
            pal.accent_fg.as_ref().or(pal.tp.as_ref())
        } else {
            pal.tp.as_ref()
        };
        unsafe {
            draw_card(rt, rect, bg, pal.border.as_ref());
            if let Some(pb) = fg {
                draw_text(
                    rt,
                    &layout.short_code,
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 10.0,
                        top: y,
                        right: pad + 48.0,
                        bottom: y + row_h,
                    },
                );
                draw_text(
                    rt,
                    &layout.display_name,
                    &st.sub_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 52.0,
                        top: y,
                        right: w - pad - 28.0,
                        bottom: y + row_h,
                    },
                );
                if layout.is_active {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        pb,
                        GLYPH_CHECK,
                        D2D_RECT_F {
                            left: w - pad - 28.0,
                            top: y,
                            right: w - pad - 6.0,
                            bottom: y + row_h,
                        },
                    );
                }
            }
        }
        y += row_h + 6.0;
    }

    // Footer: Language settings
    let set_r = (pad, h - 38.0, w - pad, h - 10.0);
    let set_idx = st.hits.len();
    st.hits.push((set_r, HitId::LanguageSettings));
    let set_rect = D2D_RECT_F {
        left: set_r.0,
        top: set_r.1,
        right: set_r.2,
        bottom: set_r.3,
    };
    unsafe {
        draw_card(
            rt,
            set_rect,
            if st.hovered_hit == Some(set_idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            },
            pal.border.as_ref(),
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_SETTINGS,
                D2D_RECT_F {
                    left: set_r.0 + 10.0,
                    top: set_r.1,
                    right: set_r.0 + 30.0,
                    bottom: set_r.3,
                },
            );
            draw_text(
                rt,
                "Language settings",
                &st.sub_fmt,
                pb,
                D2D_RECT_F {
                    left: set_r.0 + 34.0,
                    top: set_r.1,
                    right: set_r.2 - 10.0,
                    bottom: set_r.3,
                },
            );
        }
    }
}


pub(super) unsafe fn paint_tray_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let pal = unsafe { make_palette(rt, st.tokens) };

    // Live header: morphs to the hovered tray app's name/tooltip, otherwise shows "System Tray"
    let hovered_label: Option<String> = st.hovered_hit.and_then(|idx| {
        st.hits.get(idx).and_then(|(_, hit)| match hit {
            HitId::TrayActivate {
                app_name, tooltip, ..
            } => Some(if !tooltip.is_empty() {
                tooltip.clone()
            } else {
                app_name.clone()
            }),
            _ => None,
        })
    });
    let hdr_top = 10.0;
    let hdr_bot = 34.0;
    let title = hovered_label
        .unwrap_or_else(|| format!("System Tray ({})", st.tray_apps.len()));
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                &title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 2.0,
                    top: hdr_top,
                    right: w - pad,
                    bottom: hdr_bot,
                },
            );
        }
    }

    if let Some(bb) = pal.border.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: pad, y: 38.0 },
                D2D_POINT_2F { x: w - pad, y: 38.0 },
                bb,
                1.0,
                None,
            );
        }
    }

    let grid_top = 46.0;
    let footer_top = h - 38.0;

    if st.tray_apps.is_empty() {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "No background tray apps detected",
                    &st.center_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: grid_top,
                        right: w - pad,
                        bottom: footer_top - 6.0,
                    },
                );
            }
        }
    } else {
        // Sleek 5-column icon grid (no scrolling needed for up to 25 tray apps!)
        let cols = 5usize;
        let tile_s = 44.0_f32;
        let gap = 6.0_f32;
        let grid_w = (cols as f32) * tile_s + ((cols - 1) as f32) * gap;
        let start_x = ((w - grid_w) * 0.5).max(pad);
        let apps: Vec<TrayAppItem> = st.tray_apps.iter().take(25).cloned().collect();

        for (idx, item) in apps.iter().enumerate() {
            let row = idx / cols;
            let col = idx % cols;
            let tl = start_x + (col as f32) * (tile_s + gap);
            let tt = grid_top + (row as f32) * (tile_s + gap);
            let tile_r = (tl, tt, tl + tile_s, tt + tile_s);
            let hit_idx = st.hits.len();
            st.hits.push((
                tile_r,
                HitId::TrayActivate {
                    app_name: item.name.clone(),
                    tooltip: item.tooltip.clone(),
                    app_key: item.app_key.clone(),
                    exe_path: item.exe_path.clone(),
                    hwnd: item.hwnd,
                },
            ));
            let is_hov = st.hovered_hit == Some(hit_idx);
            let rect = D2D_RECT_F {
                left: tile_r.0,
                top: tile_r.1,
                right: tile_r.2,
                bottom: tile_r.3,
            };
            unsafe {
                draw_card(
                    rt,
                    rect,
                    if is_hov {
                        pal.hover.as_ref()
                    } else {
                        pal.card.as_ref()
                    },
                    if is_hov {
                        pal.accent.as_ref().or(pal.border.as_ref())
                    } else {
                        pal.border.as_ref()
                    },
                );
            }

            let icon_s = 24.0;
            let icon_r = D2D_RECT_F {
                left: tl + (tile_s - icon_s) * 0.5,
                top: tt + (tile_s - icon_s) * 0.5,
                right: tl + (tile_s + icon_s) * 0.5,
                bottom: tt + (tile_s + icon_s) * 0.5,
            };
            let mut drew = false;
            if let Some(bmp) = unsafe { get_or_create_icon_bitmap(rt, st, &item.app_key) } {
                unsafe {
                    rt.DrawBitmap(
                        &bmp,
                        Some(&icon_r),
                        1.0,
                        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                        None,
                    );
                }
                drew = true;
            }
            if !drew {
                if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
                    unsafe {
                        draw_fluent_glyph(rt, &st.icon_md, ab, '\u{E71D}', icon_r);
                    }
                }
            }
        }
    }

    // Compact footer: Native Windows tray overflow (1-click fallback)
    let set_r = (pad, footer_top, w - pad, h - 8.0);
    let set_idx = st.hits.len();
    st.hits.push((set_r, HitId::TrayNativeOverflow));
    let set_rect = D2D_RECT_F {
        left: set_r.0,
        top: set_r.1,
        right: set_r.2,
        bottom: set_r.3,
    };
    if st.hovered_hit == Some(set_idx) {
        unsafe {
            draw_card(rt, set_rect, pal.hover.as_ref(), pal.border.as_ref());
        }
    }
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Right-click icon for menu · Native tray…",
                &st.center_fmt,
                sb,
                set_rect,
            );
        }
    }
}

