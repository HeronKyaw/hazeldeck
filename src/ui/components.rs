#![allow(dead_code)]

use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{DWRITE_MEASURING_MODE_NATURAL, IDWriteTextFormat};

use super::d2d::{draw_fluent_glyph, to_d2d_color};
use super::theme::{
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_CONTROL, paint_elevated_card, paint_tinted_card,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonTone {
    Primary,
    Secondary,
    Ghost,
    Danger,
}

/// Paints a grouped Fluent 2 elevated glass card with optional inset horizontal hairline dividers.
pub unsafe fn paint_card_group(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    divider_ys: &[f32],
    inset_left: f32,
    inset_right: f32,
    tokens: FluentTokens,
) {
    unsafe {
        paint_elevated_card(
            rt,
            rect,
            RADIUS_CARD,
            tokens.card_bg,
            tokens.card_border,
            tokens,
        );
        if !divider_ys.is_empty() {
            if let Ok(div_b) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.divider), None) {
                for &y in divider_ys {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: rect.left + inset_left,
                            y,
                        },
                        D2D_POINT_2F {
                            x: rect.right - inset_right,
                            y,
                        },
                        &div_b,
                        1.0,
                        None,
                    );
                }
            }
        }
    }
}

/// Paints a tactile tinted squircle icon badge with a centered `Segoe Fluent Icons` glyph.
pub unsafe fn paint_icon_badge(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    glyph: char,
    icon_fmt: &IDWriteTextFormat,
    bg: ColorRgba,
    border: Option<ColorRgba>,
    fg: ColorRgba,
) {
    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: radius,
        radiusY: radius,
    };
    unsafe {
        if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(bg), None) {
            rt.FillRoundedRectangle(&rr, &fb);
        }
        if let Some(bc) = border {
            if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(bc), None) {
                rt.DrawRoundedRectangle(&rr, &bb, 0.85, None);
            }
        }
        if let Ok(fgb) = rt.CreateSolidColorBrush(&to_d2d_color(fg), None) {
            draw_fluent_glyph(rt, icon_fmt, &fgb, glyph, rect);
        }
    }
}

/// Paints a Fluent 2 / macOS pill toggle switch with smooth track interpolation,
/// hover thumb expansion, and guaranteed contrasting thumb foreground.
pub unsafe fn paint_toggle_switch(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    anim_t: f32,
    hovered: bool,
    tokens: FluentTokens,
) {
    let t = anim_t.clamp(0.0, 1.0);
    let h = rect.bottom - rect.top;
    let w = rect.right - rect.left;
    let base_track = tokens.track_bg.blend(tokens.accent, t);
    let track_col = if hovered {
        base_track.blend(
            if tokens.is_dark {
                ColorRgba::from_rgba_u8(255, 255, 255, 255)
            } else {
                ColorRgba::from_rgba_u8(0, 0, 0, 255)
            },
            0.09,
        )
    } else {
        base_track
    };

    let border_col = tokens.input_border.blend(tokens.accent.with_alpha(0.75), t);
    let pill_rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: h * 0.5,
        radiusY: h * 0.5,
    };

    let off_thumb = if tokens.is_dark {
        ColorRgba::from_rgba_u8(232, 236, 244, 240)
    } else {
        ColorRgba::from_rgba_u8(255, 255, 255, 255)
    };
    let thumb_col = off_thumb.blend(tokens.accent_fg, t);

    let pad = 3.5;
    let base_r = (h * 0.5 - pad).max(4.0);
    let knob_r = if hovered { base_r + 0.7 } else { base_r };
    let cx = rect.left + h * 0.5 + (w - h) * t;
    let cy = rect.top + h * 0.5;

    unsafe {
        if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(track_col), None) {
            rt.FillRoundedRectangle(&pill_rr, &tb);
        }
        if let Ok(bb) = rt.CreateSolidColorBrush(&to_d2d_color(border_col), None) {
            rt.DrawRoundedRectangle(&pill_rr, &bb, 0.85, None);
        }
        // Subtle shadow beneath thumb
        if let Ok(sb) = rt.CreateSolidColorBrush(
            &to_d2d_color(tokens.shadow_color.with_alpha(tokens.shadow_color.a * 0.55)),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy + 0.9 },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &sb,
            );
        }
        if let Ok(kb) = rt.CreateSolidColorBrush(&to_d2d_color(thumb_col), None) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &kb,
            );
        }
    }
}

