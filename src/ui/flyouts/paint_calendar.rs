use super::*;

pub(super) unsafe fn paint_calendar(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    // Recompute hover live as hit rects are pushed so dynamic controls (e.g. the
    // "Today" pill appearing/disappearing) never shift hovered_hit onto another cell.
    st.hovered_hit = None;
    let w = CAL_PANEL_W_DIP as f32;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 12.0;

    let month_names = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let month_short = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday_full = [
        "Sunday",
        "Monday",
        "Tuesday",
        "Wednesday",
        "Thursday",
        "Friday",
        "Saturday",
    ];
    let weekday_short = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

    let now = unsafe { GetLocalTime() };
    let accent_fg = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent_fg), None)
            .ok()
    };
    let accent_soft = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.18)), None)
            .ok()
    };
    let accent_ring = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.55)), None)
            .ok()
    };
    let muted_brush = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(st.tokens.text_secondary.with_alpha(0.45)),
            None,
        )
        .ok()
    };
    let weekend_brush = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(st.tokens.text_secondary.with_alpha(0.85)),
            None,
        )
        .ok()
    };
    let divider_brush = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(st.tokens.surface_border.with_alpha(0.65)),
            None,
        )
        .ok()
    };

    // =========================================================================
    // 1. HERO LIVE CLOCK & DATE CARD
    // =========================================================================
    let hero_top = pad;
    let hero_bottom = hero_top + 76.0;
    let hero_rect = D2D_RECT_F {
        left: pad,
        top: hero_top,
        right: w - pad,
        bottom: hero_bottom,
    };
    unsafe {
        draw_card(rt, hero_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    // Subtle vertical accent bar inside hero card
    if let Some(ab) = pal.accent.as_ref() {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: pad + 10.0,
                        top: hero_top + 14.0,
                        right: pad + 13.2,
                        bottom: hero_bottom - 14.0,
                    },
                    radiusX: 1.6,
                    radiusY: 1.6,
                },
                ab,
            );
        }
    }

    let time_str = format!("{:02}:{:02}:{:02}", now.wHour, now.wMinute, now.wSecond);
    let today_dow = (now.wDayOfWeek as usize).min(6);
    let today_mon_idx = (now.wMonth.clamp(1, 12) - 1) as usize;
    let full_date_str = format!(
        "{}, {} {}, {}",
        weekday_full[today_dow], month_names[today_mon_idx], now.wDay, now.wYear
    );

    if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
        unsafe {
            draw_text(
                rt,
                &time_str,
                &st.clock_hero_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 20.0,
                    top: hero_top + 8.0,
                    right: w - pad - 96.0,
                    bottom: hero_top + 44.0,
                },
            );
            draw_text(
                rt,
                &full_date_str,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 20.0,
                    top: hero_top + 45.0,
                    right: w - pad - 96.0,
                    bottom: hero_top + 65.0,
                },
            );
        }
    }

    // Right-side pills inside hero card: UTC offset + ISO Week / Quarter
    let pill_l = w - pad - 92.0;
    let pill_r = w - pad - 10.0;
    let tz_rect = D2D_RECT_F {
        left: pill_l,
        top: hero_top + 12.0,
        right: pill_r,
        bottom: hero_top + 34.0,
    };
    let tz_rr = D2D1_ROUNDED_RECT {
        rect: tz_rect,
        radiusX: 7.0,
        radiusY: 7.0,
    };
    unsafe {
        if let Some(asb) = accent_soft.as_ref() {
            rt.FillRoundedRectangle(&tz_rr, asb);
        }
        if let Some(arb) = accent_ring.as_ref() {
            rt.DrawRoundedRectangle(&tz_rr, arb, 0.75, None);
        }
        if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
            let tz_label = local_utc_offset_label();
            draw_text(rt, &tz_label, &st.tiny_fmt, ab, tz_rect);
        }
    }

    let today_wk = iso_week_number(st.today_year, st.today_month, st.today_day);
    let today_q = (st.today_month.clamp(1, 12) - 1) / 3 + 1;
    let meta_rect = D2D_RECT_F {
        left: pill_l,
        top: hero_top + 40.0,
        right: pill_r,
        bottom: hero_top + 62.0,
    };
    let meta_rr = D2D1_ROUNDED_RECT {
        rect: meta_rect,
        radiusX: 7.0,
        radiusY: 7.0,
    };
    unsafe {
        if let Some(tb) = pal.track.as_ref() {
            rt.FillRoundedRectangle(&meta_rr, tb);
        }
        if let Some(bd) = pal.border.as_ref() {
            rt.DrawRoundedRectangle(&meta_rr, bd, 0.7, None);
        }
        if let Some(sb) = pal.ts.as_ref() {
            draw_text(
                rt,
                &format!("W{today_wk:02} · Q{today_q}"),
                &st.tiny_fmt,
                sb,
                meta_rect,
            );
        }
    }

    // =========================================================================
    // 2. CALENDAR GRID CARD (with event dot markers)
    // =========================================================================
    let cal_top = hero_bottom + 8.0;
    let cal_bottom = cal_top + 258.0;
    let cal_rect = D2D_RECT_F {
        left: pad,
        top: cal_top,
        right: w - pad,
        bottom: cal_bottom,
    };
    unsafe {
        draw_card(rt, cal_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let m_name = month_names[(st.cal_month.clamp(1, 12) - 1) as usize];
    let header = format!("{m_name} {}", st.cal_year);

    let nav_top = cal_top + 8.0;
    let nav_bottom = nav_top + 26.0;
    let next_r = (w - pad - 34.0, nav_top, w - pad - 8.0, nav_bottom);
    let prev_r = (w - pad - 64.0, nav_top, w - pad - 38.0, nav_bottom);
    let prev_idx = st.push_hit(prev_r, HitId::CalPrevMonth);
    let next_idx = st.push_hit(next_r, HitId::CalNextMonth);

    let viewing_today = st.cal_year == st.today_year
        && st.cal_month == st.today_month
        && st.cal_selected_year == st.today_year
        && st.cal_selected_month == st.today_month
        && st.cal_selected_day == st.today_day;

    let today_r = (w - pad - 120.0, nav_top + 1.0, w - pad - 70.0, nav_bottom - 1.0);
    let today_btn_idx = if !viewing_today {
        Some(st.push_hit(today_r, HitId::CalToday))
    } else {
        None
    };

    // Clicking the month/year title also jumps back to Today when browsing away
    let title_right = if !viewing_today {
        today_r.0 - 6.0
    } else {
        prev_r.0 - 6.0
    };
    let title_r = (pad + 12.0, nav_top, title_right, nav_bottom);
    if !viewing_today {
        st.push_hit(title_r, HitId::CalToday);
    }

    // Draw Today jump pill if browsing another month or day
    if let Some(t_idx) = today_btn_idx {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: today_r.0,
                top: today_r.1,
                right: today_r.2,
                bottom: today_r.3,
            },
            radiusX: 7.0,
            radiusY: 7.0,
        };
        let hov = st.hovered_hit == Some(t_idx);
        unsafe {
            if let Some(bg) = if hov {
                pal.accent.as_ref()
            } else {
                accent_soft.as_ref()
            } {
                rt.FillRoundedRectangle(&rr, bg);
            }
            if let Some(bd) = accent_ring.as_ref() {
                rt.DrawRoundedRectangle(&rr, bd, 0.8, None);
            }
            if let Some(tb) = if hov {
                accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.accent.as_ref().or(pal.tp.as_ref())
            } {
                draw_text(rt, "Today", &st.tiny_fmt, tb, rr.rect);
            }
        }
    }

    // Draw < and > nav buttons
    if let Some(hb) = pal.hover.as_ref() {
        for &(r, idx) in &[(prev_r, prev_idx), (next_r, next_idx)] {
            if st.hovered_hit == Some(idx) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: r.0,
                        top: r.1,
                        right: r.2,
                        bottom: r.3,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                };
                unsafe {
                    rt.FillRoundedRectangle(&rr, hb);
                    if let Some(bd) = pal.border.as_ref() {
                        rt.DrawRoundedRectangle(&rr, bd, 0.75, None);
                    }
                }
            }
        }
    }

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                &header,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: title_r.0,
                    top: title_r.1,
                    right: title_r.2,
                    bottom: title_r.3,
                },
            );
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_CHEVRON_L,
                D2D_RECT_F {
                    left: prev_r.0,
                    top: prev_r.1,
                    right: prev_r.2,
                    bottom: prev_r.3,
                },
            );
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_CHEVRON_R,
                D2D_RECT_F {
                    left: next_r.0,
                    top: next_r.1,
                    right: next_r.2,
                    bottom: next_r.3,
                },
            );
        }
    }

    // Column headers: Wk | Su Mo Tu We Th Fr Sa
    let wk_left = pad + 8.0;
    let wk_w = 24.0;
    let grid_left = pad + 38.0;
    let grid_right = w - pad - 10.0;
    let col_w = (grid_right - grid_left) / 7.0;
    let dow_top = cal_top + 40.0;
    let dow_bottom = dow_top + 18.0;

    if let Some(mb) = muted_brush.as_ref().or(pal.ts.as_ref()) {
        unsafe {
            draw_text(
                rt,
                "Wk",
                &st.tiny_fmt,
                mb,
                D2D_RECT_F {
                    left: wk_left,
                    top: dow_top,
                    right: wk_left + wk_w,
                    bottom: dow_bottom,
                },
            );
        }
    }

    // Subtle vertical divider between week-number column and day columns
    if let Some(db) = divider_brush.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: grid_left - 3.5,
                    y: dow_top + 2.0,
                },
                D2D_POINT_2F {
                    x: grid_left - 3.5,
                    y: cal_bottom - 10.0,
                },
                db,
                0.75,
                None,
            );
        }
    }

    let days_hdr = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];
    for (c, d) in days_hdr.iter().enumerate() {
        let l = grid_left + (c as f32) * col_w;
        let is_weekend = c == 0 || c == 6;
        let hdr_brush = if is_weekend {
            pal.accent.as_ref().or(pal.ts.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(sb) = hdr_brush {
            unsafe {
                draw_text(
                    rt,
                    d,
                    &st.tiny_fmt,
                    sb,
                    D2D_RECT_F {
                        left: l,
                        top: dow_top,
                        right: l + col_w,
                        bottom: dow_bottom,
                    },
                );
            }
        }
    }

    // Full 6-row x 7-column calendar matrix (includes prev/next month overflow days + event dots)
    let first_of_month_z = civil_to_days(st.cal_year, st.cal_month, 1);
    let first_dow = day_of_week(st.cal_year, st.cal_month, 1);
    let grid_start_z = first_of_month_z - (first_dow as i64);
    let grid_top = dow_bottom + 2.0;
    let row_h = 32.0;

    for row in 0..6 {
        let t = grid_top + (row as f32) * row_h;

        // ISO week number for this row (evaluated on Wednesday of the Sun..Sat row)
        let (wy, wm, wd) = days_to_civil(grid_start_z + (row * 7 + 3) as i64);
        let wk_num = iso_week_number(wy, wm, wd);
        if let Some(mb) = muted_brush.as_ref().or(pal.ts.as_ref()) {
            unsafe {
                draw_text(
                    rt,
                    &format!("{wk_num:02}"),
                    &st.tiny_fmt,
                    mb,
                    D2D_RECT_F {
                        left: wk_left,
                        top: t,
                        right: wk_left + wk_w,
                        bottom: t + row_h,
                    },
                );
            }
        }

        for col in 0..7 {
            let cell_z = grid_start_z + (row * 7 + col) as i64;
            let (cy, cm, cd) = days_to_civil(cell_z);
            let l = grid_left + (col as f32) * col_w;
            let cell_r = (l + 1.5, t + 1.0, l + col_w - 1.5, t + row_h - 1.0);
            let hit_idx = st.push_hit(
                cell_r,
                HitId::CalSelectDay {
                    year: cy,
                    month: cm,
                    day: cd,
                },
            );

            let in_month = cy == st.cal_year && cm == st.cal_month;
            let is_today =
                cy == st.today_year && cm == st.today_month && cd == st.today_day;
            let is_selected = cy == st.cal_selected_year
                && cm == st.cal_selected_month
                && cd == st.cal_selected_day;
            let is_hov = st.hovered_hit == Some(hit_idx);
            let is_weekend = col == 0 || col == 6;

            // Collect up to 3 event colors for dot markers on this day
            let mut dot_colors: [u32; 3] = [0; 3];
            let mut dot_count = 0usize;
            for ev in &st.calendar.events {
                if ev.year == cy && ev.month == cm && ev.day == cd {
                    if dot_count < 3 {
                        dot_colors[dot_count] = ev.color_rgb;
                        dot_count += 1;
                    } else {
                        break;
                    }
                }
            }

            let cx = l + col_w * 0.5;
            let cy_pt = t + row_h * 0.5;
            let rad = (col_w.min(row_h) * 0.42).min(13.0);

            if is_today {
                if let Ok(halo_b) = unsafe {
                    rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.26)), None)
                } {
                    unsafe {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy_pt },
                                radiusX: rad + 2.2,
                                radiusY: rad + 2.2,
                            },
                            &halo_b,
                        );
                    }
                }
                if let Some(ab) = pal.accent.as_ref() {
                    unsafe {
                        rt.FillEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: cy_pt },
                                radiusX: rad,
                                radiusY: rad,
                            },
                            ab,
                        );
                    }
                }
                if is_selected {
                    if let Some(ring) = accent_ring.as_ref() {
                        unsafe {
                            rt.DrawEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F { x: cx, y: cy_pt },
                                    radiusX: rad + 2.0,
                                    radiusY: rad + 2.0,
                                },
                                ring,
                                1.1,
                                None,
                            );
                        }
                    }
                }
            } else if is_selected {
                let sel_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cell_r.0 + 1.5,
                        top: cell_r.1 + 0.5,
                        right: cell_r.2 - 1.5,
                        bottom: cell_r.3 - 0.5,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                unsafe {
                    if let Some(asb) = accent_soft.as_ref() {
                        rt.FillRoundedRectangle(&sel_rr, asb);
                    }
                    if let Some(ab) = pal.accent.as_ref() {
                        rt.DrawRoundedRectangle(&sel_rr, ab, 1.25, None);
                    }
                }
            } else if is_hov {
                let hov_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cell_r.0 + 1.5,
                        top: cell_r.1 + 0.5,
                        right: cell_r.2 - 1.5,
                        bottom: cell_r.3 - 0.5,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                unsafe {
                    if let Some(hb) = pal.hover.as_ref() {
                        rt.FillRoundedRectangle(&hov_rr, hb);
                    }
                }
            }

            let day_brush = if is_today {
                accent_fg.as_ref().or(pal.tp.as_ref())
            } else if !in_month {
                muted_brush.as_ref().or(pal.ts.as_ref())
            } else if is_selected {
                pal.tp.as_ref()
            } else if is_weekend {
                weekend_brush.as_ref().or(pal.ts.as_ref())
            } else {
                pal.tp.as_ref()
            };

            let num_shift_y = if dot_count > 0 { -2.2 } else { 0.0 };
            if let Some(pb) = day_brush {
                unsafe {
                    draw_text(
                        rt,
                        &format!("{cd}"),
                        &st.center_fmt,
                        pb,
                        D2D_RECT_F {
                            left: l,
                            top: t + num_shift_y,
                            right: l + col_w,
                            bottom: t + row_h + num_shift_y,
                        },
                    );
                }
            }

            // Draw event dot markers underneath the day number
            if dot_count > 0 {
                let spacing = 5.0_f32;
                let total_w = ((dot_count - 1) as f32) * spacing;
                let start_x = cx - total_w * 0.5;
                let dot_y = t + row_h - 4.8;
                let dot_alpha = if in_month || is_today { 0.95 } else { 0.45 };
                for (di, &rgb) in dot_colors.iter().take(dot_count).enumerate() {
                    let dot_col = if is_today {
                        st.tokens.accent_fg.with_alpha(0.92)
                    } else {
                        rgb_u32_to_rgba(rgb, dot_alpha)
                    };
                    if let Ok(db) = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(dot_col), None) }
                    {
                        unsafe {
                            rt.FillEllipse(
                                &D2D1_ELLIPSE {
                                    point: D2D_POINT_2F {
                                        x: start_x + (di as f32) * spacing,
                                        y: dot_y,
                                    },
                                    radiusX: 1.85,
                                    radiusY: 1.85,
                                },
                                &db,
                            );
                        }
                    }
                }
            }
        }
    }

    // =========================================================================
    // 3. SELECTED DATE INSIGHTS & SCHEDULE CARD
    // =========================================================================
    let info_top = cal_bottom + 8.0;
    let info_bottom = info_top + 188.0;
    st.cal_schedule_rect = (pad, info_top, w - pad, info_bottom);
    let info_rect = D2D_RECT_F {
        left: pad,
        top: info_top,
        right: w - pad,
        bottom: info_bottom,
    };
    unsafe {
        draw_card(rt, info_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let sy = st.cal_selected_year;
    let sm = st.cal_selected_month;
    let sd = st.cal_selected_day;
    let sel_z = civil_to_days(sy, sm, sd);
    let today_z = civil_to_days(st.today_year, st.today_month, st.today_day);
    let delta_days = sel_z - today_z;
    let rel_label = format_relative_days(delta_days);
    let sel_dow = day_of_week(sy, sm, sd).clamp(0, 6) as usize;
    let sel_mon = (sm.clamp(1, 12) - 1) as usize;
    let sel_title = format!("{}, {} {sd}, {sy}", weekday_short[sel_dow], month_short[sel_mon]);

    let doy = day_of_year(sy, sm, sd);
    let diy = days_in_year(sy);
    let left_in_year = (diy - doy).max(0);
    let sel_wk = iso_week_number(sy, sm, sd);
    let sel_q = (sm.clamp(1, 12) - 1) / 3 + 1;
    let year_pct = ((doy as f32) / (diy as f32) * 100.0).round() as i32;
    let stats_line = format!(
        "W{sel_wk:02} · Day {doy}/{diy} · Q{sel_q} · {left_in_year}d left ({year_pct}%)"
    );

    // Refresh button in top-right of Schedule card (when feeds are configured)
    let refresh_r = (w - pad - 30.0, info_top + 6.0, w - pad - 8.0, info_top + 26.0);
    let refresh_idx = if st.calendar.feed_count > 0 {
        Some(st.push_hit(refresh_r, HitId::CalRefresh))
    } else {
        None
    };

    let rel_right = if refresh_idx.is_some() {
        refresh_r.0 - 4.0
    } else {
        w - pad - 10.0
    };
    let rel_left = rel_right - 74.0;

    if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pal.accent.as_ref().unwrap_or(pb),
                GLYPH_CALENDAR,
                D2D_RECT_F {
                    left: pad + 10.0,
                    top: info_top + 6.0,
                    right: pad + 28.0,
                    bottom: info_top + 26.0,
                },
            );
            draw_text(
                rt,
                &sel_title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 32.0,
                    top: info_top + 6.0,
                    right: rel_left - 6.0,
                    bottom: info_top + 26.0,
                },
            );
            draw_text(
                rt,
                &stats_line,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 12.0,
                    top: info_top + 26.0,
                    right: w - pad - 12.0,
                    bottom: info_top + 43.0,
                },
            );
        }
    }

    // Relative-day badge pill
    let rel_rect = D2D_RECT_F {
        left: rel_left,
        top: info_top + 7.0,
        right: rel_right,
        bottom: info_top + 25.0,
    };
    let rel_rr = D2D1_ROUNDED_RECT {
        rect: rel_rect,
        radiusX: 6.5,
        radiusY: 6.5,
    };
    unsafe {
        if delta_days == 0 {
            if let Some(asb) = accent_soft.as_ref() {
                rt.FillRoundedRectangle(&rel_rr, asb);
            }
            if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
                draw_text(rt, &rel_label, &st.tiny_fmt, ab, rel_rect);
            }
        } else {
            if let Some(tb) = pal.track.as_ref() {
                rt.FillRoundedRectangle(&rel_rr, tb);
            }
            if let Some(sb) = pal.ts.as_ref() {
                draw_text(rt, &rel_label, &st.tiny_fmt, sb, rel_rect);
            }
        }
    }

    // Refresh icon button
    if let Some(r_idx) = refresh_idx {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: refresh_r.0,
                top: refresh_r.1,
                right: refresh_r.2,
                bottom: refresh_r.3,
            },
            radiusX: 6.0,
            radiusY: 6.0,
        };
        if st.hovered_hit == Some(r_idx) {
            if let Some(hb) = pal.hover.as_ref() {
                unsafe {
                    rt.FillRoundedRectangle(&rr, hb);
                }
            }
        }
        let spinning = st.calendar.loading || st.cal_refresh_angle > 0.1;
        let icon_b = if spinning {
            pal.accent.as_ref().or(pal.ts.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(ib) = icon_b {
            unsafe {
                if st.cal_refresh_angle > 0.1 {
                    let cx = (rr.rect.left + rr.rect.right) * 0.5;
                    let cy = (rr.rect.top + rr.rect.bottom) * 0.5;
                    let rad = st.cal_refresh_angle.to_radians();
                    let (s, c) = rad.sin_cos();
                    let rot = Matrix3x2 {
                        M11: c,
                        M12: s,
                        M21: -s,
                        M22: c,
                        M31: cx - cx * c + cy * s,
                        M32: cy - cx * s - cy * c,
                    };
                    rt.SetTransform(&rot);
                    draw_fluent_glyph(rt, &st.icon_sm, ib, GLYPH_REFRESH, rr.rect);
                    rt.SetTransform(&Matrix3x2::identity());
                } else {
                    draw_fluent_glyph(rt, &st.icon_sm, ib, GLYPH_REFRESH, rr.rect);
                }
            }
        }
    }

    // Year progress bar beneath the metadata line
    let bar_l = pad + 12.0;
    let bar_r = w - pad - 12.0;
    let bar_top = info_top + 46.0;
    let bar_bottom = bar_top + 2.5;
    let frac = ((doy as f32) / (diy as f32)).clamp(0.0, 1.0);
    unsafe {
        if let Some(tb) = pal.track.as_ref() {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_l,
                        top: bar_top,
                        right: bar_r,
                        bottom: bar_bottom,
                    },
                    radiusX: 1.25,
                    radiusY: 1.25,
                },
                tb,
            );
        }
        if let Some(ab) = pal.accent.as_ref() {
            let fill_r = bar_l + (bar_r - bar_l) * frac;
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_l,
                        top: bar_top,
                        right: fill_r.max(bar_l + 3.0),
                        bottom: bar_bottom,
                    },
                    radiusX: 1.25,
                    radiusY: 1.25,
                },
                ab,
            );
        }
    }

    // Schedule area inside the Selected Date card
    let sched_top = bar_bottom + 7.0;
    let sched_bottom = info_bottom - 8.0;
    let day_events: Vec<CalendarEventItem> = st
        .calendar
        .events
        .iter()
        .filter(|e| e.year == sy && e.month == sm && e.day == sd)
        .cloned()
        .collect();

    if st.calendar.feed_count == 0 {
        // Setup prompt when no iCal feeds are configured yet
        if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
            unsafe {
                draw_text(
                    rt,
                    "No calendars connected",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 12.0,
                        top: sched_top + 14.0,
                        right: w - pad - 12.0,
                        bottom: sched_top + 34.0,
                    },
                );
                draw_text(
                    rt,
                    "Connect Google, Outlook, or iCloud in HazelDeck Settings",
                    &st.tiny_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 12.0,
                        top: sched_top + 36.0,
                        right: w - pad - 12.0,
                        bottom: sched_top + 54.0,
                    },
                );
            }
        }
        let cfg_r = (
            w * 0.5 - 78.0,
            sched_top + 64.0,
            w * 0.5 + 78.0,
            sched_top + 92.0,
        );
        let cfg_idx = st.push_hit(cfg_r, HitId::CalOpenConfig);
        let cfg_hov = st.hovered_hit == Some(cfg_idx);
        let cfg_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cfg_r.0,
                top: cfg_r.1,
                right: cfg_r.2,
                bottom: cfg_r.3,
            },
            radiusX: 8.0,
            radiusY: 8.0,
        };
        unsafe {
            if let Some(bg) = if cfg_hov {
                pal.accent.as_ref()
            } else {
                accent_soft.as_ref()
            } {
                rt.FillRoundedRectangle(&cfg_rr, bg);
            }
            if let Some(bd) = accent_ring.as_ref() {
                rt.DrawRoundedRectangle(&cfg_rr, bd, 0.85, None);
            }
            if let Some(fg) = if cfg_hov {
                accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.accent.as_ref().or(pal.tp.as_ref())
            } {
                draw_text(rt, "Connect Calendar…", &st.center_fmt, fg, cfg_rr.rect);
            }
        }
    } else if day_events.is_empty() {
        let msg = if st.calendar.loading {
            "Syncing calendars…"
        } else {
            "No events scheduled"
        };
        let err = st.calendar.last_error.as_deref();
        let mid_y = (sched_top + sched_bottom) * 0.5;
        if let Some(sb) = pal.ts.as_ref() {
            let msg_rect = if err.is_some() {
                D2D_RECT_F {
                    left: pad + 12.0,
                    top: mid_y - 20.0,
                    right: w - pad - 12.0,
                    bottom: mid_y + 2.0,
                }
            } else {
                D2D_RECT_F {
                    left: pad + 12.0,
                    top: sched_top,
                    right: w - pad - 12.0,
                    bottom: sched_bottom,
                }
            };
            unsafe {
                draw_text(rt, msg, &st.center_fmt, sb, msg_rect);
            }
        }
        if let Some(err) = err {
            if let Some(sb) = muted_brush.as_ref().or(pal.ts.as_ref()) {
                unsafe {
                    draw_text(
                        rt,
                        err,
                        &st.tiny_fmt,
                        sb,
                        D2D_RECT_F {
                            left: pad + 12.0,
                            top: mid_y + 4.0,
                            right: w - pad - 12.0,
                            bottom: mid_y + 24.0,
                        },
                    );
                }
            }
        }
    } else {
        // Render up to 3 scrollable event rows for the selected day
        let visible_cap = 3usize;
        let max_scroll = day_events.len().saturating_sub(visible_cap);
        if st.cal_events_scroll > max_scroll {
            st.cal_events_scroll = max_scroll;
        }
        let row_h_ev = 38.0_f32;
        let row_gap = 3.5_f32;

        for (vi, ev) in day_events
            .iter()
            .skip(st.cal_events_scroll)
            .take(visible_cap)
            .enumerate()
        {
            let rt_top = sched_top + (vi as f32) * (row_h_ev + row_gap);
            if rt_top + row_h_ev > sched_bottom + 2.0 {
                break;
            }
            let ev_r = (pad + 10.0, rt_top, w - pad - 10.0, rt_top + row_h_ev);
            let ev_hit = if let Some(url) = ev.meeting_url.clone() {
                Some(st.push_hit(ev_r, HitId::CalOpenUrl(url)))
            } else {
                None
            };
            let is_hov = ev_hit.is_some() && st.hovered_hit == ev_hit;
            let ev_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: ev_r.0,
                    top: ev_r.1,
                    right: ev_r.2,
                    bottom: ev_r.3,
                },
                radiusX: 8.0,
                radiusY: 8.0,
            };
            unsafe {
                if let Some(bg) = if is_hov {
                    pal.hover.as_ref()
                } else {
                    pal.track.as_ref()
                } {
                    rt.FillRoundedRectangle(&ev_rr, bg);
                }
                if is_hov {
                    if let Some(bd) = accent_ring.as_ref().or(pal.border.as_ref()) {
                        rt.DrawRoundedRectangle(&ev_rr, bd, 0.75, None);
                    }
                }
                let stripe_col = rgb_u32_to_rgba(ev.color_rgb, 0.95);
                if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(stripe_col), None) {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: ev_r.0 + 6.0,
                                top: ev_r.1 + 6.0,
                                right: ev_r.0 + 9.0,
                                bottom: ev_r.3 - 6.0,
                            },
                            radiusX: 1.5,
                            radiusY: 1.5,
                        },
                        &sb,
                    );
                }

                let time_lbl = format_event_time(ev);
                let sub_lbl = if !ev.location.is_empty() {
                    format!("{} · {}", ev.calendar_name, ev.location)
                } else if ev.meeting_url.is_some() {
                    format!("{} · Click to join ↗", ev.calendar_name)
                } else {
                    ev.calendar_name.clone()
                };
                if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
                    draw_text(
                        rt,
                        &ev.summary,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: ev_r.0 + 15.0,
                            top: ev_r.1 + 3.0,
                            right: ev_r.2 - 92.0,
                            bottom: ev_r.1 + 20.0,
                        },
                    );
                    draw_text(
                        rt,
                        &time_lbl,
                        &st.right_fmt,
                        if ev.all_day {
                            pal.accent.as_ref().unwrap_or(sb)
                        } else {
                            sb
                        },
                        D2D_RECT_F {
                            left: ev_r.2 - 90.0,
                            top: ev_r.1 + 3.0,
                            right: ev_r.2 - 8.0,
                            bottom: ev_r.1 + 20.0,
                        },
                    );
                    draw_text(
                        rt,
                        &sub_lbl,
                        &st.sub_fmt,
                        if ev.meeting_url.is_some() && is_hov {
                            pal.accent.as_ref().unwrap_or(sb)
                        } else {
                            sb
                        },
                        D2D_RECT_F {
                            left: ev_r.0 + 15.0,
                            top: ev_r.1 + 20.0,
                            right: ev_r.2 - 8.0,
                            bottom: ev_r.3 - 2.0,
                        },
                    );
                }
            }
        }

        if day_events.len() > visible_cap {
            let shown_start = st.cal_events_scroll + 1;
            let shown_end = (st.cal_events_scroll + visible_cap).min(day_events.len());
            if let Some(mb) = muted_brush.as_ref().or(pal.ts.as_ref()) {
                unsafe {
                    draw_text(
                        rt,
                        &format!("{shown_start}–{shown_end} of {} · scroll for more", day_events.len()),
                        &st.tiny_fmt,
                        mb,
                        D2D_RECT_F {
                            left: pad + 12.0,
                            top: sched_bottom - 10.0,
                            right: w - pad - 12.0,
                            bottom: info_bottom - 1.0,
                        },
                    );
                }
            }
        }
    }

    // =========================================================================
    // 4. FOOTER ACTION BAR (Copy Date + Date & Time Settings)
    // =========================================================================
    let foot_top = info_bottom + 8.0;
    let foot_bottom = foot_top + 28.0;
    let btn_gap = 8.0;
    let btn_w = (w - pad * 2.0 - btn_gap) * 0.5;
    let copy_r = (pad, foot_top, pad + btn_w, foot_bottom);
    let set_r = (pad + btn_w + btn_gap, foot_top, w - pad, foot_bottom);

    let copy_idx = st.push_hit(copy_r, HitId::CalCopyDate);
    let set_idx = st.push_hit(set_r, HitId::CalDateTimeSettings);

    let copied_active = st
        .cal_copied_until
        .map(|u| std::time::Instant::now() < u)
        .unwrap_or(false);

    let footer_btns = [
        (
            copy_r,
            copy_idx,
            if copied_active { GLYPH_CHECK } else { GLYPH_COPY },
            if copied_active { "Copied!" } else { "Copy Date" },
            copied_active,
        ),
        (set_r, set_idx, GLYPH_CLOCK, "Date & Time", false),
    ];

    for (r, idx, glyph, label, highlight) in footer_btns {
        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: r.0,
                top: r.1,
                right: r.2,
                bottom: r.3,
            },
            radiusX: 8.5,
            radiusY: 8.5,
        };
        let is_hov = st.hovered_hit == Some(idx);
        unsafe {
            let bg = if highlight {
                accent_soft.as_ref()
            } else if is_hov {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            };
            if let Some(b) = bg {
                rt.FillRoundedRectangle(&rr, b);
            }
            if let Some(bd) = if highlight {
                accent_ring.as_ref()
            } else {
                pal.border.as_ref()
            } {
                rt.DrawRoundedRectangle(&rr, bd, 0.8, None);
            }
            let fg = if highlight {
                pal.accent.as_ref().or(pal.tp.as_ref())
            } else if is_hov {
                pal.tp.as_ref()
            } else {
                pal.ts.as_ref()
            };
            if let Some(fb) = fg {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    fb,
                    glyph,
                    D2D_RECT_F {
                        left: r.0 + 18.0,
                        top: r.1,
                        right: r.0 + 36.0,
                        bottom: r.3,
                    },
                );
                draw_text(
                    rt,
                    label,
                    &st.sub_fmt,
                    fb,
                    D2D_RECT_F {
                        left: r.0 + 38.0,
                        top: r.1,
                        right: r.2 - 8.0,
                        bottom: r.3,
                    },
                );
            }
        }
    }
}

