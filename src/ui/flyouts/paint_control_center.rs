use super::*;

pub(super) unsafe fn paint_control_center(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };

    let pad = 12.0;
    let gap = 10.0;
    let half_w = (w - pad * 2.0 - gap) * 0.5;

    // 1. Top-Left Card: Manageable Connectivity (Wi-Fi, Bluetooth, VPN)
    let conn_rect = D2D_RECT_F {
        left: pad,
        top: pad,
        right: pad + half_w,
        bottom: pad + 136.0,
    };
    unsafe {
        draw_card(rt, conn_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let wifi_sub = if st.connectivity.wifi_connected && !st.connectivity.wifi_ssid.is_empty() {
        st.connectivity.wifi_ssid.clone()
    } else if st.connectivity.wifi_connected {
        "Connected".to_string()
    } else if st.connectivity.wifi_radio_on {
        "On".to_string()
    } else {
        "Off".to_string()
    };
    let bt_sub = if st.connectivity.bluetooth_on {
        "On".to_string()
    } else {
        "Off".to_string()
    };
    let vpn_sub = st
        .connectivity
        .vpn_profiles
        .iter()
        .find(|v| v.connected)
        .map(|v| v.name.clone())
        .unwrap_or_else(|| {
            if st.connectivity.vpn_profiles.is_empty() {
                "Configure".to_string()
            } else {
                format!("{} saved", st.connectivity.vpn_profiles.len())
            }
        });

    let rows = [
        (
            if st.connectivity.wifi_radio_on {
                GLYPH_WIFI
            } else {
                GLYPH_WIFI_OFF
            },
            "Wi-Fi",
            wifi_sub,
            st.connectivity.wifi_radio_on,
            HitId::WifiRadioToggle,
            HitId::OpenWifiSubpage,
        ),
        (
            GLYPH_BT,
            "Bluetooth",
            bt_sub,
            st.connectivity.bluetooth_on,
            HitId::BluetoothToggle,
            HitId::OpenBluetoothSubpage,
        ),
        (
            GLYPH_VPN,
            "VPN",
            vpn_sub,
            st.connectivity.vpn_connected,
            HitId::OpenVpnSubpage,
            HitId::OpenVpnSubpage,
        ),
    ];

    for (i, (glyph, name, sub, active, icon_hit, row_hit)) in rows.into_iter().enumerate() {
        let ry = conn_rect.top + 8.0 + (i as f32) * 41.0;
        let circle_r = (conn_rect.left + 8.0, ry + 2.0, conn_rect.left + 38.0, ry + 34.0);
        let body_r = (conn_rect.left + 40.0, ry + 2.0, conn_rect.right - 6.0, ry + 34.0);

        let icon_idx = st.hits.len();
        st.hits.push((circle_r, icon_hit));
        let body_idx = st.hits.len();
        st.hits.push((body_r, row_hit));

        if st.hovered_hit == Some(body_idx) {
            if let Some(hb) = pal.hover.as_ref() {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: conn_rect.left + 6.0,
                        top: ry,
                        right: conn_rect.right - 6.0,
                        bottom: ry + 36.0,
                    },
                    radiusX: 8.0,
                    radiusY: 8.0,
                };
                unsafe {
                    rt.FillRoundedRectangle(&rr, hb);
                }
            }
        }

        let cx = conn_rect.left + 23.0;
        let cy = ry + 18.0;
        let circle_fill = if active {
            st.tokens.accent
        } else if st.hovered_hit == Some(icon_idx) {
            st.tokens.hover_fill
        } else {
            st.tokens.track_bg
        };
        unsafe {
            paint_glowing_circle(
                rt,
                cx,
                cy,
                13.5,
                circle_fill,
                if active { Some(st.tokens.accent) } else { None },
                st.tokens.is_dark,
            );
        }
        if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
            let icon_fg = if active {
                pal.accent_fg.as_ref().unwrap_or(pb)
            } else {
                pb
            };
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    icon_fg,
                    glyph,
                    D2D_RECT_F {
                        left: cx - 12.0,
                        top: cy - 12.0,
                        right: cx + 12.0,
                        bottom: cy + 12.0,
                    },
                );
                draw_text(
                    rt,
                    name,
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: conn_rect.left + 44.0,
                        top: ry + 1.0,
                        right: conn_rect.right - 22.0,
                        bottom: ry + 19.0,
                    },
                );
                draw_text(
                    rt,
                    &sub,
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: conn_rect.left + 44.0,
                        top: ry + 17.0,
                        right: conn_rect.right - 22.0,
                        bottom: ry + 34.0,
                    },
                );
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    sb,
                    GLYPH_CHEVRON_R,
                    D2D_RECT_F {
                        left: conn_rect.right - 22.0,
                        top: ry + 6.0,
                        right: conn_rect.right - 8.0,
                        bottom: ry + 30.0,
                    },
                );
            }
        }
    }

    // 2. Top-Right Quick Toggle Tiles: Row 0 = Airplane + Theme, Row 1 = Do Not Disturb
    let right_x = pad + half_w + gap;
    let tile_w = (half_w - 8.0) * 0.5;
    let tile_h = (136.0 - 8.0) * 0.5;
    let top_tiles = [
        (
            0,
            GLYPH_AIRPLANE,
            "Airplane",
            st.connectivity.airplane_mode,
            HitId::ToggleAirplaneMode,
        ),
        (
            1,
            GLYPH_THEME,
            if st.tokens.is_dark { "Dark" } else { "Light" },
            st.tokens.is_dark,
            HitId::ToggleTheme,
        ),
    ];
    for (col, glyph, label, active, hit_id) in top_tiles {
        let l = right_x + (col as f32) * (tile_w + 8.0);
        let t = pad;
        let rect = D2D_RECT_F {
            left: l,
            top: t,
            right: l + tile_w,
            bottom: t + tile_h,
        };
        let idx = st.hits.len();
        st.hits.push(((l, t, l + tile_w, t + tile_h), hit_id));
        let is_hov = st.hovered_hit == Some(idx);
        unsafe {
            paint_tinted_card(
                rt,
                rect,
                RADIUS_CARD,
                st.tokens.accent,
                active,
                is_hov,
                st.tokens,
            );
            if let Some(pb) = if active {
                pal.accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            } {
                draw_fluent_glyph(
                    rt,
                    &st.icon_md,
                    pb,
                    glyph,
                    D2D_RECT_F {
                        left: l,
                        top: t + 10.0,
                        right: l + tile_w,
                        bottom: t + 34.0,
                    },
                );
                draw_text(
                    rt,
                    label,
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: l + 2.0,
                        top: t + 36.0,
                        right: l + tile_w - 2.0,
                        bottom: t + tile_h - 6.0,
                    },
                );
            }
        }
    }

    // Row 1: Full-width Do Not Disturb tile
    let dnd_t = pad + tile_h + 8.0;
    let dnd_rect = D2D_RECT_F {
        left: right_x,
        top: dnd_t,
        right: right_x + half_w,
        bottom: dnd_t + tile_h,
    };
    let dnd_idx = st.hits.len();
    st.hits.push((
        (dnd_rect.left, dnd_rect.top, dnd_rect.right, dnd_rect.bottom),
        HitId::NotifToggleDnd,
    ));
    let dnd_on = st.notifications.do_not_disturb;
    let dnd_hov = st.hovered_hit == Some(dnd_idx);
    unsafe {
        paint_tinted_card(
            rt,
            dnd_rect,
            RADIUS_CARD,
            st.tokens.accent,
            dnd_on,
            dnd_hov,
            st.tokens,
        );
        if let Some(pb) = if dnd_on {
            pal.accent_fg.as_ref().or(pal.tp.as_ref())
        } else {
            pal.tp.as_ref()
        } {
            draw_fluent_glyph(
                rt,
                &st.icon_md,
                pb,
                if dnd_on { GLYPH_BELL_OFF } else { GLYPH_BELL },
                D2D_RECT_F {
                    left: dnd_rect.left + 10.0,
                    top: dnd_rect.top,
                    right: dnd_rect.left + 38.0,
                    bottom: dnd_rect.bottom,
                },
            );
            draw_text(
                rt,
                "Do Not Disturb",
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: dnd_rect.left + 42.0,
                    top: dnd_rect.top + 12.0,
                    right: dnd_rect.right - 8.0,
                    bottom: dnd_rect.top + 32.0,
                },
            );
        }
        if let Some(sb) = if dnd_on {
            pal.accent_fg.as_ref().or(pal.tp.as_ref())
        } else {
            pal.ts.as_ref()
        } {
            draw_text(
                rt,
                if dnd_on { "On" } else { "Off" },
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: dnd_rect.left + 42.0,
                    top: dnd_rect.top + 32.0,
                    right: dnd_rect.right - 8.0,
                    bottom: dnd_rect.top + 50.0,
                },
            );
        }
    }

    // 3. Middle Card: Music / Now Playing
    let music_top = conn_rect.bottom + gap;
    let music_rect = D2D_RECT_F {
        left: pad,
        top: music_top,
        right: w - pad,
        bottom: music_top + 64.0,
    };
    unsafe {
        draw_card(rt, music_rect, pal.card.as_ref(), pal.border.as_ref());
    }

    let m_cy = (music_rect.top + music_rect.bottom) * 0.5;
    let icon_box = D2D_RECT_F {
        left: music_rect.left + 12.0,
        top: m_cy - 18.0,
        right: music_rect.left + 48.0,
        bottom: m_cy + 18.0,
    };
    unsafe {
        ensure_art_bitmap(rt, st);
        if let Some(bmp) = st.art_bitmap.as_ref() {
            let art_col = st.art_accent.unwrap_or(st.tokens.accent);
            if let Ok(halo) = rt.CreateSolidColorBrush(
                &to_d2d_color(art_col.with_alpha(if st.tokens.is_dark { 0.28 } else { 0.20 })),
                None,
            ) {
                let halo_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: icon_box.left - 1.8,
                        top: icon_box.top - 1.8,
                        right: icon_box.right + 1.8,
                        bottom: icon_box.bottom + 1.8,
                    },
                    radiusX: 9.5,
                    radiusY: 9.5,
                };
                rt.FillRoundedRectangle(&halo_rr, &halo);
            }
            let rim = rt
                .CreateSolidColorBrush(&to_d2d_color(art_col.with_alpha(0.45)), None)
                .ok();
            draw_rounded_bitmap(rt, bmp, icon_box, 8.0, rim.as_ref().or(pal.border.as_ref()));
        } else {
            draw_card(
                rt,
                icon_box,
                if st.now_playing.is_playing {
                    pal.accent.as_ref()
                } else {
                    pal.track.as_ref()
                },
                None,
            );
            if let Some(pb) = if st.now_playing.is_playing {
                pal.accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            } {
                draw_fluent_glyph(rt, &st.icon_md, pb, GLYPH_MUSIC, icon_box);
            }
        }
    }

    let (track_title, track_artist) = if st.now_playing.has_session {
        (
            if st.now_playing.title.is_empty() {
                "Playing Media"
            } else {
                st.now_playing.title.as_str()
            },
            if st.now_playing.artist.is_empty() {
                "Windows Media"
            } else {
                st.now_playing.artist.as_str()
            },
        )
    } else {
        ("Not Playing", "Media Controls")
    };
    if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
        unsafe {
            draw_text(
                rt,
                track_title,
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: music_rect.left + 58.0,
                    top: music_rect.top + 12.0,
                    right: music_rect.right - 108.0,
                    bottom: music_rect.top + 32.0,
                },
            );
            draw_text(
                rt,
                track_artist,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: music_rect.left + 58.0,
                    top: music_rect.top + 32.0,
                    right: music_rect.right - 108.0,
                    bottom: music_rect.top + 50.0,
                },
            );
        }
    }

    let transport = [
        (music_rect.right - 92.0, GLYPH_PREV, HitId::MediaPrev),
        (
            music_rect.right - 60.0,
            if st.now_playing.is_playing {
                GLYPH_PAUSE
            } else {
                GLYPH_PLAY
            },
            HitId::MediaPlayPause,
        ),
        (music_rect.right - 28.0, GLYPH_NEXT, HitId::MediaNext),
    ];
    for (cx, glyph, hit_id) in transport {
        let r = (cx - 14.0, m_cy - 14.0, cx + 14.0, m_cy + 14.0);
        let idx = st.hits.len();
        st.hits.push((r, hit_id));
        if st.hovered_hit == Some(idx) {
            if let Some(hb) = pal.hover.as_ref() {
                unsafe {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: m_cy },
                            radiusX: 14.0,
                            radiusY: 14.0,
                        },
                        hb,
                    );
                }
            }
        }
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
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

    // 4. Display Brightness Slider Card
    let bright_top = music_rect.bottom + gap;
    let bright_rect = D2D_RECT_F {
        left: pad,
        top: bright_top,
        right: w - pad,
        bottom: bright_top + 68.0,
    };
    st.brightness_slider_rect = (
        bright_rect.left + 40.0,
        bright_rect.top + 32.0,
        bright_rect.right - 14.0,
        bright_rect.top + 56.0,
    );
    unsafe {
        draw_card(rt, bright_rect, pal.card.as_ref(), pal.border.as_ref());
        draw_slider_card(
            rt,
            st,
            bright_rect,
            st.brightness_slider_rect,
            "Display",
            &format!("{}%", st.brightness_level),
            (st.brightness_level as f32) / 100.0,
            GLYPH_BRIGHTNESS,
            &pal,
        );
    }

    // 5. Sound Volume Slider Card (with '>' output & per-app mixer button)
    let vol_top = bright_rect.bottom + gap;
    let vol_rect = D2D_RECT_F {
        left: pad,
        top: vol_top,
        right: w - pad,
        bottom: vol_top + 68.0,
    };
    st.hits.push((
        (
            vol_rect.left + 8.0,
            vol_rect.top + 28.0,
            vol_rect.left + 38.0,
            vol_rect.bottom - 6.0,
        ),
        HitId::MuteToggle,
    ));
    let mixer_btn_r = (
        vol_rect.right - 34.0,
        vol_rect.top + 30.0,
        vol_rect.right - 8.0,
        vol_rect.top + 56.0,
    );
    let mixer_btn_idx = st.hits.len();
    st.hits.push((mixer_btn_r, HitId::OpenAudioMixerSubpage));
    st.volume_slider_rect = (
        vol_rect.left + 40.0,
        vol_rect.top + 32.0,
        vol_rect.right - 40.0,
        vol_rect.top + 56.0,
    );
    let vol_str = if st.volume_muted {
        "Muted".to_string()
    } else {
        format!("{}%", (st.volume_level * 100.0).round() as u8)
    };
    unsafe {
        draw_card(rt, vol_rect, pal.card.as_ref(), pal.border.as_ref());
        draw_slider_card(
            rt,
            st,
            vol_rect,
            st.volume_slider_rect,
            "Sound",
            &vol_str,
            if st.volume_muted { 0.0 } else { st.volume_level },
            if st.volume_muted {
                GLYPH_MUTE
            } else {
                GLYPH_VOLUME
            },
            &pal,
        );
        let mrect = D2D_RECT_F {
            left: mixer_btn_r.0,
            top: mixer_btn_r.1,
            right: mixer_btn_r.2,
            bottom: mixer_btn_r.3,
        };
        if st.hovered_hit == Some(mixer_btn_idx) {
            draw_card(rt, mrect, pal.hover.as_ref(), pal.border.as_ref());
        }
        if let Some(pb) = pal.tp.as_ref() {
            draw_fluent_glyph(rt, &st.icon_sm, pb, GLYPH_CHEVRON_R, mrect);
        }
    }

    // 6. Compact Footer Bar (battery summary on left, small Settings gear icon on right)
    let foot_top = vol_rect.bottom + 8.0;
    let foot_bot = st.height_dip - 8.0;
    if st.battery.has_battery {
        if let Some(sb) = pal.ts.as_ref() {
            let bat_label = if st.battery.charging {
                format!("{}% · Charging", st.battery.percent)
            } else if st.battery.ac_plugged {
                if st.battery.percent >= 99 {
                    format!("{}% · Charged", st.battery.percent)
                } else {
                    format!("{}% · Plugged in", st.battery.percent)
                }
            } else {
                format!("{}%", st.battery.percent)
            };
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    sb,
                    GLYPH_BATTERY,
                    D2D_RECT_F {
                        left: pad + 2.0,
                        top: foot_top,
                        right: pad + 22.0,
                        bottom: foot_bot,
                    },
                );
                draw_text(
                    rt,
                    &bat_label,
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 24.0,
                        top: foot_top,
                        right: w - pad - 36.0,
                        bottom: foot_bot,
                    },
                );
            }
        }
    }
    let set_r = (w - pad - 28.0, foot_top, w - pad, foot_bot);
    let set_idx = st.hits.len();
    st.hits.push((set_r, HitId::OpenSettings));
    let set_rect = D2D_RECT_F {
        left: set_r.0,
        top: set_r.1,
        right: set_r.2,
        bottom: set_r.3,
    };
    unsafe {
        if st.hovered_hit == Some(set_idx) {
            draw_card(rt, set_rect, pal.hover.as_ref(), pal.border.as_ref());
        }
        if let Some(pb) = pal.tp.as_ref() {
            draw_fluent_glyph(rt, &st.icon_sm, pb, GLYPH_SETTINGS, set_rect);
        }
    }
}


