use super::*;
use crate::todo::{TodoFilter, TodoPriority};

const TODO_ROW_H: f32 = 40.0;
const TODO_ROW_GAP: f32 = 6.0;

/// Paints the vertical column divider and the top segmented tab bar (`Daily Log` | `To-Do`)
/// in the right column of the unified Calendar flyout. Returns the `top_y` where panel content starts.
pub(super) unsafe fn paint_cal_right_tabs(
    rt: &ID2D1HwndRenderTarget,
    st: &mut FlyoutState,
    x0: f32,
) -> f32 {
    let right_edge = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let left_edge = x0 + pad;
    let inner_r = right_edge - pad;
    let pal = unsafe { make_palette(rt, st.tokens) };

    // Subtle vertical divider separating Calendar (left) and Right Hub (right)
    if let Some(bd) = pal.border.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: x0, y: 14.0 },
                D2D_POINT_2F { x: x0, y: h - 14.0 },
                bd,
                0.85,
                None,
            );
        }
    }

    let tab_top = pad;
    let tab_h = 30.0;
    let tab_bot = tab_top + tab_h;
    let bar_rect = D2D_RECT_F {
        left: left_edge,
        top: tab_top,
        right: inner_r,
        bottom: tab_bot,
    };

    // Container pill background
    if let Some(cb) = pal.card.as_ref() {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bar_rect,
                    radiusX: 9.0,
                    radiusY: 9.0,
                },
                cb,
            );
        }
    }
    if let Some(bd) = pal.border.as_ref() {
        unsafe {
            rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: bar_rect,
                    radiusX: 9.0,
                    radiusY: 9.0,
                },
                bd,
                0.85,
                None,
            );
        }
    }

    let accent_soft = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.20)), None)
            .ok()
    };
    let active_todos = st.todo.active_count();
    let todo_label = if active_todos > 0 {
        format!("To-Do ({active_todos})")
    } else {
        "To-Do".to_string()
    };

    let inner_pad = 3.0;
    let seg_w = ((inner_r - left_edge) - inner_pad * 2.0 - 4.0) / 2.0;
    let tabs = [
        (CalRightTab::DailyLog, "Daily Log".to_string()),
        (CalRightTab::Todo, todo_label),
    ];

    for (i, (tab, label)) in tabs.iter().enumerate() {
        let l = left_edge + inner_pad + (i as f32) * (seg_w + 4.0);
        let r = l + seg_w;
        let t = tab_top + inner_pad;
        let b = tab_bot - inner_pad;
        let hit_r = (l, t, r, b);
        let idx = st.push_hit(hit_r, HitId::CalRightTab(*tab));
        let is_active = st.cal_right_tab == *tab;

        let bg = if is_active {
            accent_soft.as_ref()
        } else if st.hovered_hit == Some(idx) {
            pal.hover.as_ref()
        } else {
            None
        };
        if let Some(brush) = bg {
            unsafe {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: l,
                            top: t,
                            right: r,
                            bottom: b,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    },
                    brush,
                );
            }
        }
        let fg = if is_active {
            pal.accent.as_ref().or(pal.tp.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(brush) = fg {
            unsafe {
                draw_text(
                    rt,
                    label,
                    &st.center_fmt,
                    brush,
                    D2D_RECT_F {
                        left: l,
                        top: t,
                        right: r,
                        bottom: b,
                    },
                );
            }
        }
    }

    tab_bot + 10.0
}

