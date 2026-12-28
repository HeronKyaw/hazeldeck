use super::*;

pub(super) unsafe fn paint_media_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pad = 14.0;

    unsafe {
        ensure_art_bitmap(rt, st);
    }

    // Dynamic album-art-reactive accent + ambient radial glow across the entire card
    let art_color = st.art_accent.unwrap_or(st.tokens.accent);
    let mut media_tokens = st.tokens;
    media_tokens.accent = art_color;
    media_tokens.accent_fg = art_color.contrasting_fg();
    let pal = unsafe { make_palette(rt, media_tokens) };
    let accent_fg_b = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(media_tokens.accent_fg), None)
            .ok()
    };

    let art_r = D2D_RECT_F {
        left: pad,
        top: pad,
        right: pad + 52.0,
        bottom: pad + 52.0,
    };

    // Ambient album-art radial reflection washing across the glass card
    unsafe {
        let glow_stops = [
            D2D1_GRADIENT_STOP {
                position: 0.0,
                color: to_d2d_color(art_color.with_alpha(if st.tokens.is_dark { 0.34 } else { 0.24 })),
            },
            D2D1_GRADIENT_STOP {
                position: 0.45,
                color: to_d2d_color(art_color.with_alpha(if st.tokens.is_dark { 0.13 } else { 0.09 })),
            },
            D2D1_GRADIENT_STOP {
                position: 1.0,
                color: to_d2d_color(art_color.with_alpha(0.0)),
            },
        ];
        if let Ok(col) = rt.CreateGradientStopCollection(
            &glow_stops,
            D2D1_GAMMA_2_2,
            D2D1_EXTEND_MODE_CLAMP,
        ) {
            let rprops = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F {
                    x: art_r.left + 26.0,
                    y: art_r.top + 26.0,
                },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: w * 0.88,
                radiusY: h.max(220.0) * 0.85,
            };
            if let Ok(rad) = rt.CreateRadialGradientBrush(&rprops, None, &col) {
                rt.FillRectangle(
                    &D2D_RECT_F {
                        left: 0.0,
                        top: 0.0,
                        right: w,
                        bottom: h,
                    },
                    &rad,
                );
            }
        }
    }

    unsafe {
        if let Some(bmp) = st.art_bitmap.as_ref() {
            // Subtle colored halo behind the cover art
            if let Ok(halo) = rt.CreateSolidColorBrush(
                &to_d2d_color(art_color.with_alpha(if st.tokens.is_dark { 0.28 } else { 0.20 })),
                None,
            ) {
                let halo_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: art_r.left - 2.0,
                        top: art_r.top - 2.0,
                        right: art_r.right + 2.0,
                        bottom: art_r.bottom + 2.0,
                    },
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                rt.FillRoundedRectangle(&halo_rr, &halo);
            }
            let rim = rt
                .CreateSolidColorBrush(&to_d2d_color(art_color.with_alpha(0.42)), None)
                .ok();
            draw_rounded_bitmap(rt, bmp, art_r, 10.0, rim.as_ref().or(pal.border.as_ref()));
        } else {
            draw_card(
                rt,
                art_r,
                if st.now_playing.is_playing {
                    pal.accent.as_ref()
                } else {
                    pal.track.as_ref()
                },
                None,
            );
            if let Some(pb) = if st.now_playing.is_playing {
                accent_fg_b.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            } {
                draw_fluent_glyph(rt, &st.icon_md, pb, GLYPH_MUSIC, art_r);
            }
        }
    }

    let has_lyrics = st.now_playing.lyrics.is_some();
    let title_right = if has_lyrics { w - pad - 82.0 } else { w - pad };

    if has_lyrics {
        let lyr_btn = (w - pad - 74.0, pad + 10.0, w - pad, pad + 36.0);
        let lidx = st.hits.len();
        st.hits.push((lyr_btn, HitId::ToggleLyrics));
        unsafe {
            draw_card(
                rt,
                D2D_RECT_F {
                    left: lyr_btn.0,
                    top: lyr_btn.1,
                    right: lyr_btn.2,
                    bottom: lyr_btn.3,
                },
                if st.show_lyrics {
                    pal.accent.as_ref()
                } else if st.hovered_hit == Some(lidx) {
                    pal.hover.as_ref()
                } else {
                    pal.card.as_ref()
                },
                pal.border.as_ref(),
            );
            let lyr_fg = if st.show_lyrics {
                accent_fg_b.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            };
            if let Some(pb) = lyr_fg {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    pb,
                    '\u{E8D2}',
                    D2D_RECT_F {
                        left: lyr_btn.0 + 4.0,
                        top: lyr_btn.1,
                        right: lyr_btn.0 + 22.0,
                        bottom: lyr_btn.3,
                    },
                );
                draw_text(
                    rt,
                    "Lyrics",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: lyr_btn.0 + 18.0,
                        top: lyr_btn.1,
                        right: lyr_btn.2 - 4.0,
                        bottom: lyr_btn.3,
                    },
                );
            }
        }
    }

    let title = if st.now_playing.title.is_empty() {
        "Not Playing"
    } else {
        st.now_playing.title.as_str()
    };
    let sub_line = if st.now_playing.artist.is_empty() {
        if !st.now_playing.source_app.is_empty() {
            st.now_playing.source_app.clone()
        } else if st.now_playing.is_playing {
            "Playing".to_string()
        } else {
            "Paused".to_string()
        }
    } else if !st.now_playing.source_app.is_empty() {
        let clean_artist = st
            .now_playing
            .artist
            .split(" — ")
            .next()
            .unwrap_or(&st.now_playing.artist)
            .trim();
        format!("{clean_artist} · {}", st.now_playing.source_app)
    } else {
        st.now_playing.artist.clone()
    };

    if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
        unsafe {
            draw_text(
                rt,
                title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 62.0,
                    top: pad + 4.0,
                    right: title_right,
                    bottom: pad + 26.0,
                },
            );
            draw_text(
                rt,
                &sub_line,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 62.0,
                    top: pad + 28.0,
                    right: title_right,
                    bottom: pad + 48.0,
                },
            );
        }
    }

    // Live interactive progress / seek bar + elapsed / total timestamps
    let seek_top = pad + 62.0;
    let seek_l = pad;
    let seek_r = w - pad;
    let live_ms = live_playback_pos_ms(&st.now_playing);
    let dur_ms = st.now_playing.duration_ms;
    let seek_frac = if dur_ms > 0 {
        (live_ms as f32 / dur_ms as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    st.seek_bar_rect = (seek_l, seek_top - 4.0, seek_r, seek_top + 16.0);
    let seek_cy = seek_top + 5.0;
    let seek_fill_w = (seek_r - seek_l) * seek_frac;
    if let Some(tb) = pal.track.as_ref() {
        let tr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: seek_l,
                top: seek_cy - 2.0,
                right: seek_r,
                bottom: seek_cy + 2.0,
            },
            radiusX: 2.0,
            radiusY: 2.0,
        };
        unsafe {
            rt.FillRoundedRectangle(&tr, tb);
        }
    }
    if let Some(ab) = pal.accent.as_ref() {
        if seek_fill_w > 1.0 {
            let fr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: seek_l,
                    top: seek_cy - 2.0,
                    right: seek_l + seek_fill_w,
                    bottom: seek_cy + 2.0,
                },
                radiusX: 2.0,
                radiusY: 2.0,
            };
            unsafe {
                rt.FillRoundedRectangle(&fr, ab);
            }
        }
        if dur_ms > 0 {
            let thumb_r = if st.hovered_slider { 5.5 } else { 4.2 };
            unsafe {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F {
                            x: (seek_l + seek_fill_w).clamp(seek_l + 4.0, seek_r - 4.0),
                            y: seek_cy,
                        },
                        radiusX: thumb_r,
                        radiusY: thumb_r,
                    },
                    ab,
                );
            }
        }
    }
    if let Some(sb) = pal.ts.as_ref() {
        let elapsed_lbl = format_mm_ss(live_ms);
        let total_lbl = if dur_ms > 0 {
            format_mm_ss(dur_ms)
        } else {
            "--:--".to_string()
        };
        unsafe {
            draw_text(
                rt,
                &elapsed_lbl,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: seek_l,
                    top: seek_top + 11.0,
                    right: seek_l + 56.0,
                    bottom: seek_top + 25.0,
                },
            );
            draw_text(
                rt,
                &total_lbl,
                &st.right_fmt,
                sb,
                D2D_RECT_F {
                    left: seek_r - 56.0,
                    top: seek_top + 11.0,
                    right: seek_r,
                    bottom: seek_top + 25.0,
                },
            );
        }
    }

    // Centered tactile 5-button transport row: Shuffle | Prev | Play/Pause | Next | Repeat
    let cy = pad + 118.0;
    let cx = w * 0.5;
    let repeat_glyph = if st.now_playing.repeat_mode == 1 {
        '\u{E8ED}'
    } else {
        '\u{E8EE}'
    };
    let btns = [
        (
            cx - 102.0,
            14.0,
            '\u{E8B1}',
            HitId::MediaToggleShuffle,
            false,
            st.now_playing.shuffle_active,
        ),
        (cx - 54.0, 17.0, GLYPH_PREV, HitId::MediaPrev, false, false),
        (
            cx,
            21.0,
            if st.now_playing.is_playing {
                GLYPH_PAUSE
            } else {
                GLYPH_PLAY
            },
            HitId::MediaPlayPause,
            true,
            false,
        ),
        (cx + 54.0, 17.0, GLYPH_NEXT, HitId::MediaNext, false, false),
        (
            cx + 102.0,
            14.0,
            repeat_glyph,
            HitId::MediaCycleRepeat,
            false,
            st.now_playing.repeat_mode != 0,
        ),
    ];
    for (bx, rad, glyph, hit_id, primary, toggled_on) in btns {
        let r = (bx - rad, cy - rad, bx + rad, cy + rad);
        let idx = st.hits.len();
        st.hits.push((r, hit_id));
        let is_pulsing = st.pulse_hit == Some(idx) && st.pulse.value() > 0.01;
        let bg = if is_pulsing || primary {
            pal.accent.as_ref()
        } else if st.hovered_hit == Some(idx) || toggled_on {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        };
        if let Some(b) = bg {
            unsafe {
                rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: bx, y: cy },
                        radiusX: rad,
                        radiusY: rad,
                    },
                    b,
                );
            }
        }
        let btn_fg = if is_pulsing || primary {
            accent_fg_b.as_ref().or(pal.tp.as_ref())
        } else if toggled_on {
            pal.accent.as_ref().or(pal.tp.as_ref())
        } else {
            pal.tp.as_ref()
        };
        if let Some(pb) = btn_fg {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    if primary { &st.icon_md } else { &st.icon_sm },
                    pb,
                    glyph,
                    D2D_RECT_F {
                        left: r.0,
                        top: r.1,
                        right: r.2,
                        bottom: r.3,
                    },
                );
            }
        }
    }

    // Inline Volume Slider
    let vol_card = D2D_RECT_F {
        left: pad,
        top: cy + 30.0,
        right: w - pad,
        bottom: cy + 84.0,
    };
    st.hits.push((
        (vol_card.left + 6.0, vol_card.top + 16.0, vol_card.left + 36.0, vol_card.bottom - 4.0),
        HitId::MuteToggle,
    ));
    st.volume_slider_rect = (
        vol_card.left + 38.0,
        vol_card.top + 22.0,
        vol_card.right - 12.0,
        vol_card.top + 46.0,
    );
    let vol_str = if st.volume_muted {
        "Muted".to_string()
    } else {
        format!("{}%", (st.volume_level * 100.0).round() as u8)
    };
    unsafe {
        draw_card(rt, vol_card, pal.card.as_ref(), pal.border.as_ref());
        draw_slider_card(
            rt,
            st,
            vol_card,
            st.volume_slider_rect,
            "Volume",
            &vol_str,
            if st.volume_muted { 0.0 } else { st.volume_level },
            if st.volume_muted {
                GLYPH_MUTE
            } else {
                GLYPH_VOLUME
            },
            &pal,
        );
    }

    // Scrollable & Live-Synced Lyrics Card (smoothly revealed/collapsed as height animates)
    if (st.show_lyrics || h > (MEDIA_H_DIP as f32 + 16.0)) && (h - pad > vol_card.bottom + 24.0) {
        let lines = &st.now_playing.synced_lyrics;
        if !lines.is_empty() {
            let lyr_rect = D2D_RECT_F {
                left: pad,
                top: vol_card.bottom + 10.0,
                right: w - pad,
                bottom: h - pad,
            };
            unsafe {
                draw_card(rt, lyr_rect, pal.card.as_ref(), pal.border.as_ref());
            }

            let active_idx = current_lyric_index(&st.now_playing);
            let manual_override = st
                .lyrics_manual_until
                .map(|until| std::time::Instant::now() < until)
                .unwrap_or(false);

            let inner_top = lyr_rect.top + 8.0;
            let inner_bot = lyr_rect.bottom - 8.0;
            let view_h = (inner_bot - inner_top).max(24.0);
            let total = lines.len();
            let text_right = lyr_rect.right - 14.0;

            let measure_line_h = |idx: usize| -> f32 {
                let is_act = active_idx == Some(idx);
                let left_pad = if is_act { 16.0 } else { 12.0 };
                let avail_w = (text_right - (lyr_rect.left + left_pad)).max(40.0);
                let fmt = if is_act {
                    &st.lyric_active_fmt
                } else {
                    &st.lyric_sub_fmt
                };
                let u16s: Vec<u16> = lines[idx].text.encode_utf16().collect();
                let measured = unsafe {
                    st.d2d
                        .dwrite_factory
                        .CreateTextLayout(&u16s, fmt, avail_w, 240.0)
                        .ok()
                        .and_then(|layout| {
                            let mut m = DWRITE_TEXT_METRICS::default();
                            layout.GetMetrics(&mut m).ok().map(|_| m.height)
                        })
                };
                (measured.unwrap_or(16.0) + 10.0).max(24.0)
            };

            if !manual_override {
                if let Some(aidx) = active_idx {
                    // Walk backwards from active line so it sits near vertical center
                    let act_h = measure_line_h(aidx);
                    let mut budget = ((view_h - act_h) * 0.45).max(0.0);
                    let mut desired = aidx;
                    while desired > 0 {
                        let prev_h = measure_line_h(desired - 1);
                        if prev_h <= budget {
                            budget -= prev_h;
                            desired -= 1;
                        } else {
                            break;
                        }
                    }
                    st.lyrics_scroll = desired.min(total.saturating_sub(1));
                }
            } else {
                st.lyrics_scroll = st.lyrics_scroll.min(total.saturating_sub(1));
            }

            let start = st.lyrics_scroll;

            let active_bg = unsafe {
                rt.CreateSolidColorBrush(
                    &to_d2d_color(art_color.with_alpha(if st.tokens.is_dark {
                        0.22
                    } else {
                        0.15
                    })),
                    None,
                )
                .ok()
            };
            let past_fg = unsafe {
                rt.CreateSolidColorBrush(
                    &to_d2d_color(st.tokens.text_secondary.with_alpha(0.52)),
                    None,
                )
                .ok()
            };

            let clip_rect = D2D_RECT_F {
                left: lyr_rect.left + 2.0,
                top: inner_top,
                right: lyr_rect.right - 2.0,
                bottom: inner_bot,
            };
            unsafe {
                rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            }

            let mut cur_y = inner_top;
            let mut rendered_count = 0usize;
            for line_idx in start..total {
                if cur_y >= inner_bot - 6.0 {
                    break;
                }
                let is_active = active_idx == Some(line_idx);
                let is_past = active_idx.map(|a| line_idx < a).unwrap_or(false);
                let row_h = measure_line_h(line_idx);
                let ly = cur_y;
                let lb = cur_y + row_h;
                cur_y = lb;
                rendered_count += 1;

                let hit_bot = lb.min(inner_bot);
                if let Some(ts_ms) = lines[line_idx].time_ms {
                    st.hits.push((
                        (lyr_rect.left + 6.0, ly, text_right + 2.0, hit_bot),
                        HitId::MediaSeekTo(ts_ms),
                    ));
                }

                if is_active {
                    let pill = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: lyr_rect.left + 6.0,
                            top: ly + 1.0,
                            right: text_right + 2.0,
                            bottom: lb - 1.0,
                        },
                        radiusX: 7.0,
                        radiusY: 7.0,
                    };
                    if let Some(abg) = active_bg.as_ref() {
                        unsafe {
                            rt.FillRoundedRectangle(&pill, abg);
                        }
                    }
                    if let Some(ab) = pal.accent.as_ref() {
                        let bar = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: lyr_rect.left + 8.0,
                                top: ly + 5.0,
                                right: lyr_rect.left + 10.5,
                                bottom: lb - 5.0,
                            },
                            radiusX: 1.2,
                            radiusY: 1.2,
                        };
                        unsafe {
                            rt.FillRoundedRectangle(&bar, ab);
                        }
                    }
                }

                let brush = if is_active {
                    pal.tp.as_ref()
                } else if is_past {
                    past_fg.as_ref().or(pal.ts.as_ref())
                } else {
                    pal.ts.as_ref()
                };
                let fmt = if is_active {
                    &st.lyric_active_fmt
                } else {
                    &st.lyric_sub_fmt
                };
                if let Some(b) = brush {
                    unsafe {
                        draw_text(
                            rt,
                            &lines[line_idx].text,
                            fmt,
                            b,
                            D2D_RECT_F {
                                left: lyr_rect.left + if is_active { 16.0 } else { 12.0 },
                                top: ly + 4.5,
                                right: text_right,
                                bottom: lb - 4.0,
                            },
                        );
                    }
                }
            }

            unsafe {
                rt.PopAxisAlignedClip();
            }

            // Crisp scrollbar thumb
            let has_scroll = start > 0 || (start + rendered_count) < total;
            if has_scroll {
                let track_top = inner_top + 2.0;
                let track_h = (inner_bot - 2.0 - track_top).max(24.0);
                let visible_est = rendered_count.max(1);
                let thumb_h = (track_h * (visible_est as f32 / total.max(1) as f32)).clamp(20.0, track_h);
                let max_sc = total.saturating_sub(1).max(1) as f32;
                let frac = (start as f32 / max_sc).clamp(0.0, 1.0);
                let thumb_top = track_top + frac * (track_h - thumb_h);
                if let Some(sb) = pal.ts.as_ref() {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: lyr_rect.right - 7.0,
                            top: thumb_top,
                            right: lyr_rect.right - 3.5,
                            bottom: thumb_top + thumb_h,
                        },
                        radiusX: 1.75,
                        radiusY: 1.75,
                    };
                    unsafe {
                        rt.FillRoundedRectangle(&rr, sb);
                    }
                }
            }
        }
    }
}