pub(super) unsafe fn paint_battery_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 14.0;

    // Header card: Battery % + Charging / Time Remaining
    let hdr_r = D2D_RECT_F {
        left: pad,
        top: pad,
        right: w - pad,
        bottom: pad + 56.0,
    };
    unsafe {
        draw_card(rt, hdr_r, pal.card.as_ref(), pal.border.as_ref());
    }

    let status_sub = if st.battery.charging {
        "Plugged in · Charging".to_string()
    } else if st.battery.ac_plugged {
        if st.battery.percent >= 99 {
            "Fully Charged".to_string()
        } else {
            "Plugged in · Not Charging".to_string()
        }
    } else if let Some(secs) = st.battery.life_time_secs {
        let hrs = secs / 3600;
        let mins = (secs % 3600) / 60;
        format!("{hrs}h {mins:02}m remaining")
    } else {
        "On Battery".to_string()
    };

    if let (Some(pb), Some(sb), Some(ab)) = (pal.tp.as_ref(), pal.ts.as_ref(), pal.accent.as_ref()) {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_md,
                if st.battery.charging { ab } else { pb },
                GLYPH_BATTERY,
                D2D_RECT_F {
                    left: pad + 10.0,
                    top: pad + 10.0,
                    right: pad + 42.0,
                    bottom: pad + 46.0,
                },
            );
            draw_text(
                rt,
                &format!("Battery · {}%", st.battery.percent),
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 46.0,
                    top: pad + 8.0,
                    right: w - pad - 10.0,
                    bottom: pad + 28.0,
                },
            );
            draw_text(
                rt,
                &status_sub,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 46.0,
                    top: pad + 28.0,
                    right: w - pad - 10.0,
                    bottom: pad + 48.0,
                },
            );
        }
    }

    // Energy Saver toggle switch row
    let es_top = hdr_r.bottom + 10.0;
    let es_r = D2D_RECT_F {
        left: pad,
        top: es_top,
        right: w - pad,
        bottom: es_top + 42.0,
    };
    let es_btn = (es_r.right - 56.0, es_top + 9.0, es_r.right - 12.0, es_top + 33.0);
    let es_idx = st.hits.len();
    st.hits.push((es_btn, HitId::ToggleEnergySaver));
    unsafe {
        draw_card(rt, es_r, pal.card.as_ref(), pal.border.as_ref());
        draw_toggle_switch(
            rt,
            es_btn,
            st.switch_energy.value,
            st.hovered_hit == Some(es_idx),
            None,
            st.tokens,
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                if st.battery.energy_saver {
                    pal.accent.as_ref().unwrap_or(pb)
                } else {
                    pb
                },
                '\u{EBA7}',
                D2D_RECT_F {
                    left: pad + 10.0,
                    top: es_top,
                    right: pad + 32.0,
                    bottom: es_r.bottom,
                },
            );
            if st.energy_saver_ac_blocked {
                draw_text(
                    rt,
                    "Energy Saver",
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 34.0,
                        top: es_top + 4.0,
                        right: es_btn.0 - 8.0,
                        bottom: es_top + 22.0,
                    },
                );
                if let Some(sb) = pal.ts.as_ref() {
                    draw_text(
                        rt,
                        "Unavailable while plugged in",
                        &st.sub_fmt,
                        sb,
                        D2D_RECT_F {
                            left: pad + 34.0,
                            top: es_top + 21.0,
                            right: es_btn.0 - 8.0,
                            bottom: es_r.bottom - 2.0,
                        },
                    );
                }
            } else {
                draw_text(
                    rt,
                    "Energy Saver",
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 34.0,
                        top: es_top,
                        right: es_btn.0 - 8.0,
                        bottom: es_r.bottom,
                    },
                );
            }
        }
    }

    // Power Mode 3-way selector
    let pm_top = es_r.bottom + 12.0;
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Power Mode",
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad,
                    top: pm_top,
                    right: w - pad,
                    bottom: pm_top + 18.0,
                },
            );
        }
    }
    let seg_top = pm_top + 22.0;
    let seg_w = (w - pad * 2.0 - 12.0) / 3.0;
    let modes = [
        ('\u{EBA7}', "Eco", PowerMode::PowerSaver),
        ('\u{EC49}', "Balanced", PowerMode::Balanced),
        ('\u{E945}', "Performance", PowerMode::HighPerformance),
    ];
    for (i, (glyph, lbl, m)) in modes.into_iter().enumerate() {
        let l = pad + (i as f32) * (seg_w + 6.0);
        let r = (l, seg_top, l + seg_w, seg_top + 48.0);
        let idx = st.hits.len();
        st.hits.push((r, HitId::SetPowerMode(m)));
        let active = st.active_power_mode == m;
        unsafe {
            draw_card(
                rt,
                D2D_RECT_F {
                    left: r.0,
                    top: r.1,
                    right: r.2,
                    bottom: r.3,
                },
                if active {
                    pal.accent.as_ref()
                } else if st.hovered_hit == Some(idx) {
                    pal.hover.as_ref()
                } else {
                    pal.card.as_ref()
                },
                pal.border.as_ref(),
            );
            if let Some(pb) = if active {
                pal.accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            } {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    pb,
                    glyph,
                    D2D_RECT_F {
                        left: r.0,
                        top: r.1 + 5.0,
                        right: r.2,
                        bottom: r.1 + 24.0,
                    },
                );
                draw_text(
                    rt,
                    lbl,
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: r.0,
                        top: r.1 + 24.0,
                        right: r.2,
                        bottom: r.3 - 4.0,
                    },
                );
            }
        }
    }

    // Footer: Power & Battery Settings
    let foot_top = seg_top + 48.0 + 12.0;
    let foot_r = (pad, foot_top, w - pad, (h - pad).max(foot_top + 30.0));
    let foot_idx = st.hits.len();
    st.hits.push((foot_r, HitId::PowerSettings));
    unsafe {
        draw_card(
            rt,
            D2D_RECT_F {
                left: foot_r.0,
                top: foot_r.1,
                right: foot_r.2,
                bottom: foot_r.3,
            },
            if st.hovered_hit == Some(foot_idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            },
            pal.border.as_ref(),
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_text(
                rt,
                "Power & Battery Settings…",
                &st.center_fmt,
                pb,
                D2D_RECT_F {
                    left: foot_r.0,
                    top: foot_r.1,
                    right: foot_r.2,
                    bottom: foot_r.3,
                },
            );
        }
    }
}