/// Paints a sleek 1-click segmented pill control (e.g. System | Light | Dark).
/// `rects` must have the same length as `labels`.
pub unsafe fn paint_segmented_control(
    rt: &ID2D1HwndRenderTarget,
    outer_rect: D2D_RECT_F,
    labels: &[&str],
    selected_idx: usize,
    hovered_idx: Option<usize>,
    text_fmt: &IDWriteTextFormat,
    tokens: FluentTokens,
) {
    if labels.is_empty() {
        return;
    }
    let outer_rr = D2D1_ROUNDED_RECT {
        rect: outer_rect,
        radiusX: RADIUS_CONTROL + 1.0,
        radiusY: RADIUS_CONTROL + 1.0,
    };
    unsafe {
        if let Ok(bg) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_bg), None) {
            rt.FillRoundedRectangle(&outer_rr, &bg);
        }
        if let Ok(bd) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_border), None) {
            rt.DrawRoundedRectangle(&outer_rr, &bd, 0.85, None);
        }

        let pad = 2.5;
        let inner_w = (outer_rect.right - outer_rect.left - pad * 2.0).max(1.0);
        let seg_w = inner_w / (labels.len() as f32);

        for (i, label) in labels.iter().enumerate() {
            let sl = outer_rect.left + pad + (i as f32) * seg_w;
            let sr = sl + seg_w;
            let srect = D2D_RECT_F {
                left: sl,
                top: outer_rect.top + pad,
                right: sr,
                bottom: outer_rect.bottom - pad,
            };
            let is_sel = i == selected_idx;
            let is_hov = hovered_idx == Some(i);

            if is_sel {
                paint_tinted_card(
                    rt,
                    srect,
                    RADIUS_CONTROL - 1.5,
                    tokens.accent,
                    true,
                    is_hov,
                    tokens,
                );
            } else if is_hov {
                let rr = D2D1_ROUNDED_RECT {
                    rect: srect,
                    radiusX: RADIUS_CONTROL - 1.5,
                    radiusY: RADIUS_CONTROL - 1.5,
                };
                if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None) {
                    rt.FillRoundedRectangle(&rr, &hb);
                }
            }

            let fg = if is_sel {
                tokens.accent_fg
            } else if is_hov {
                tokens.text_primary
            } else {
                tokens.text_secondary
            };
            if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg), None) {
                let u16s: Vec<u16> = label.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    text_fmt,
                    &srect,
                    &fb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
}