/// Paints the To-Do List panel in the right column of the unified Calendar flyout.
pub(super) unsafe fn paint_todo_panel(
    rt: &ID2D1HwndRenderTarget,
    st: &mut FlyoutState,
    x0: f32,
    top_y: f32,
) {
    let right_edge = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let left_edge = x0 + pad;
    let inner_r = right_edge - pad;
    let pal = unsafe { make_palette(rt, st.tokens) };

    let accent_soft = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.18)), None)
            .ok()
    };
    let accent_ring = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.75)), None)
            .ok()
    };
    let high_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFFEF4444)), None)
            .ok()
    };
    let high_soft = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_argb(0xFFEF4444).with_alpha(0.18)),
            None,
        )
        .ok()
    };
    let low_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFF22C55E)), None)
            .ok()
    };
    let low_soft = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_argb(0xFF22C55E).with_alpha(0.16)),
            None,
        )
        .ok()
    };
    let input_bg = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(if st.tokens.is_dark {
                ColorRgba::from_rgba_u8(0, 0, 0, 68)
            } else {
                ColorRgba::from_rgba_u8(255, 255, 255, 178)
            }),
            None,
        )
        .ok()
    };
    let white_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(ColorRgba::from_argb(0xFFFFFFFF)), None)
            .ok()
    };

    // 1. Sub-header
    let hdr_top = top_y;
    let hdr_bot = hdr_top + 24.0;
    if let Some(ab) = pal.accent.as_ref().or(pal.tp.as_ref()) {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                ab,
                '\u{E73A}',
                D2D_RECT_F {
                    left: left_edge + 2.0,
                    top: hdr_top,
                    right: left_edge + 20.0,
                    bottom: hdr_bot,
                },
            );
        }
    }
    if let Some(tp) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Tasks",
                &st.title_fmt,
                tp,
                D2D_RECT_F {
                    left: left_edge + 24.0,
                    top: hdr_top,
                    right: inner_r - 110.0,
                    bottom: hdr_bot,
                },
            );
        }
    }

    let active_count = st.todo.active_count();
    let count_label = if active_count == 0 {
        "All done".to_string()
    } else if active_count == 1 {
        "1 remaining".to_string()
    } else {
        format!("{active_count} remaining")
    };
    if let Some(ts) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                &count_label,
                &st.right_fmt,
                ts,
                D2D_RECT_F {
                    left: inner_r - 110.0,
                    top: hdr_top + 1.0,
                    right: inner_r,
                    bottom: hdr_bot,
                },
            );
        }
    }

    // 2. Quick-Add Input Row
    let input_top = hdr_bot + 8.0;
    let input_h = 34.0;
    let input_bot = input_top + input_h;
    let add_btn_w = 34.0;
    let prio_btn_w = 56.0;
    let input_right = inner_r - add_btn_w - prio_btn_w - 12.0;

    let input_rect = (left_edge, input_top, input_right, input_bot);
    st.todo_input_rect = input_rect;
    let input_hit_idx = st.push_hit(input_rect, HitId::TodoFocusInput);

    let selection_brush = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(0.34)), None)
            .ok()
    };
    let placeholder_brush = unsafe {
        rt.CreateSolidColorBrush(
            &to_d2d_color(st.tokens.text_secondary.with_alpha(0.55)),
            None,
        )
        .ok()
    };
    let field_brushes = TextFieldPaintBrushes {
        bg: input_bg.as_ref(),
        border: pal.border.as_ref(),
        hover_border: pal.ts.as_ref(),
        focus_border: accent_ring.as_ref().or(pal.accent.as_ref()),
        text: pal.tp.as_ref(),
        placeholder: placeholder_brush.as_ref().or(pal.ts.as_ref()),
        selection: selection_brush.as_ref(),
        caret: pal.accent.as_ref().or(pal.tp.as_ref()),
    };
    let ph = if st.todo_input_active {
        "Type a task, press Enter..."
    } else {
        "Add a task..."
    };
    let d2d_ref = st.d2d.clone();
    let sub_fmt_ref = st.sub_fmt.clone();
    let input_hovered = st.hovered_hit == Some(input_hit_idx);
    let input_focused = st.todo_input_active;
    unsafe {
        paint_text_field(
            rt,
            &d2d_ref,
            &sub_fmt_ref,
            input_rect,
            8.0,
            &mut st.todo_input,
            ph,
            input_focused,
            input_hovered,
            &field_brushes,
        );
    }

    // Priority cycle pill for new task
    let prio_l = input_right + 6.0;
    let prio_r = prio_l + prio_btn_w;
    let prio_rect = (prio_l, input_top, prio_r, input_bot);
    let prio_idx = st.push_hit(prio_rect, HitId::TodoCycleNewPriority);
    let (prio_bg, prio_fg) = match st.todo_new_priority {
        TodoPriority::High => (high_soft.as_ref(), high_brush.as_ref()),
        TodoPriority::Normal => (accent_soft.as_ref(), pal.accent.as_ref().or(pal.tp.as_ref())),
        TodoPriority::Low => (low_soft.as_ref(), low_brush.as_ref()),
    };
    if let Some(bg) = if st.hovered_hit == Some(prio_idx) {
        pal.hover.as_ref().or(prio_bg)
    } else {
        prio_bg
    } {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: prio_rect.0,
                        top: prio_rect.1,
                        right: prio_rect.2,
                        bottom: prio_rect.3,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                bg,
            );
        }
    }
    if let Some(fg) = prio_fg {
        unsafe {
            draw_text(
                rt,
                st.todo_new_priority.label(),
                &st.center_fmt,
                fg,
                D2D_RECT_F {
                    left: prio_rect.0,
                    top: prio_rect.1,
                    right: prio_rect.2,
                    bottom: prio_rect.3,
                },
            );
        }
    }

    // Add (+) submit button
    let add_l = prio_r + 6.0;
    let add_rect = (add_l, input_top, inner_r, input_bot);
    let add_idx = st.push_hit(add_rect, HitId::TodoSubmit);
    let can_add = !st.todo_input.as_str().trim().is_empty();
    let add_bg = if can_add {
        pal.accent.as_ref()
    } else if st.hovered_hit == Some(add_idx) {
        pal.hover.as_ref()
    } else {
        pal.card.as_ref()
    };
    if let Some(bg) = add_bg {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: add_rect.0,
                        top: add_rect.1,
                        right: add_rect.2,
                        bottom: add_rect.3,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                },
                bg,
            );
        }
    }
    if let Some(fg) = if can_add {
        white_brush.as_ref()
    } else {
        pal.ts.as_ref()
    } {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                fg,
                '\u{E710}',
                D2D_RECT_F {
                    left: add_rect.0,
                    top: add_rect.1,
                    right: add_rect.2,
                    bottom: add_rect.3,
                },
            );
        }
    }

    // 3. Filter segmented bar (All / Active / Done)
    let tab_top = input_bot + 10.0;
    let tab_h = 26.0;
    let tab_bot = tab_top + tab_h;
    let total_w = inner_r - left_edge;
    let tab_w = (total_w - 8.0) / 3.0;
    let total_count = st.todo.items.len();
    let done_count = st.todo.completed_count();
    let filters = [
        (TodoFilter::All, format!("All ({total_count})")),
        (TodoFilter::Active, format!("Active ({active_count})")),
        (TodoFilter::Done, format!("Done ({done_count})")),
    ];
    for (i, (filt, label)) in filters.iter().enumerate() {
        let l = left_edge + i as f32 * (tab_w + 4.0);
        let r = l + tab_w;
        let rect = (l, tab_top, r, tab_bot);
        let idx = st.push_hit(rect, HitId::TodoSetFilter(*filt));
        let active = st.todo_filter == *filt;
        let bg = if active {
            accent_soft.as_ref()
        } else if st.hovered_hit == Some(idx) {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        };
        if let Some(b) = bg {
            unsafe {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: l,
                            top: tab_top,
                            right: r,
                            bottom: tab_bot,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    },
                    b,
                );
            }
        }
        let fg = if active {
            pal.accent.as_ref().or(pal.tp.as_ref())
        } else {
            pal.ts.as_ref()
        };
        if let Some(f) = fg {
            unsafe {
                draw_text(
                    rt,
                    label,
                    &st.center_fmt,
                    f,
                    D2D_RECT_F {
                        left: l,
                        top: tab_top,
                        right: r,
                        bottom: tab_bot,
                    },
                );
            }
        }
    }

    // 4. Scrollable task list
    let list_top = tab_bot + 10.0;
    let footer_h = 30.0;
    let list_bot = h - footer_h - 14.0;
    let avail_h = (list_bot - list_top).max(0.0);
    let max_visible = ((avail_h + TODO_ROW_GAP) / (TODO_ROW_H + TODO_ROW_GAP)).floor() as usize;
    let max_visible = max_visible.max(1);

    let items: Vec<crate::todo::TodoItem> = st
        .todo
        .filtered_items(st.todo_filter)
        .into_iter()
        .cloned()
        .collect();
    let max_scroll = items.len().saturating_sub(max_visible);
    st.todo_scroll = st.todo_scroll.min(max_scroll);

    if items.is_empty() {
        if let Some(ts) = pal.ts.as_ref() {
            let empty_msg = match st.todo_filter {
                TodoFilter::All => "No tasks yet. Type above or use Spotlight (todo ...).",
                TodoFilter::Active => "No active tasks — all caught up!",
                TodoFilter::Done => "No completed tasks yet.",
            };
            unsafe {
                draw_text(
                    rt,
                    empty_msg,
                    &st.center_fmt,
                    ts,
                    D2D_RECT_F {
                        left: left_edge + 8.0,
                        top: list_top + 28.0,
                        right: inner_r - 8.0,
                        bottom: list_top + 76.0,
                    },
                );
            }
        }
    } else {
        for (slot, item) in items
            .iter()
            .skip(st.todo_scroll)
            .take(max_visible)
            .enumerate()
        {
            let y0 = list_top + slot as f32 * (TODO_ROW_H + TODO_ROW_GAP);
            let y1 = y0 + TODO_ROW_H;
            if y1 > list_bot + 2.0 {
                break;
            }
            let row_rect = D2D_RECT_F {
                left: left_edge,
                top: y0,
                right: inner_r,
                bottom: y1,
            };
            unsafe {
                draw_card(rt, row_rect, pal.card.as_ref(), pal.border.as_ref());
            }

            // Checkbox hit
            let cb_r = (left_edge + 6.0, y0 + 8.0, left_edge + 30.0, y1 - 8.0);
            let cb_idx = st.push_hit(cb_r, HitId::TodoToggle(item.id));
            let box_rect = D2D_RECT_F {
                left: left_edge + 10.0,
                top: y0 + 11.0,
                right: left_edge + 28.0,
                bottom: y0 + 29.0,
            };
            if item.completed {
                if let Some(ab) = pal.accent.as_ref() {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: box_rect,
                                radiusX: 5.0,
                                radiusY: 5.0,
                            },
                            ab,
                        );
                    }
                }
                if let Some(wb) = white_brush.as_ref() {
                    unsafe {
                        draw_fluent_glyph(rt, &st.icon_sm, wb, GLYPH_CHECK, box_rect);
                    }
                }
            } else if let Some(bd) = if st.hovered_hit == Some(cb_idx) {
                pal.accent.as_ref().or(pal.tp.as_ref())
            } else {
                pal.ts.as_ref()
            } {
                unsafe {
                    rt.DrawRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: box_rect,
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        bd,
                        1.4,
                        None,
                    );
                }
            }

            // Delete button on far right
            let del_r = (inner_r - 28.0, y0 + 6.0, inner_r - 4.0, y1 - 6.0);
            let del_idx = st.push_hit(del_r, HitId::TodoDelete(item.id));
            if st.hovered_hit == Some(del_idx) {
                if let Some(hb) = pal.hover.as_ref() {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: del_r.0,
                                    top: del_r.1,
                                    right: del_r.2,
                                    bottom: del_r.3,
                                },
                                radiusX: 6.0,
                                radiusY: 6.0,
                            },
                            hb,
                        );
                    }
                }
            }
            if let Some(fg) = if st.hovered_hit == Some(del_idx) {
                high_brush.as_ref().or(pal.tp.as_ref())
            } else {
                pal.ts.as_ref()
            } {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        fg,
                        GLYPH_CLOSE,
                        D2D_RECT_F {
                            left: del_r.0,
                            top: del_r.1,
                            right: del_r.2,
                            bottom: del_r.3,
                        },
                    );
                }
            }

            // Priority badge (click to cycle)
            let p_r = (inner_r - 76.0, y0 + 10.0, inner_r - 32.0, y1 - 10.0);
            let p_idx = st.push_hit(p_r, HitId::TodoCyclePriority(item.id));
            let (p_bg, p_fg) = match item.priority {
                TodoPriority::High => (high_soft.as_ref(), high_brush.as_ref()),
                TodoPriority::Normal => (accent_soft.as_ref(), pal.accent.as_ref().or(pal.ts.as_ref())),
                TodoPriority::Low => (low_soft.as_ref(), low_brush.as_ref()),
            };
            if let Some(bg) = if st.hovered_hit == Some(p_idx) {
                pal.hover.as_ref().or(p_bg)
            } else {
                p_bg
            } {
                unsafe {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: p_r.0,
                                top: p_r.1,
                                right: p_r.2,
                                bottom: p_r.3,
                            },
                            radiusX: 5.0,
                            radiusY: 5.0,
                        },
                        bg,
                    );
                }
            }
            if let Some(fg) = p_fg {
                unsafe {
                    draw_text(
                        rt,
                        item.priority.label(),
                        &st.tiny_fmt,
                        fg,
                        D2D_RECT_F {
                            left: p_r.0,
                            top: p_r.1,
                            right: p_r.2,
                            bottom: p_r.3,
                        },
                    );
                }
            }

            // Task title (clicking also toggles completion)
            let title_r = (left_edge + 34.0, y0 + 2.0, inner_r - 80.0, y1 - 2.0);
            st.push_hit(title_r, HitId::TodoToggle(item.id));
            let title_brush = if item.completed {
                pal.ts.as_ref()
            } else {
                pal.tp.as_ref()
            };
            if let Some(tb) = title_brush {
                let display_title = if item.completed {
                    format!("✓ {}", item.title)
                } else {
                    item.title.clone()
                };
                unsafe {
                    draw_text(
                        rt,
                        &display_title,
                        &st.sub_fmt,
                        tb,
                        D2D_RECT_F {
                            left: title_r.0,
                            top: title_r.1,
                            right: title_r.2,
                            bottom: title_r.3,
                        },
                    );
                }
            }
        }
    }

    // 5. Footer
    let foot_top = h - footer_h - 10.0;
    let foot_bot = h - 10.0;
    if done_count > 0 {
        let clr_r = (left_edge, foot_top, left_edge + 142.0, foot_bot);
        let clr_idx = st.push_hit(clr_r, HitId::TodoClearCompleted);
        if let Some(bg) = if st.hovered_hit == Some(clr_idx) {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        } {
            unsafe {
                rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: clr_r.0,
                            top: clr_r.1,
                            right: clr_r.2,
                            bottom: clr_r.3,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    },
                    bg,
                );
            }
        }
        if let Some(fg) = pal.ts.as_ref() {
            let lbl = format!("Clear done ({done_count})");
            unsafe {
                draw_text(
                    rt,
                    &lbl,
                    &st.center_fmt,
                    fg,
                    D2D_RECT_F {
                        left: clr_r.0,
                        top: clr_r.1,
                        right: clr_r.2,
                        bottom: clr_r.3,
                    },
                );
            }
        }
    }

    let open_r = (inner_r - 96.0, foot_top, inner_r, foot_bot);
    let open_idx = st.push_hit(open_r, HitId::TodoOpenFile);
    if let Some(bg) = if st.hovered_hit == Some(open_idx) {
        pal.hover.as_ref()
    } else {
        pal.card.as_ref()
    } {
        unsafe {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: open_r.0,
                        top: open_r.1,
                        right: open_r.2,
                        bottom: open_r.3,
                    },
                    radiusX: 7.0,
                    radiusY: 7.0,
                },
                bg,
            );
        }
    }
    if let Some(fg) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Open File",
                &st.center_fmt,
                fg,
                D2D_RECT_F {
                    left: open_r.0,
                    top: open_r.1,
                    right: open_r.2,
                    bottom: open_r.3,
                },
            );
        }
    }
}