pub(super) unsafe fn paint_audio_mixer(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pad = 12.0;
    let pal = unsafe { make_palette(rt, st.tokens) };

    // Header
    let mut title_left = pad;
    if st.entered_from_cc {
        let back_r = (pad, 12.0, pad + 26.0, 38.0);
        let back_idx = st.hits.len();
        st.hits.push((back_r, HitId::BackToControlCenter));
        let brect = D2D_RECT_F {
            left: back_r.0,
            top: back_r.1,
            right: back_r.2,
            bottom: back_r.3,
        };
        if st.hovered_hit == Some(back_idx) {
            unsafe {
                draw_card(rt, brect, pal.hover.as_ref(), pal.border.as_ref());
            }
        }
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_fluent_glyph(rt, &st.icon_sm, pb, GLYPH_CHEVRON_L, brect);
            }
        }
        title_left = pad + 30.0;
    }

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Sound & Volume Mixer",
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: title_left,
                    top: 12.0,
                    right: w - pad,
                    bottom: 38.0,
                },
            );
        }
    }

    let mut y = 46.0;

    // Section 1: Output Devices
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Output device",
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 2.0,
                    top: y,
                    right: w - pad,
                    bottom: y + 18.0,
                },
            );
        }
    }
    y += 20.0;

    let outputs: Vec<_> = st.audio_mixer.outputs.iter().take(3).cloned().collect();
    if outputs.is_empty() {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "Loading output devices…",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 8.0,
                        top: y,
                        right: w - pad,
                        bottom: y + 26.0,
                    },
                );
            }
        }
        y += 30.0;
    } else {
        for dev in &outputs {
            let row_h = 32.0;
            let row_r = (pad, y, w - pad, y + row_h);
            let idx = st.hits.len();
            st.hits.push((row_r, HitId::SelectAudioOutput(dev.id.clone())));
            let rect = D2D_RECT_F {
                left: row_r.0,
                top: row_r.1,
                right: row_r.2,
                bottom: row_r.3,
            };
            let bg = if dev.is_default {
                pal.accent.as_ref()
            } else if st.hovered_hit == Some(idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            };
            unsafe {
                draw_card(rt, rect, bg, pal.border.as_ref());
                if let Some(pb) = pal.tp.as_ref() {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        pb,
                        if dev.is_default {
                            GLYPH_CHECK
                        } else {
                            GLYPH_SPEAKER
                        },
                        D2D_RECT_F {
                            left: pad + 8.0,
                            top: y,
                            right: pad + 28.0,
                            bottom: y + row_h,
                        },
                    );
                    draw_text(
                        rt,
                        &dev.name,
                        &st.sub_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 32.0,
                            top: y,
                            right: w - pad - 10.0,
                            bottom: y + row_h,
                        },
                    );
                }
            }
            y += row_h + 5.0;
        }
    }

    y += 4.0;
    if let Some(bb) = pal.border.as_ref() {
        unsafe {
            rt.DrawLine(
                D2D_POINT_2F { x: pad, y },
                D2D_POINT_2F { x: w - pad, y },
                bb,
                1.0,
                None,
            );
        }
    }
    y += 6.0;

    // Section 1b: Microphone Mute & Input Device
    {
        let mic_hdr_label = if st.audio_mixer.mic_in_use {
            let app = st
                .audio_mixer
                .mic_active_apps
                .first()
                .map(String::as_str)
                .unwrap_or("App");
            format!("Microphone · In use ({app})")
        } else {
            "Microphone".to_string()
        };
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    &mic_hdr_label,
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 2.0,
                        top: y,
                        right: w - pad - 92.0,
                        bottom: y + 22.0,
                    },
                );
            }
        }
        // Quick Mic Mute toggle pill on the right of the header
        let mute_r = (w - pad - 88.0, y, w - pad, y + 22.0);
        let mute_idx = st.hits.len();
        st.hits.push((mute_r, HitId::ToggleMicMute));
        let mute_rect = D2D_RECT_F {
            left: mute_r.0,
            top: mute_r.1,
            right: mute_r.2,
            bottom: mute_r.3,
        };
        let mic_muted = st.audio_mixer.mic_muted;
        let mute_bg = if mic_muted {
            pal.accent.as_ref()
        } else if st.hovered_hit == Some(mute_idx) {
            pal.hover.as_ref()
        } else {
            pal.card.as_ref()
        };
        unsafe {
            draw_card(rt, mute_rect, mute_bg, pal.border.as_ref());
            if let Some(pb) = if mic_muted {
                pal.accent_fg.as_ref().or(pal.tp.as_ref())
            } else {
                pal.tp.as_ref()
            } {
                draw_text(
                    rt,
                    if mic_muted { "Mic Muted" } else { "Mute Mic" },
                    &st.center_fmt,
                    pb,
                    mute_rect,
                );
            }
        }
        y += 26.0;

        let inputs: Vec<_> = st.audio_mixer.inputs.iter().take(2).cloned().collect();
        for dev in &inputs {
            let row_h = 28.0;
            let row_r = (pad, y, w - pad, y + row_h);
            let idx = st.hits.len();
            st.hits.push((row_r, HitId::SelectAudioInput(dev.id.clone())));
            let rect = D2D_RECT_F {
                left: row_r.0,
                top: row_r.1,
                right: row_r.2,
                bottom: row_r.3,
            };
            let bg = if dev.is_default {
                pal.accent.as_ref()
            } else if st.hovered_hit == Some(idx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            };
            unsafe {
                draw_card(rt, rect, bg, pal.border.as_ref());
                if let Some(pb) = if dev.is_default {
                    pal.accent_fg.as_ref().or(pal.tp.as_ref())
                } else {
                    pal.tp.as_ref()
                } {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        pb,
                        if dev.is_default { GLYPH_CHECK } else { '\u{E720}' },
                        D2D_RECT_F {
                            left: pad + 8.0,
                            top: y,
                            right: pad + 26.0,
                            bottom: y + row_h,
                        },
                    );
                    draw_text(
                        rt,
                        &dev.name,
                        &st.sub_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 30.0,
                            top: y,
                            right: w - pad - 10.0,
                            bottom: y + row_h,
                        },
                    );
                }
            }
            y += row_h + 4.0;
        }

        y += 3.0;
        if let Some(bb) = pal.border.as_ref() {
            unsafe {
                rt.DrawLine(
                    D2D_POINT_2F { x: pad, y },
                    D2D_POINT_2F { x: w - pad, y },
                    bb,
                    1.0,
                    None,
                );
            }
        }
        y += 6.0;
    }

    // Section 2: Per-App Volume Mixer
    let footer_top = h - 42.0;
    let list_top = y + 20.0;
    let avail_h = (footer_top - 6.0 - list_top).max(52.0);
    let row_h = 50.0;
    let row_gap = 6.0;
    let visible_cap = ((avail_h + row_gap) / (row_h + row_gap)).floor().max(1.0) as usize;
    let sessions_len = st.audio_mixer.sessions.len();
    let has_scroll = sessions_len > visible_cap;
    let card_right = if has_scroll { w - pad - 8.0 } else { w - pad };

    if let Some(sb) = pal.ts.as_ref() {
        let header_lbl = if sessions_len > 0 {
            format!("App volume ({sessions_len})")
        } else {
            "App volume".to_string()
        };
        unsafe {
            draw_text(
                rt,
                &header_lbl,
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad + 2.0,
                    top: y,
                    right: w - pad - 80.0,
                    bottom: y + 18.0,
                },
            );
        }
        if has_scroll {
            let start_1 = st
                .mixer_scroll
                .min(sessions_len.saturating_sub(visible_cap))
                + 1;
            let end_1 = (start_1 - 1 + visible_cap).min(sessions_len);
            let range_lbl = format!("{start_1}–{end_1} of {sessions_len}");
            unsafe {
                draw_text(
                    rt,
                    &range_lbl,
                    &st.right_fmt,
                    sb,
                    D2D_RECT_F {
                        left: w - pad - 90.0,
                        top: y,
                        right: w - pad - 2.0,
                        bottom: y + 18.0,
                    },
                );
            }
        }
    }
    y = list_top;

    if sessions_len == 0 {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "No active app audio sessions",
                    &st.center_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 12.0,
                        right: w - pad,
                        bottom: y + 40.0,
                    },
                );
            }
        }
    } else {
        let start = st
            .mixer_scroll
            .min(sessions_len.saturating_sub(visible_cap));
        let end = (start + visible_cap).min(sessions_len);
        let slice = st.audio_mixer.sessions[start..end].to_vec();

        for sess in &slice {
            let rect = D2D_RECT_F {
                left: pad,
                top: y,
                right: card_right,
                bottom: y + row_h,
            };
            unsafe {
                draw_card(rt, rect, pal.card.as_ref(), pal.border.as_ref());
            }

            // Mute button
            let mute_r = (pad + 6.0, y + 20.0, pad + 32.0, y + 46.0);
            let mute_idx = st.hits.len();
            st.hits
                .push((mute_r, HitId::ToggleAppMute(sess.session_id.clone())));
            let mrect = D2D_RECT_F {
                left: mute_r.0,
                top: mute_r.1,
                right: mute_r.2,
                bottom: mute_r.3,
            };
            if st.hovered_hit == Some(mute_idx) {
                unsafe {
                    draw_card(rt, mrect, pal.hover.as_ref(), None);
                }
            }
            if let Some(pb) = pal.tp.as_ref() {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        pb,
                        if sess.muted { GLYPH_MUTE } else { GLYPH_VOLUME },
                        mrect,
                    );
                }
            }

            // Crisp 15x15 app icon (real cached bitmap if available, else Fluent category glyph)
            let app_icon_r = D2D_RECT_F {
                left: pad + 10.0,
                top: y + 4.5,
                right: pad + 25.0,
                bottom: y + 19.5,
            };
            let matched_icon = find_notification_icon_key(&st.icon_cache, &sess.app_name, "");
            let mut drew_app_icon = false;
            if let Some(key) = matched_icon {
                if let Some(bmp) = unsafe { get_or_create_icon_bitmap(rt, st, &key) } {
                    unsafe {
                        rt.DrawBitmap(
                            &bmp,
                            Some(&app_icon_r),
                            1.0,
                            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                            None,
                        );
                    }
                    drew_app_icon = true;
                }
            }
            if !drew_app_icon {
                let lower = sess.app_name.to_ascii_lowercase();
                let glyph = if lower.contains("system") || lower.contains("audiodg") {
                    '\u{E767}'
                } else {
                    notification_category_icon(&sess.app_name, "", "").0
                };
                if let Some(sb) = pal.ts.as_ref() {
                    unsafe {
                        draw_fluent_glyph(rt, &st.icon_sm, sb, glyph, app_icon_r);
                    }
                }
            }

            if let Some(pb) = pal.tp.as_ref() {
                unsafe {
                    draw_text(
                        rt,
                        &sess.app_name,
                        &st.sub_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 30.0,
                            top: y + 4.0,
                            right: card_right - 52.0,
                            bottom: y + 20.0,
                        },
                    );
                }
            }
            if let Some(sb) = pal.ts.as_ref() {
                let pct = if sess.muted {
                    "Muted".to_string()
                } else {
                    format!("{}%", (sess.volume * 100.0).round() as u8)
                };
                unsafe {
                    draw_text(
                        rt,
                        &pct,
                        &st.right_fmt,
                        sb,
                        D2D_RECT_F {
                            left: card_right - 54.0,
                            top: y + 4.0,
                            right: card_right - 10.0,
                            bottom: y + 20.0,
                        },
                    );
                }
            }

            // Interactive per-app volume slider
            let srect = (pad + 36.0, y + 24.0, card_right - 12.0, y + 44.0);
            st.app_slider_rects.push((srect, sess.session_id.clone()));
            let frac = if sess.muted { 0.0 } else { sess.volume.clamp(0.0, 1.0) };
            let cy = (srect.1 + srect.3) * 0.5;
            let track_h = 4.0;
            let fill_w = (srect.2 - srect.0) * frac;
            if let Some(tb) = pal.track.as_ref() {
                let tr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: srect.0,
                        top: cy - track_h * 0.5,
                        right: srect.2,
                        bottom: cy + track_h * 0.5,
                    },
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                unsafe {
                    rt.FillRoundedRectangle(&tr, tb);
                }
            }
            if let Some(ab) = pal.accent.as_ref() {
                if fill_w > 1.0 {
                    let fr = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: srect.0,
                            top: cy - track_h * 0.5,
                            right: srect.0 + fill_w,
                            bottom: cy + track_h * 0.5,
                        },
                        radiusX: 2.0,
                        radiusY: 2.0,
                    };
                    unsafe {
                        rt.FillRoundedRectangle(&fr, ab);
                    }
                }
                unsafe {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F {
                                x: (srect.0 + fill_w).clamp(srect.0 + 5.0, srect.2 - 5.0),
                                y: cy,
                            },
                            radiusX: 6.0,
                            radiusY: 6.0,
                        },
                        ab,
                    );
                }
            }

            y += row_h + row_gap;
        }

        // Scrollbar indicator when more apps exist than fit in the panel
        if has_scroll {
            let track_top = list_top + 2.0;
            let track_h = (footer_top - 10.0 - track_top).max(40.0);
            let thumb_h = (track_h * (visible_cap as f32 / sessions_len as f32)).max(24.0);
            let max_scroll = sessions_len.saturating_sub(visible_cap).max(1) as f32;
            let frac = (start as f32 / max_scroll).clamp(0.0, 1.0);
            let thumb_top = track_top + frac * (track_h - thumb_h);
            if let Some(sb) = pal.ts.as_ref() {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: w - pad - 4.0,
                        top: thumb_top,
                        right: w - pad,
                        bottom: thumb_top + thumb_h,
                    },
                    radiusX: 2.0,
                    radiusY: 2.0,
                };
                unsafe {
                    rt.FillRoundedRectangle(&rr, sb);
                }
            }
        }
    }

    // Footer: Sound Settings
    let set_r = (pad, footer_top, w - pad, h - 10.0);
    let set_idx = st.hits.len();
    st.hits.push((set_r, HitId::SoundSettings));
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
                "More sound settings",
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

