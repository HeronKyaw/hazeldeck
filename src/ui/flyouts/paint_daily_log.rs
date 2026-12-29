use super::*;
use crate::daily_log::{
    duration_from_range, format_date_key, format_duration, parse_duration_minutes,
    parse_time_of_day, working_hours_to_minutes,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DailyLogInputMode {
    Range,
    Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DailyLogField {
    Description,
    From,
    To,
    Duration,
}

impl DailyLogField {
    pub(super) const fn index(self) -> usize {
        match self {
            DailyLogField::Description => 0,
            DailyLogField::From => 1,
            DailyLogField::To => 2,
            DailyLogField::Duration => 3,
        }
    }
}

pub(super) fn resolve_daily_log_form_duration(
    mode: DailyLogInputMode,
    from_text: &str,
    to_text: &str,
    dur_text: &str,
) -> Option<(Option<u16>, Option<u16>, u32)> {
    match mode {
        DailyLogInputMode::Range => {
            let from = parse_time_of_day(from_text)?;
            let to = parse_time_of_day(to_text)?;
            let mins = duration_from_range(from, to)?;
            Some((Some(from), Some(to), mins))
        }
        DailyLogInputMode::Duration => {
            let mins = parse_duration_minutes(dur_text)?;
            Some((None, None, mins))
        }
    }
}

/// Paints the Daily Log panel in the right column of the unified Calendar + Daily Log + To-Do flyout.
/// Synced directly with `st.cal_selected_year / month / day`.
pub(super) unsafe fn paint_daily_log_panel(
    rt: &ID2D1HwndRenderTarget,
    st: &mut FlyoutState,
    x0: f32,
    top_y: f32,
) {
    let right_edge = st.width_dip;
    let h = st.height_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 12.0;
    let left_edge = x0 + pad;
    let inner_r = right_edge - pad;

    let accent_soft = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.16)), None)
            .ok()
    };
    let accent_ring = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.65)), None)
            .ok()
    };
    let green_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFF22C55E)), None)
            .ok()
    };
    let green_soft = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_argb(0xFF22C55E).with_alpha(0.16)),
            None,
        )
        .ok()
    };
    let amber_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFFF59E0B)), None)
            .ok()
    };
    let amber_soft = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_argb(0xFFF59E0B).with_alpha(0.16)),
            None,
        )
        .ok()
    };
    let danger_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFFEF4444)), None)
            .ok()
    };
    let input_bg = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(if st.tokens.is_dark {
                ColorRgba::from_rgba_u8(0, 0, 0, 61)
            } else {
                ColorRgba::from_rgba_u8(255, 255, 255, 166)
            }),
            None,
        )
        .ok()
    };
    let placeholder_brush = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(st.tokens.text_secondary.with_alpha(0.55)),
            None,
        )
        .ok()
    };

    let sel_y = st.cal_selected_year;
    let sel_m = st.cal_selected_month;
    let sel_d = st.cal_selected_day;
    let date_key = format_date_key(sel_y, sel_m, sel_d);
    let is_today =
        sel_y == st.today_year && sel_m == st.today_month && sel_d == st.today_day;

    let month_short = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let weekday_short = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    let dow = day_of_week(sel_y, sel_m, sel_d).clamp(0, 6) as usize;
    let m_idx = (sel_m.clamp(1, 12) - 1) as usize;
    let date_label = if is_today {
        format!("Today, {} {}", month_short[m_idx], sel_d)
    } else {
        format!("{}, {} {}", weekday_short[dow], month_short[m_idx], sel_d)
    };

    let entries = st.daily_log.entries_for_date(&date_key);
    let total_mins = st.daily_log.total_minutes_for_date(&date_key);
    let target_mins = working_hours_to_minutes(st.dlog_working_hours);
    let progress = (total_mins as f32 / target_mins.max(1) as f32).clamp(0.0, 1.0);
    let goal_reached = total_mins >= target_mins;

    // =========================================================================
    // 1. HEADER BAR
    // =========================================================================
    let hdr_top = top_y;
    let hdr_bot = hdr_top + 26.0;

    if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                ab,
                '\u{E70B}',
                D2D_RECT_F {
                    left: left_edge + 2.0,
                    top: hdr_top,
                    right: left_edge + 20.0,
                    bottom: hdr_bot,
                },
            );
        }
    }
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Daily Log",
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: left_edge + 24.0,
                    top: hdr_top,
                    right: left_edge + 106.0,
                    bottom: hdr_bot,
                },
            );
        }
    }

    // Right header actions: [Settings] [Copy] [Date badge]
    let gear_r = (inner_r - 26.0, hdr_top, inner_r, hdr_bot);
    let copy_r = (gear_r.0 - 30.0, hdr_top, gear_r.0 - 4.0, hdr_bot);
    let date_r = (copy_r.0 - 114.0, hdr_top + 1.0, copy_r.0 - 6.0, hdr_bot - 1.0);

    let date_idx = st.push_hit(date_r, HitId::CalToday);
    let copy_idx = st.push_hit(copy_r, HitId::DailyLogCopySummary);
    let gear_idx = st.push_hit(gear_r, HitId::DailyLogOpenSettings);

    let copied_active = st
        .dlog_copied_until
        .is_some_and(|t| std::time::Instant::now() < t);

    for (idx, rect, glyph, is_accent) in [
        (
            copy_idx,
            copy_r,
            if copied_active { GLYPH_CHECK } else { GLYPH_COPY },
            copied_active,
        ),
        (gear_idx, gear_r, GLYPH_SETTINGS, false),
    ] {
        if st.hovered_hit == Some(idx) {
            if let Some(hb) = pal.hover.as_ref() {
                unsafe {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.0,
                                top: rect.1,
                                right: rect.2,
                                bottom: rect.3,
                            },
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        hb,
                    );
                }
            }
        }
        let brush = if is_accent {
            green_brush.as_ref().or(pal.accent.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(b) = brush {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    b,
                    glyph,
                    D2D_RECT_F {
                        left: rect.0,
                        top: rect.1,
                        right: rect.2,
                        bottom: rect.3,
                    },
                );
            }
        }
    }

    // Selected date pill (clicking jumps back to Today)
    let date_hovered = st.hovered_hit == Some(date_idx);
    if date_hovered || !is_today {
        let bg = if date_hovered {
            pal.hover.as_ref()
        } else {
            accent_soft.as_ref()
        };
        if let Some(b) = bg {
            unsafe {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: date_r.0,
                            top: date_r.1,
                            right: date_r.2,
                            bottom: date_r.3,
                        },
                        radiusX: 6.0,
                        radiusY: 6.0,
                    },
                    b,
                );
            }
        }
    }
    if let Some(b) = if !is_today {
        pal.accent.as_ref().or(pal.tp.as_ref())
    } else {
        pal.ts.as_ref()
    } {
        unsafe {
            draw_text(
                rt,
                &date_label,
                &st.tiny_fmt,
                b,
                D2D_RECT_F {
                    left: date_r.0,
                    top: date_r.1,
                    right: date_r.2,
                    bottom: date_r.3,
                },
            );
        }
    }

    // =========================================================================
    // 2. SUMMARY & WORKING-HOURS PROGRESS CARD
    // =========================================================================
    let sum_top = hdr_bot + 8.0;
    let sum_bot = sum_top + 88.0;
    let sum_rect = D2D_RECT_F {
        left: left_edge,
        top: sum_top,
        right: inner_r,
        bottom: sum_bot,
    };
    unsafe {
        draw_card(rt, sum_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let total_str = format_duration(total_mins);
    let target_str = format_duration(target_mins);

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                &total_str,
                &st.clock_hero_fmt,
                pb,
                D2D_RECT_F {
                    left: left_edge + 14.0,
                    top: sum_top + 8.0,
                    right: left_edge + 168.0,
                    bottom: sum_top + 42.0,
                },
            );
        }
    }

    let (status_text, status_bg, status_fg) = if total_mins < target_mins {
        let rem = target_mins - total_mins;
        (
            format!("{} left of {}", format_duration(rem), target_str),
            pal.track.as_ref(),
            pal.ts.as_ref(),
        )
    } else if total_mins == target_mins {
        (
            format!("Goal reached ({target_str})"),
            green_soft.as_ref(),
            green_brush.as_ref(),
        )
    } else {
        let over = total_mins - target_mins;
        (
            format!("+{} over {}", format_duration(over), target_str),
            amber_soft.as_ref(),
            amber_brush.as_ref(),
        )
    };

    let pill_w = (status_text.chars().count() as f32 * 5.8 + 16.0).clamp(88.0, 184.0);
    let st_pill = D2D_RECT_F {
        left: left_edge + 14.0,
        top: sum_top + 44.0,
        right: left_edge + 14.0 + pill_w,
        bottom: sum_top + 64.0,
    };
    if let Some(bg) = status_bg {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: st_pill,
                    radiusX: 6.0,
                    radiusY: 6.0,
                },
                bg,
            );
        }
    }
    if let Some(fg) = status_fg.or(pal.ts.as_ref()) {
        unsafe {
            draw_text(rt, &status_text, &st.tiny_fmt, fg, st_pill);
        }
    }

    // Default Working Hours stepper (right side of summary card)
    let step_r = inner_r - 12.0;
    let step_l = step_r - 102.0;
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Daily Target",
                &st.tiny_fmt,
                sb,
                D2D_RECT_F {
                    left: step_l,
                    top: sum_top + 10.0,
                    right: step_r,
                    bottom: sum_top + 26.0,
                },
            );
        }
    }

    let step_top = sum_top + 30.0;
    let step_bot = step_top + 28.0;
    let dec_r = (step_l, step_top, step_l + 26.0, step_bot);
    let inc_r = (step_r - 26.0, step_top, step_r, step_bot);
    let val_r = (dec_r.2 + 2.0, step_top, inc_r.0 - 2.0, step_bot);
    let dec_idx = st.push_hit(dec_r, HitId::DailyLogTargetDec);
    let inc_idx = st.push_hit(inc_r, HitId::DailyLogTargetInc);

    unsafe {
        if let Some(tb) = pal.track.as_ref() {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: step_l,
                        top: step_top,
                        right: step_r,
                        bottom: step_bot,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                tb,
            );
        }
        if let Some(bd) = pal.border.as_ref() {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: step_l,
                        top: step_top,
                        right: step_r,
                        bottom: step_bot,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                bd,
                0.75,
                None,
            );
        }
    }

    for (idx, rect, lbl) in [(dec_idx, dec_r, "−"), (inc_idx, inc_r, "+")] {
        if st.hovered_hit == Some(idx) {
            if let Some(hb) = pal.hover.as_ref() {
                unsafe {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.0 + 1.0,
                                top: rect.1 + 1.0,
                                right: rect.2 - 1.0,
                                bottom: rect.3 - 1.0,
                            },
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        hb,
                    );
                }
            }
        }
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    lbl,
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: rect.0,
                        top: rect.1,
                        right: rect.2,
                        bottom: rect.3,
                    },
                );
            }
        }
    }

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                &target_str,
                &st.center_fmt,
                pb,
                D2D_RECT_F {
                    left: val_r.0,
                    top: val_r.1,
                    right: val_r.2,
                    bottom: val_r.3,
                },
            );
        }
    }

    // Progress bar at bottom of summary card
    let bar_l = left_edge + 14.0;
    let bar_r = inner_r - 14.0;
    let bar_top = sum_bot - 14.0;
    let bar_bot = sum_bot - 8.0;
    unsafe {
        if let Some(tb) = pal.track.as_ref() {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bar_l,
                        top: bar_top,
                        right: bar_r,
                        bottom: bar_bot,
                    },
                    radiusX: 3.0,
                    radiusY: 3.0,
                },
                tb,
            );
        }
        if progress > 0.005 {
            let fill_w = ((bar_r - bar_l) * progress).max(6.0);
            let fill_brush = if total_mins > target_mins {
                amber_brush.as_ref().or(pal.accent.as_ref())
            } else if goal_reached {
                green_brush.as_ref().or(pal.accent.as_ref())
            } else {
                pal.accent.as_ref()
            };
            if let Some(fb) = fill_brush {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: bar_l,
                            top: bar_top,
                            right: bar_l + fill_w,
                            bottom: bar_bot,
                        },
                        radiusX: 3.0,
                        radiusY: 3.0,
                    },
                    fb,
                );
            }
        }
    }

    // =========================================================================
    // 3. ADD / EDIT TASK FORM CARD
    // =========================================================================
    let form_top = sum_bot + 8.0;
    let form_bot = form_top + 150.0;
    let form_rect = D2D_RECT_F {
        left: left_edge,
        top: form_top,
        right: inner_r,
        bottom: form_bot,
    };
    unsafe {
        draw_card(rt, form_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let form_in_l = left_edge + 12.0;
    let form_in_r = inner_r - 12.0;
    let form_hdr_top = form_top + 8.0;
    let form_hdr_bot = form_hdr_top + 22.0;

    let form_title = if st.dlog_editing_id.is_some() {
        "Edit Task"
    } else {
        "Add Task"
    };
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                form_title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: form_in_l,
                    top: form_hdr_top,
                    right: form_in_l + 110.0,
                    bottom: form_hdr_bot,
                },
            );
        }
    }

    // Mode segmented pill: [From – To] [Duration]
    let seg_w = 144.0;
    let seg_l = form_in_r - seg_w;
    let seg_mid = seg_l + seg_w * 0.5;
    let range_r = (
        seg_l + 2.0,
        form_hdr_top + 1.0,
        seg_mid - 1.0,
        form_hdr_bot - 1.0,
    );
    let dur_r = (
        seg_mid + 1.0,
        form_hdr_top + 1.0,
        form_in_r - 2.0,
        form_hdr_bot - 1.0,
    );
    let range_idx = st.push_hit(range_r, HitId::DailyLogModeRange);
    let dur_idx = st.push_hit(dur_r, HitId::DailyLogModeDuration);

    unsafe {
        if let Some(tb) = pal.track.as_ref() {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: seg_l,
                        top: form_hdr_top,
                        right: form_in_r,
                        bottom: form_hdr_bot,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                tb,
            );
        }
        for (active, hovered, rect, lbl) in [
            (
                st.dlog_input_mode == DailyLogInputMode::Range,
                st.hovered_hit == Some(range_idx),
                range_r,
                "From – To",
            ),
            (
                st.dlog_input_mode == DailyLogInputMode::Duration,
                st.hovered_hit == Some(dur_idx),
                dur_r,
                "Duration",
            ),
        ] {
            if active {
                if let Some(ab) = pal.accent.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.0,
                                top: rect.1,
                                right: rect.2,
                                bottom: rect.3,
                            },
                            radiusX: 5.5,
                            radiusY: 5.5,
                        },
                        ab,
                    );
                }
            } else if hovered {
                if let Some(hb) = pal.hover.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: rect.0,
                                top: rect.1,
                                right: rect.2,
                                bottom: rect.3,
                            },
                            radiusX: 5.5,
                            radiusY: 5.5,
                        },
                        hb,
                    );
                }
            }
            let fg = if active {
                pal.accent_fg.as_ref()
            } else {
                pal.ts.as_ref()
            };
            if let Some(b) = fg {
                draw_text(
                    rt,
                    lbl,
                    &st.tiny_fmt,
                    b,
                    D2D_RECT_F {
                        left: rect.0,
                        top: rect.1,
                        right: rect.2,
                        bottom: rect.3,
                    },
                );
            }
        }
    }

    let selection_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.34)), None)
            .ok()
    };
    let sub_fmt_ref = st.sub_fmt.clone();
    let d2d_ref = st.d2d.clone();
    let field_brushes = TextFieldPaintBrushes {
        bg: input_bg.as_ref(),
        border: pal.border.as_ref(),
        hover_border: pal.ts.as_ref(),
        focus_border: accent_ring.as_ref().or(pal.accent.as_ref()),
        text: pal.tp.as_ref(),
        placeholder: placeholder_brush.as_ref(),
        selection: selection_brush.as_ref(),
        caret: pal.accent.as_ref().or(pal.tp.as_ref()),
    };
    let paint_input = |rt: &ID2D1HwndRenderTarget,
                       rect: (f32, f32, f32, f32),
                       field: &mut TextFieldState,
                       placeholder: &str,
                       focused: bool,
                       hovered: bool| unsafe {
        paint_text_field(
            rt,
            &d2d_ref,
            &sub_fmt_ref,
            rect,
            7.0,
            field,
            placeholder,
            focused,
            hovered,
            &field_brushes,
        );
    };

    // Description input
    let desc_r = (form_in_l, form_hdr_bot + 8.0, form_in_r, form_hdr_bot + 38.0);
    st.dlog_field_rects[DailyLogField::Description.index()] = desc_r;
    let desc_idx = st.push_hit(desc_r, HitId::DailyLogFocus(DailyLogField::Description));
    let desc_focused = st.dlog_input_active && st.dlog_focus == DailyLogField::Description;
    let desc_hovered = st.hovered_hit == Some(desc_idx);
    paint_input(
        rt,
        desc_r,
        &mut st.dlog_desc_input,
        "What did you work on?",
        desc_focused,
        desc_hovered,
    );

    // Time inputs row
    let time_top = desc_r.3 + 8.0;
    let time_bot = time_top + 30.0;
    let preview_w = 84.0;
    let preview_r = D2D_RECT_F {
        left: form_in_r - preview_w,
        top: time_top,
        right: form_in_r,
        bottom: time_bot,
    };

    let parsed_preview = resolve_daily_log_form_duration(
        st.dlog_input_mode,
        st.dlog_from_input.as_str(),
        st.dlog_to_input.as_str(),
        st.dlog_dur_input.as_str(),
    );

    if st.dlog_input_mode == DailyLogInputMode::Range {
        let avail_w = (preview_r.left - 8.0) - form_in_l;
        let field_w = (avail_w - 16.0) * 0.5;
        let from_r = (form_in_l, time_top, form_in_l + field_w, time_bot);
        let to_r = (from_r.2 + 16.0, time_top, from_r.2 + 16.0 + field_w, time_bot);
        st.dlog_field_rects[DailyLogField::From.index()] = from_r;
        st.dlog_field_rects[DailyLogField::To.index()] = to_r;
        let from_idx = st.push_hit(from_r, HitId::DailyLogFocus(DailyLogField::From));
        let to_idx = st.push_hit(to_r, HitId::DailyLogFocus(DailyLogField::To));
        let from_focused = st.dlog_input_active && st.dlog_focus == DailyLogField::From;
        let from_hovered = st.hovered_hit == Some(from_idx);
        let to_focused = st.dlog_input_active && st.dlog_focus == DailyLogField::To;
        let to_hovered = st.hovered_hit == Some(to_idx);
        paint_input(
            rt,
            from_r,
            &mut st.dlog_from_input,
            "From (09:00)",
            from_focused,
            from_hovered,
        );
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "–",
                    &st.center_fmt,
                    sb,
                    D2D_RECT_F {
                        left: from_r.2,
                        top: time_top,
                        right: to_r.0,
                        bottom: time_bot,
                    },
                );
            }
        }
        paint_input(
            rt,
            to_r,
            &mut st.dlog_to_input,
            "To (10:15)",
            to_focused,
            to_hovered,
        );
    } else {
        let dur_in_r = (form_in_l, time_top, preview_r.left - 8.0, time_bot);
        st.dlog_field_rects[DailyLogField::Duration.index()] = dur_in_r;
        let dur_in_idx = st.push_hit(dur_in_r, HitId::DailyLogFocus(DailyLogField::Duration));
        let dur_focused = st.dlog_input_active && st.dlog_focus == DailyLogField::Duration;
        let dur_hovered = st.hovered_hit == Some(dur_in_idx);
        paint_input(
            rt,
            dur_in_r,
            &mut st.dlog_dur_input,
            "Duration (e.g. 1h 14m, 45m)",
            dur_focused,
            dur_hovered,
        );
    }

    // Calculated duration preview badge
    unsafe {
        let rr = D2D1_ROUNDED_RECT {
            rect: preview_r,
            radiusX: 7.0,
            radiusY: 7.0,
        };
        if let Some(bg) = if parsed_preview.is_some() {
            accent_soft.as_ref()
        } else {
            pal.track.as_ref()
        } {
            rt.FillRoundedRectangle(&rr, bg);
        }
        let preview_txt = match parsed_preview {
            Some((_, _, mins)) => format!("= {}", format_duration(mins)),
            None => "= --".to_string(),
        };
        let fg = if parsed_preview.is_some() {
            pal.accent.as_ref().or(pal.tp.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(b) = fg {
            draw_text(rt, &preview_txt, &st.center_fmt, b, preview_r);
        }
    }

    // Bottom action row of form
    let act_top = time_bot + 8.0;
    let act_bot = act_top + 28.0;
    let submit_w = if st.dlog_editing_id.is_some() { 68.0 } else { 86.0 };
    let submit_r = (form_in_r - submit_w, act_top, form_in_r, act_bot);
    let submit_idx = st.push_hit(submit_r, HitId::DailyLogSubmit);

    let cancel_left = if st.dlog_editing_id.is_some() {
        let cancel_r = (submit_r.0 - 62.0, act_top, submit_r.0 - 6.0, act_bot);
        let cancel_idx = st.push_hit(cancel_r, HitId::DailyLogCancelEdit);
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: cancel_r.0,
                    top: cancel_r.1,
                    right: cancel_r.2,
                    bottom: cancel_r.3,
                },
                radiusX: 7.0,
                radiusY: 7.0,
            };
            if let Some(bg) = if st.hovered_hit == Some(cancel_idx) {
                pal.hover.as_ref()
            } else {
                pal.track.as_ref()
            } {
                rt.FillRoundedRectangle(&rr, bg);
            }
            if let Some(pb) = pal.tp.as_ref() {
                draw_text(rt, "Cancel", &st.tiny_fmt, pb, rr.rect);
            }
        }
        cancel_r.0 - 8.0
    } else {
        submit_r.0 - 8.0
    };

    if let Some(err) = st.dlog_error.as_deref() {
        if let Some(db) = danger_brush.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    err,
                    &st.sub_fmt,
                    db,
                    D2D_RECT_F {
                        left: form_in_l,
                        top: act_top,
                        right: cancel_left,
                        bottom: act_bot,
                    },
                );
            }
        }
    } else if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Tab next field · Enter to save",
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: form_in_l,
                    top: act_top,
                    right: cancel_left,
                    bottom: act_bot,
                },
            );
        }
    }

    let submit_hovered = st.hovered_hit == Some(submit_idx);
    let submit_bg = if submit_hovered {
        unsafe {
            rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.88)), None)
                .ok()
        }
    } else {
        None
    };
    if let Some(ab) = submit_bg.as_ref().or(pal.accent.as_ref()) {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: submit_r.0,
                        top: submit_r.1,
                        right: submit_r.2,
                        bottom: submit_r.3,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                ab,
            );
        }
    }
    if let Some(fg) = pal.accent_fg.as_ref() {
        let lbl = if st.dlog_editing_id.is_some() {
            "Save"
        } else {
            "+ Add Task"
        };
        unsafe {
            draw_text(
                rt,
                lbl,
                &st.center_fmt,
                fg,
                D2D_RECT_F {
                    left: submit_r.0,
                    top: submit_r.1,
                    right: submit_r.2,
                    bottom: submit_r.3,
                },
            );
        }
    }

    // =========================================================================
    // 4. TASK LIST SECTION (scrollable, up to 5 visible rows)
    // =========================================================================
    let list_hdr_top = form_bot + 10.0;
    let list_hdr_bot = list_hdr_top + 18.0;
    let count = entries.len();
    let visible_slots = 5usize;
    let max_scroll = count.saturating_sub(visible_slots);
    if st.dlog_scroll > max_scroll {
        st.dlog_scroll = max_scroll;
    }

    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                &format!("TASKS ({count})"),
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: left_edge + 4.0,
                    top: list_hdr_top,
                    right: left_edge + 180.0,
                    bottom: list_hdr_bot,
                },
            );
            if count > visible_slots {
                let first = st.dlog_scroll + 1;
                let last = (st.dlog_scroll + visible_slots).min(count);
                draw_text(
                    rt,
                    &format!("{first}–{last} of {count}"),
                    &st.right_fmt,
                    sb,
                    D2D_RECT_F {
                        left: inner_r - 120.0,
                        top: list_hdr_top,
                        right: inner_r - 4.0,
                        bottom: list_hdr_bot,
                    },
                );
            }
        }
    }

    let list_top = list_hdr_bot + 6.0;
    if entries.is_empty() {
        let empty_rect = D2D_RECT_F {
            left: left_edge,
            top: list_top,
            right: inner_r,
            bottom: (h - pad).max(list_top + 92.0),
        };
        unsafe {
            draw_card(rt, empty_rect, pal.card.as_ref(), pal.border.as_ref());
            if let Some(pb) = pal.tp.as_ref() {
                draw_text(
                    rt,
                    "No tasks logged for this day",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: empty_rect.left + 16.0,
                        top: empty_rect.top + 56.0,
                        right: empty_rect.right - 16.0,
                        bottom: empty_rect.top + 78.0,
                    },
                );
            }
            if let Some(sb) = pal.ts.as_ref() {
                draw_text(
                    rt,
                    "Log with From–To time or duration (e.g. 1h 14m).",
                    &st.tiny_fmt,
                    sb,
                    D2D_RECT_F {
                        left: empty_rect.left + 16.0,
                        top: empty_rect.top + 80.0,
                        right: empty_rect.right - 16.0,
                        bottom: empty_rect.top + 100.0,
                    },
                );
            }
        }
        return;
    }

    let row_h = 46.0;
    let row_gap = 6.0;
    for (slot, entry) in entries
        .iter()
        .skip(st.dlog_scroll)
        .take(visible_slots)
        .enumerate()
    {
        let top = list_top + (slot as f32) * (row_h + row_gap);
        let bot = top + row_h;
        if bot > h - pad + 2.0 {
            break;
        }
        let card_r = D2D_RECT_F {
            left: left_edge,
            top,
            right: inner_r,
            bottom: bot,
        };
        let is_editing = st.dlog_editing_id == Some(entry.id);
        let card_border = if is_editing {
            accent_ring.as_ref().or(pal.border.as_ref())
        } else {
            pal.border.as_ref()
        };
        unsafe {
            draw_card(rt, card_r, pal.card.as_ref(), card_border);
            if let Some(ab) = pal.accent.as_ref() {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: left_edge + 8.0,
                            top: top + 9.0,
                            right: left_edge + 11.0,
                            bottom: bot - 9.0,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    },
                    ab,
                );
            }
        }

        let del_r = (inner_r - 28.0, top + 10.0, inner_r - 6.0, bot - 10.0);
        let edit_r = (del_r.0 - 24.0, top + 10.0, del_r.0 - 2.0, bot - 10.0);
        let edit_idx = st.push_hit(edit_r, HitId::DailyLogEdit(entry.id));
        let del_idx = st.push_hit(del_r, HitId::DailyLogDelete(entry.id));

        let dur_lbl = format_duration(entry.duration_minutes);
        let dur_w = (dur_lbl.chars().count() as f32 * 6.0 + 14.0).clamp(44.0, 72.0);
        let dur_r = D2D_RECT_F {
            left: edit_r.0 - dur_w - 6.0,
            top: top + 12.0,
            right: edit_r.0 - 6.0,
            bottom: bot - 12.0,
        };
        unsafe {
            if let Some(asb) = accent_soft.as_ref() {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: dur_r,
                        radiusX: 6.0,
                        radiusY: 6.0,
                    },
                    asb,
                );
            }
            if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
                draw_text(rt, &dur_lbl, &st.tiny_fmt, ab, dur_r);
            }
        }

        let text_r = dur_r.left - 8.0;
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    &entry.description,
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: left_edge + 18.0,
                        top: top + 5.0,
                        right: text_r,
                        bottom: top + 24.0,
                    },
                );
            }
        }
        let sub_lbl = entry
            .time_range_label()
            .unwrap_or_else(|| "Duration entry".to_string());
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    &sub_lbl,
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: left_edge + 18.0,
                        top: top + 24.0,
                        right: text_r,
                        bottom: bot - 4.0,
                    },
                );
            }
        }

        for (idx, rect, glyph, is_del) in [
            (edit_idx, edit_r, '\u{E70F}', false),
            (del_idx, del_r, '\u{E74D}', true),
        ] {
            let hov = st.hovered_hit == Some(idx);
            if hov {
                if let Some(hb) = pal.hover.as_ref() {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: rect.0,
                                    top: rect.1,
                                    right: rect.2,
                                    bottom: rect.3,
                                },
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            hb,
                        );
                    }
                }
            }
            let glyph_brush = if is_del && hov {
                danger_brush.as_ref()
            } else {
                pal.ts.as_ref()
            };
            if let Some(b) = glyph_brush {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        b,
                        glyph,
                        D2D_RECT_F {
                            left: rect.0,
                            top: rect.1,
                            right: rect.2,
                            bottom: rect.3,
                        },
                    );
                }
            }
        }
    }
}