/// Paints a unified capsule stepper (`− | value | +`) with subtle inner hairline dividers.
pub unsafe fn paint_capsule_stepper(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    value_text: &str,
    minus_hovered: bool,
    plus_hovered: bool,
    text_fmt: &IDWriteTextFormat,
    tokens: FluentTokens,
) -> (D2D_RECT_F, D2D_RECT_F) {
    let btn_w = 28.0;
    let minus_rect = D2D_RECT_F {
        left: rect.left,
        top: rect.top,
        right: rect.left + btn_w,
        bottom: rect.bottom,
    };
    let plus_rect = D2D_RECT_F {
        left: rect.right - btn_w,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    let val_rect = D2D_RECT_F {
        left: minus_rect.right,
        top: rect.top,
        right: plus_rect.left,
        bottom: rect.bottom,
    };

    let rr = D2D1_ROUNDED_RECT {
        rect,
        radiusX: RADIUS_CONTROL,
        radiusY: RADIUS_CONTROL,
    };
    unsafe {
        if let Ok(bg) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_bg), None) {
            rt.FillRoundedRectangle(&rr, &bg);
        }

        if minus_hovered {
            let mrr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: minus_rect.left + 1.5,
                    top: minus_rect.top + 1.5,
                    right: minus_rect.right - 1.0,
                    bottom: minus_rect.bottom - 1.5,
                },
                radiusX: RADIUS_CONTROL - 1.5,
                radiusY: RADIUS_CONTROL - 1.5,
            };
            if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None) {
                rt.FillRoundedRectangle(&mrr, &hb);
            }
        }
        if plus_hovered {
            let prr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: plus_rect.left + 1.0,
                    top: plus_rect.top + 1.5,
                    right: plus_rect.right - 1.5,
                    bottom: plus_rect.bottom - 1.5,
                },
                radiusX: RADIUS_CONTROL - 1.5,
                radiusY: RADIUS_CONTROL - 1.5,
            };
            if let Ok(hb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None) {
                rt.FillRoundedRectangle(&prr, &hb);
            }
        }

        if let Ok(bd) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_border), None) {
            rt.DrawRoundedRectangle(&rr, &bd, 0.85, None);
        }
        if let Ok(dv) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.divider), None) {
            rt.DrawLine(
                D2D_POINT_2F {
                    x: minus_rect.right,
                    y: rect.top + 5.0,
                },
                D2D_POINT_2F {
                    x: minus_rect.right,
                    y: rect.bottom - 5.0,
                },
                &dv,
                1.0,
                None,
            );
            rt.DrawLine(
                D2D_POINT_2F {
                    x: plus_rect.left,
                    y: rect.top + 5.0,
                },
                D2D_POINT_2F {
                    x: plus_rect.left,
                    y: rect.bottom - 5.0,
                },
                &dv,
                1.0,
                None,
            );
        }

        if let Ok(pb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None) {
            let minus_u16: Vec<u16> = "−".encode_utf16().collect();
            let plus_u16: Vec<u16> = "+".encode_utf16().collect();
            let val_u16: Vec<u16> = value_text.encode_utf16().collect();
            rt.DrawText(
                &minus_u16,
                text_fmt,
                &minus_rect,
                &pb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            rt.DrawText(
                &val_u16,
                text_fmt,
                &val_rect,
                &pb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
            rt.DrawText(
                &plus_u16,
                text_fmt,
                &plus_rect,
                &pb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    (minus_rect, plus_rect)
}

/// Paints a Fluent 2 button with semantic tone and guaranteed foreground contrast.
pub unsafe fn paint_button(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    label: &str,
    tone: ButtonTone,
    hovered: bool,
    disabled: bool,
    text_fmt: &IDWriteTextFormat,
    tokens: FluentTokens,
) {
    let (fill, border, fg) = if disabled {
        (tokens.card_bg, Some(tokens.divider), tokens.text_secondary)
    } else {
        match tone {
            ButtonTone::Primary => {
                let bg = if hovered {
                    tokens.accent.blend(
                        ColorRgba::from_rgba_u8(255, 255, 255, 255),
                        0.12,
                    )
                } else {
                    tokens.accent
                };
                (bg, Some(tokens.accent), tokens.accent_fg)
            }
            ButtonTone::Secondary => {
                let bg = if hovered {
                    tokens.card_bg_elevated
                } else {
                    tokens.card_bg
                };
                (bg, Some(tokens.card_border), tokens.text_primary)
            }
            ButtonTone::Ghost => {
                let bg = if hovered {
                    tokens.hover_fill
                } else {
                    ColorRgba::from_rgba_u8(0, 0, 0, 0)
                };
                (
                    bg,
                    None,
                    if hovered {
                        tokens.text_primary
                    } else {
                        tokens.text_secondary
                    },
                )
            }
            ButtonTone::Danger => {
                let bg = if hovered {
                    tokens.danger.with_alpha(0.28)
                } else {
                    tokens.danger_soft
                };
                (
                    bg,
                    Some(tokens.danger.with_alpha(if hovered { 0.65 } else { 0.42 })),
                    tokens.danger,
                )
            }
        }
    };

    unsafe {
        if !disabled && tone == ButtonTone::Primary {
            paint_tinted_card(rt, rect, RADIUS_CONTROL, tokens.accent, true, hovered, tokens);
        } else if fill.a > 0.001 {
            if let Some(bd) = border {
                paint_elevated_card(rt, rect, RADIUS_CONTROL, fill, bd, tokens);
            } else {
                let rr = D2D1_ROUNDED_RECT {
                    rect,
                    radiusX: RADIUS_CONTROL,
                    radiusY: RADIUS_CONTROL,
                };
                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fill), None) {
                    rt.FillRoundedRectangle(&rr, &fb);
                }
            }
        }
        if let Ok(fgb) = rt.CreateSolidColorBrush(&to_d2d_color(fg), None) {
            let u16s: Vec<u16> = label.encode_utf16().collect();
            rt.DrawText(
                &u16s,
                text_fmt,
                &rect,
                &fgb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
}

/// Paints a soft 3-layer outer drop shadow behind floating popovers/dropdowns inside a window.
pub unsafe fn paint_popover_shadow(
    rt: &ID2D1HwndRenderTarget,
    rect: D2D_RECT_F,
    radius: f32,
    tokens: FluentTokens,
) {
    let passes = [(6.0, 4.0, 0.28), (3.5, 2.5, 0.42), (1.5, 1.0, 0.55)];
    unsafe {
        for (spread, dy, mult) in passes {
            let col = tokens.shadow_color.with_alpha(tokens.shadow_color.a * mult);
            if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(col), None) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: rect.left - spread,
                        top: rect.top - spread * 0.5 + dy,
                        right: rect.right + spread,
                        bottom: rect.bottom + spread + dy,
                    },
                    radiusX: radius + spread * 0.5,
                    radiusY: radius + spread * 0.5,
                };
                rt.FillRoundedRectangle(&rr, &sb);
            }
        }
    }
}

/// Paints a sleek, modern Liquid Glass capsule slider with slim 6 DIP track,
/// glowing accent fill, soft-shadowed crisp thumb, and hover expansion.
pub unsafe fn paint_slim_slider(
    rt: &ID2D1HwndRenderTarget,
    track_l: f32,
    track_r: f32,
    cy: f32,
    frac: f32,
    accent: ColorRgba,
    hovered: bool,
    tokens: FluentTokens,
) {
    let frac = frac.clamp(0.0, 1.0);
    let track_h = if hovered { 6.5 } else { 5.5 };
    let r = track_h * 0.5;
    let track_rr = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: track_l,
            top: cy - r,
            right: track_r,
            bottom: cy + r,
        },
        radiusX: r,
        radiusY: r,
    };

    let fill_w = ((track_r - track_l) * frac).max(0.0);
    let knob_r = if hovered { 7.2 } else { 6.2 };
    let knob_x = (track_l + fill_w).clamp(track_l + knob_r, track_r - knob_r);

    unsafe {
        if let Ok(tb) = rt.CreateSolidColorBrush(&to_d2d_color(tokens.track_bg), None) {
            rt.FillRoundedRectangle(&track_rr, &tb);
        }
        if let Ok(bd) = rt.CreateSolidColorBrush(
            &to_d2d_color(tokens.card_border.with_alpha(tokens.card_border.a * 0.75)),
            None,
        ) {
            rt.DrawRoundedRectangle(&track_rr, &bd, 0.75, None);
        }

        if fill_w > 1.5 {
            let fill_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: track_l,
                    top: cy - r,
                    right: (track_l + fill_w).max(track_l + track_h).min(track_r),
                    bottom: cy + r,
                },
                radiusX: r,
                radiusY: r,
            };
            // Subtle accent glow behind filled portion
            if let Ok(glow) = rt.CreateSolidColorBrush(
                &to_d2d_color(accent.with_alpha(if tokens.is_dark { 0.24 } else { 0.16 })),
                None,
            ) {
                let glow_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: fill_rr.rect.left,
                        top: fill_rr.rect.top - 1.5,
                        right: fill_rr.rect.right,
                        bottom: fill_rr.rect.bottom + 1.5,
                    },
                    radiusX: r + 1.5,
                    radiusY: r + 1.5,
                };
                rt.FillRoundedRectangle(&glow_rr, &glow);
            }
            if let Ok(ab) = rt.CreateSolidColorBrush(&to_d2d_color(accent), None) {
                rt.FillRoundedRectangle(&fill_rr, &ab);
            }
        }

        // Soft drop shadow beneath thumb
        if let Ok(sh) = rt.CreateSolidColorBrush(
            &to_d2d_color(tokens.shadow_color.with_alpha(tokens.shadow_color.a * 0.65)),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F {
                        x: knob_x,
                        y: cy + 1.2,
                    },
                    radiusX: knob_r + 0.6,
                    radiusY: knob_r + 0.6,
                },
                &sh,
            );
        }
        // Subtle accent halo ring around thumb
        if let Ok(ring) = rt.CreateSolidColorBrush(
            &to_d2d_color(accent.with_alpha(if hovered { 0.45 } else { 0.25 })),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: knob_x, y: cy },
                    radiusX: knob_r + 1.2,
                    radiusY: knob_r + 1.2,
                },
                &ring,
            );
        }
        // Crisp white thumb
        if let Ok(kb) = rt.CreateSolidColorBrush(
            &to_d2d_color(ColorRgba::from_rgba_u8(255, 255, 255, 255)),
            None,
        ) {
            rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: knob_x, y: cy },
                    radiusX: knob_r,
                    radiusY: knob_r,
                },
                &kb,
            );
        }
    }
}

/// Paints a minimal 4 DIP rounded overlay scrollbar thumb when content exceeds viewport height.
pub unsafe fn paint_scrollbar(
    rt: &ID2D1HwndRenderTarget,
    track_right: f32,
    viewport_top: f32,
    viewport_bottom: f32,
    scroll_y: f32,
    content_height: f32,
    tokens: FluentTokens,
) {
    let view_h = (viewport_bottom - viewport_top).max(1.0);
    if content_height <= view_h + 1.0 {
        return;
    }
    let max_scroll = (content_height - view_h).max(1.0);
    let frac = (scroll_y / max_scroll).clamp(0.0, 1.0);
    let thumb_h = ((view_h / content_height) * view_h).clamp(28.0, view_h - 16.0);
    let pad = 4.0;
    let travel = (view_h - pad * 2.0 - thumb_h).max(0.0);
    let top = viewport_top + pad + travel * frac;

    let col = if tokens.is_dark {
        ColorRgba::from_rgba_u8(255, 255, 255, 64)
    } else {
        ColorRgba::from_rgba_u8(15, 23, 42, 58)
    };
    unsafe {
        if let Ok(sb) = rt.CreateSolidColorBrush(&to_d2d_color(col), None) {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: track_right - 4.5,
                    top,
                    right: track_right - 0.5,
                    bottom: top + thumb_h,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            rt.FillRoundedRectangle(&rr, &sb);
        }
    }
}
