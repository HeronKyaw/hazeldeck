use super::*;

pub(super) unsafe fn paint_wifi_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 14.0;

    // Header
    let mut title_left = pad;
    if st.entered_from_cc {
        let back_r = (pad, 12.0, pad + 26.0, 38.0);
        st.hits.push((back_r, HitId::BackToControlCenter));
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    pb,
                    GLYPH_CHEVRON_L,
                    D2D_RECT_F {
                        left: back_r.0,
                        top: back_r.1,
                        right: back_r.2,
                        bottom: back_r.3,
                    },
                );
            }
        }
        title_left += 28.0;
    }

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Wi-Fi",
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: title_left,
                    top: 12.0,
                    right: w - 80.0,
                    bottom: 38.0,
                },
            );
        }
    }

    // Wi-Fi radio toggle switch + Refresh button
    let toggle_r = (w - pad - 78.0, 13.0, w - pad - 34.0, 37.0);
    let tog_idx = st.hits.len();
    st.hits.push((toggle_r, HitId::WifiRadioToggle));
    unsafe {
        draw_toggle_switch(
            rt,
            toggle_r,
            st.switch_wifi.value,
            st.hovered_hit == Some(tog_idx),
            None,
            st.tokens,
        );
    }

    let ref_r = (w - pad - 28.0, 12.0, w - pad, 38.0);
    let ref_idx = st.hits.len();
    st.hits.push((ref_r, HitId::WifiScan));
    if st.hovered_hit == Some(ref_idx) {
        if let Some(hb) = pal.hover.as_ref() {
            unsafe {
                draw_card(
                    rt,
                    D2D_RECT_F {
                        left: ref_r.0,
                        top: ref_r.1,
                        right: ref_r.2,
                        bottom: ref_r.3,
                    },
                    Some(hb),
                    None,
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
                GLYPH_REFRESH,
                D2D_RECT_F {
                    left: ref_r.0,
                    top: ref_r.1,
                    right: ref_r.2,
                    bottom: ref_r.3,
                },
            );
        }
    }

    // Connected Banner or Status
    let mut y = 48.0;
    if st.connectivity.wifi_connected && !st.connectivity.wifi_ssid.is_empty() {
        let card_r = D2D_RECT_F {
            left: pad,
            top: y,
            right: w - pad,
            bottom: y + 48.0,
        };
        unsafe {
            draw_card(rt, card_r, pal.card.as_ref(), pal.border.as_ref());
        }
        let disc_r = (card_r.right - 84.0, y + 10.0, card_r.right - 10.0, y + 38.0);
        st.hits.push((disc_r, HitId::WifiToggleOrDisconnect));
        unsafe {
            draw_card(
                rt,
                D2D_RECT_F {
                    left: disc_r.0,
                    top: disc_r.1,
                    right: disc_r.2,
                    bottom: disc_r.3,
                },
                pal.track.as_ref(),
                None,
            );
        }
        if let (Some(pb), Some(sb), Some(ab)) = (pal.tp.as_ref(), pal.ts.as_ref(), pal.accent.as_ref()) {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_md,
                    ab,
                    GLYPH_WIFI,
                    D2D_RECT_F {
                        left: pad + 8.0,
                        top: y + 8.0,
                        right: pad + 36.0,
                        bottom: y + 40.0,
                    },
                );
                draw_text(
                    rt,
                    &st.connectivity.wifi_ssid,
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 40.0,
                        top: y + 6.0,
                        right: disc_r.0 - 6.0,
                        bottom: y + 24.0,
                    },
                );
                draw_text(
                    rt,
                    &format!("Connected · {}%", st.connectivity.wifi_signal),
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 40.0,
                        top: y + 24.0,
                        right: disc_r.0 - 6.0,
                        bottom: y + 42.0,
                    },
                );
                draw_text(
                    rt,
                    "Disconnect",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: disc_r.0,
                        top: disc_r.1,
                        right: disc_r.2,
                        bottom: disc_r.3,
                    },
                );
            }
        }
        y += 58.0;
    }

    // Inline Password Prompt when connecting to an unsaved secured Wi-Fi network
    if let Some(target_net) = st.wifi_pw_target.clone() {
        let card_r = D2D_RECT_F {
            left: pad,
            top: y,
            right: w - pad,
            bottom: y + 172.0,
        };
        unsafe {
            draw_card(rt, card_r, pal.card.as_ref(), pal.border.as_ref());
        }
        if let (Some(pb), Some(sb), Some(ab)) =
            (pal.tp.as_ref(), pal.ts.as_ref(), pal.accent.as_ref())
        {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_md,
                    ab,
                    GLYPH_LOCK,
                    D2D_RECT_F {
                        left: pad + 10.0,
                        top: y + 12.0,
                        right: pad + 34.0,
                        bottom: y + 36.0,
                    },
                );
                draw_text(
                    rt,
                    &target_net.ssid,
                    &st.title_fmt,
                    pb,
                    D2D_RECT_F {
                        left: pad + 38.0,
                        top: y + 10.0,
                        right: w - pad - 12.0,
                        bottom: y + 32.0,
                    },
                );
                draw_text(
                    rt,
                    "Enter the network security key",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad + 12.0,
                        top: y + 38.0,
                        right: w - pad - 12.0,
                        bottom: y + 58.0,
                    },
                );
            }
        }

        // Password input box + show/hide eye button
        let box_r = D2D_RECT_F {
            left: pad + 12.0,
            top: y + 64.0,
            right: w - pad - 12.0,
            bottom: y + 98.0,
        };
        unsafe {
            draw_card(rt, box_r, pal.track.as_ref(), pal.accent.as_ref());
        }
        let eye_r = (box_r.right - 32.0, box_r.top + 3.0, box_r.right - 4.0, box_r.bottom - 3.0);
        st.hits.push((eye_r, HitId::WifiPasswordToggleReveal));
        let display_pw = if st.wifi_pw_input.is_empty() {
            String::new()
        } else if st.wifi_pw_reveal {
            format!("{}|", st.wifi_pw_input)
        } else {
            format!("{}|", "•".repeat(st.wifi_pw_input.chars().count()))
        };
        if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
            unsafe {
                if display_pw.is_empty() {
                    draw_text(
                        rt,
                        "Password (Ctrl+V to paste)",
                        &st.sub_fmt,
                        sb,
                        D2D_RECT_F {
                            left: box_r.left + 10.0,
                            top: box_r.top,
                            right: eye_r.0 - 4.0,
                            bottom: box_r.bottom,
                        },
                    );
                } else {
                    draw_text(
                        rt,
                        &display_pw,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: box_r.left + 10.0,
                            top: box_r.top,
                            right: eye_r.0 - 4.0,
                            bottom: box_r.bottom,
                        },
                    );
                }
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    sb,
                    if st.wifi_pw_reveal { '\u{ED1A}' } else { '\u{E7B3}' },
                    D2D_RECT_F {
                        left: eye_r.0,
                        top: eye_r.1,
                        right: eye_r.2,
                        bottom: eye_r.3,
                    },
                );
            }
        }

        // Cancel & Connect buttons
        let btn_top = y + 118.0;
        let btn_h = 34.0;
        let btn_w = (w - pad * 2.0 - 34.0) * 0.5;
        let cancel_r = (pad + 12.0, btn_top, pad + 12.0 + btn_w, btn_top + btn_h);
        let connect_r = (cancel_r.2 + 10.0, btn_top, w - pad - 12.0, btn_top + btn_h);
        let c_idx = st.hits.len();
        st.hits.push((cancel_r, HitId::WifiPasswordCancel));
        let ok_idx = st.hits.len();
        st.hits.push((connect_r, HitId::WifiPasswordSubmit));
        let can_submit = !st.wifi_pw_input.is_empty();

        unsafe {
            draw_card(
                rt,
                D2D_RECT_F {
                    left: cancel_r.0,
                    top: cancel_r.1,
                    right: cancel_r.2,
                    bottom: cancel_r.3,
                },
                if st.hovered_hit == Some(c_idx) {
                    pal.hover.as_ref()
                } else {
                    pal.track.as_ref()
                },
                None,
            );
            draw_card(
                rt,
                D2D_RECT_F {
                    left: connect_r.0,
                    top: connect_r.1,
                    right: connect_r.2,
                    bottom: connect_r.3,
                },
                if can_submit {
                    pal.accent.as_ref()
                } else if st.hovered_hit == Some(ok_idx) {
                    pal.hover.as_ref()
                } else {
                    pal.track.as_ref()
                },
                None,
            );
            if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
                draw_text(
                    rt,
                    "Cancel",
                    &st.center_fmt,
                    pb,
                    D2D_RECT_F {
                        left: cancel_r.0,
                        top: cancel_r.1,
                        right: cancel_r.2,
                        bottom: cancel_r.3,
                    },
                );
                draw_text(
                    rt,
                    "Connect",
                    &st.center_fmt,
                    if can_submit { pb } else { sb },
                    D2D_RECT_F {
                        left: connect_r.0,
                        top: connect_r.1,
                        right: connect_r.2,
                        bottom: connect_r.3,
                    },
                );
            }
        }
        return;
    }

    // Inline error banner if last Wi-Fi connection failed
    if let Some(err) = st.wifi_error.as_deref() {
        let err_b = unsafe {
            rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.danger), None)
                .ok()
        };
        if let Some(eb) = err_b.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    err,
                    &st.sub_fmt,
                    eb,
                    D2D_RECT_F {
                        left: pad,
                        top: y,
                        right: w - pad,
                        bottom: y + 20.0,
                    },
                );
            }
        }
        y += 22.0;
    }

    // Available Networks List
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Available Networks",
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 20.0,
                },
            );
        }
    }
    y += 24.0;

    if st.connectivity.wifi_location_blocked {
        let loc_r = (pad, y, w - pad, y + 28.0);
        st.hits.push((loc_r, HitId::LocationPrivacySettings));
        unsafe {
            draw_card(
                rt,
                D2D_RECT_F {
                    left: loc_r.0,
                    top: loc_r.1,
                    right: loc_r.2,
                    bottom: loc_r.3,
                },
                pal.card.as_ref(),
                pal.border.as_ref(),
            );
            if let Some(ab) = pal.accent.as_ref() {
                draw_text(
                    rt,
                    "Enable Location Privacy to scan new Wi-Fi ›",
                    &st.center_fmt,
                    ab,
                    D2D_RECT_F {
                        left: loc_r.0 + 4.0,
                        top: loc_r.1,
                        right: loc_r.2 - 4.0,
                        bottom: loc_r.3,
                    },
                );
            }
        }
        y += 34.0;
    }

    let others: Vec<_> = st
        .connectivity
        .wifi_networks
        .iter()
        .filter(|n| !n.connected)
        .cloned()
        .collect();
    let total_others = others.len();
    let list_bottom = h - 46.0;
    let max_visible = (((list_bottom - y) / 38.0).floor().max(1.0)) as usize;
    let max_scroll = total_others.saturating_sub(max_visible);
    if st.wifi_scroll > max_scroll {
        st.wifi_scroll = max_scroll;
    }
    let has_scrollbar = total_others > max_visible;
    let row_right = if has_scrollbar { w - pad - 8.0 } else { w - pad };
    let list_top_y = y;

    if !st.connectivity.wifi_radio_on {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "Wi-Fi is turned off",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 10.0,
                        right: w - pad,
                        bottom: y + 36.0,
                    },
                );
            }
        }
    } else if others.is_empty() {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "Scanning for nearby networks…",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 10.0,
                        right: w - pad,
                        bottom: y + 36.0,
                    },
                );
            }
        }
    } else {
        for net in others.iter().skip(st.wifi_scroll).take(max_visible) {
            if y + 36.0 > list_bottom {
                break;
            }
            let row_r = (pad, y, row_right, y + 36.0);
            let idx = st.hits.len();
            st.hits.push((row_r, HitId::WifiConnect(net.clone())));
            let is_connecting = st
                .wifi_connecting_ssid
                .as_deref()
                .map(|s| s.eq_ignore_ascii_case(&net.ssid))
                .unwrap_or(false);
            if is_connecting {
                let pulse = 0.20 + 0.14 * (st.vpn_anim_phase.sin() * 0.5 + 0.5);
                if let Ok(pb) = unsafe {
                    rt.CreateSolidColorBrush(&to_d2d_color(st.tokens.accent.with_alpha(pulse)), None)
                } {
                    unsafe {
                        draw_card(
                            rt,
                            D2D_RECT_F {
                                left: row_r.0,
                                top: row_r.1,
                                right: row_r.2,
                                bottom: row_r.3,
                            },
                            Some(&pb),
                            None,
                        );
                    }
                }
            } else if st.hovered_hit == Some(idx) {
                if let Some(hb) = pal.hover.as_ref() {
                    unsafe {
                        draw_card(
                            rt,
                            D2D_RECT_F {
                                left: row_r.0,
                                top: row_r.1,
                                right: row_r.2,
                                bottom: row_r.3,
                            },
                            Some(hb),
                            None,
                        );
                    }
                }
            }
            if let (Some(pb), Some(sb), Some(ab)) =
                (pal.tp.as_ref(), pal.ts.as_ref(), pal.accent.as_ref())
            {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        if is_connecting { ab } else { pb },
                        GLYPH_WIFI,
                        D2D_RECT_F {
                            left: pad + 6.0,
                            top: y + 4.0,
                            right: pad + 30.0,
                            bottom: y + 32.0,
                        },
                    );
                    draw_text(
                        rt,
                        &net.ssid,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 34.0,
                            top: y,
                            right: row_right - if is_connecting { 96.0 } else { 58.0 },
                            bottom: y + 36.0,
                        },
                    );
                    if is_connecting {
                        let dots = match ((st.vpn_anim_phase * 1.4) as usize) % 3 {
                            0 => ".",
                            1 => "..",
                            _ => "...",
                        };
                        draw_text(
                            rt,
                            &format!("Connecting{dots}"),
                            &st.right_fmt,
                            ab,
                            D2D_RECT_F {
                                left: row_right - 96.0,
                                top: y,
                                right: row_right - 6.0,
                                bottom: y + 36.0,
                            },
                        );
                    } else {
                        if net.secured {
                            draw_fluent_glyph(
                                rt,
                                &st.icon_sm,
                                sb,
                                GLYPH_LOCK,
                                D2D_RECT_F {
                                    left: row_right - 54.0,
                                    top: y + 4.0,
                                    right: row_right - 36.0,
                                    bottom: y + 32.0,
                                },
                            );
                        }
                        let sig_str = if net.signal > 0 {
                            format!("{}%", net.signal)
                        } else if net.saved {
                            "Saved".to_string()
                        } else {
                            String::new()
                        };
                        draw_text(
                            rt,
                            &sig_str,
                            &st.right_fmt,
                            sb,
                            D2D_RECT_F {
                                left: row_right - 44.0,
                                top: y,
                                right: row_right - 6.0,
                                bottom: y + 36.0,
                            },
                        );
                    }
                }
            }
            y += 38.0;
        }

        // Sleek scrollbar pill when more Wi-Fi networks are available via mouse wheel
        if has_scrollbar {
            let track_h = (list_bottom - list_top_y - 4.0).max(24.0);
            let thumb_h = (track_h * (max_visible as f32 / total_others as f32)).clamp(24.0, track_h);
            let frac = if max_scroll == 0 {
                0.0
            } else {
                st.wifi_scroll as f32 / max_scroll as f32
            };
            let thumb_y = list_top_y + 2.0 + (track_h - thumb_h) * frac;
            if let Some(sb) = pal.track.as_ref() {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: w - pad - 4.0,
                        top: thumb_y,
                        right: w - pad,
                        bottom: thumb_y + thumb_h,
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

    // Footer: Network Settings
    let foot_r = (pad, h - 38.0, w - pad, h - 10.0);
    let fidx = st.hits.len();
    st.hits.push((foot_r, HitId::WifiSettings));
    unsafe {
        draw_card(
            rt,
            D2D_RECT_F {
                left: foot_r.0,
                top: foot_r.1,
                right: foot_r.2,
                bottom: foot_r.3,
            },
            if st.hovered_hit == Some(fidx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            },
            pal.border.as_ref(),
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_text(
                rt,
                "Network Settings…",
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

pub(super) unsafe fn paint_bluetooth_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 14.0;

    // Header: Back + Title + Bluetooth toggle switch
    let back_r = (pad, 12.0, pad + 26.0, 38.0);
    st.hits.push((back_r, HitId::BackToControlCenter));
    let toggle_r = (w - pad - 44.0, 13.0, w - pad, 37.0);
    let tog_idx = st.hits.len();
    st.hits.push((toggle_r, HitId::BluetoothToggle));

    unsafe {
        draw_toggle_switch(
            rt,
            toggle_r,
            st.switch_bt.value,
            st.hovered_hit == Some(tog_idx),
            None,
            st.tokens,
        );
    }

    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_fluent_glyph(
                rt,
                &st.icon_sm,
                pb,
                GLYPH_CHEVRON_L,
                D2D_RECT_F {
                    left: back_r.0,
                    top: back_r.1,
                    right: back_r.2,
                    bottom: back_r.3,
                },
            );
            draw_text(
                rt,
                st.busy_note.as_deref().unwrap_or("Bluetooth"),
                &st.title_fmt,
                pb,
                D2D_RECT_F {
                    left: pad + 28.0,
                    top: 12.0,
                    right: toggle_r.0 - 8.0,
                    bottom: 38.0,
                },
            );
        }
    }

    let mut y = 52.0;
    if let Some(sb) = pal.ts.as_ref() {
        unsafe {
            draw_text(
                rt,
                "Paired Devices",
                &st.sub_fmt,
                sb,
                D2D_RECT_F {
                    left: pad,
                    top: y,
                    right: w - pad,
                    bottom: y + 20.0,
                },
            );
        }
    }
    y += 24.0;

    if !st.connectivity.bluetooth_on {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "Bluetooth is turned off.",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 8.0,
                        right: w - pad,
                        bottom: y + 32.0,
                    },
                );
            }
        }
    } else if st.connectivity.bluetooth_devices.is_empty() {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "No paired Bluetooth devices found.",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 8.0,
                        right: w - pad,
                        bottom: y + 32.0,
                    },
                );
            }
        }
    } else {
        for dev in st.connectivity.bluetooth_devices.iter().take(5) {
            if y + 36.0 > h - 46.0 {
                break;
            }
            let row_r = D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 36.0,
            };
            unsafe {
                draw_card(rt, row_r, pal.card.as_ref(), pal.border.as_ref());
            }
            if let (Some(pb), Some(sb), Some(ab)) = (pal.tp.as_ref(), pal.ts.as_ref(), pal.accent.as_ref()) {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        if dev.connected { ab } else { sb },
                        GLYPH_BT,
                        D2D_RECT_F {
                            left: pad + 6.0,
                            top: y + 4.0,
                            right: pad + 30.0,
                            bottom: y + 32.0,
                        },
                    );
                    draw_text(
                        rt,
                        &dev.name,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 34.0,
                            top: y,
                            right: w - pad - 76.0,
                            bottom: y + 36.0,
                        },
                    );
                    draw_text(
                        rt,
                        if dev.connected { "Connected" } else { "Paired" },
                        &st.right_fmt,
                        if dev.connected { ab } else { sb },
                        D2D_RECT_F {
                            left: w - pad - 76.0,
                            top: y,
                            right: w - pad - 10.0,
                            bottom: y + 36.0,
                        },
                    );
                }
            }
            y += 40.0;
        }
    }

    let foot_r = (pad, h - 38.0, w - pad, h - 10.0);
    let fidx = st.hits.len();
    st.hits.push((foot_r, HitId::BluetoothSettings));
    unsafe {
        draw_card(
            rt,
            D2D_RECT_F {
                left: foot_r.0,
                top: foot_r.1,
                right: foot_r.2,
                bottom: foot_r.3,
            },
            if st.hovered_hit == Some(fidx) {
                pal.hover.as_ref()
            } else {
                pal.card.as_ref()
            },
            pal.border.as_ref(),
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_text(
                rt,
                "Bluetooth Settings…",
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


pub(super) unsafe fn paint_vpn_popover(rt: &ID2D1HwndRenderTarget, st: &mut FlyoutState) {
    let w = st.width_dip;
    let h = st.height_dip;
    let pal = unsafe { make_palette(rt, st.tokens) };
    let pad = 14.0;

    let mut title_left = pad;
    if st.entered_from_cc {
        let back_r = (pad, 12.0, pad + 26.0, 38.0);
        st.hits.push((back_r, HitId::BackToControlCenter));
        if let Some(pb) = pal.tp.as_ref() {
            unsafe {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm,
                    pb,
                    GLYPH_CHEVRON_L,
                    D2D_RECT_F {
                        left: back_r.0,
                        top: back_r.1,
                        right: back_r.2,
                        bottom: back_r.3,
                    },
                );
            }
        }
        title_left += 28.0;
    }
    if let Some(pb) = pal.tp.as_ref() {
        unsafe {
            draw_text(
                rt,
                "VPN Connections",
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

    let mut y = 50.0;
    if st.connectivity.vpn_profiles.is_empty() {
        if let Some(sb) = pal.ts.as_ref() {
            unsafe {
                draw_text(
                    rt,
                    "No Windows VPN profiles configured.",
                    &st.sub_fmt,
                    sb,
                    D2D_RECT_F {
                        left: pad,
                        top: y + 10.0,
                        right: w - pad,
                        bottom: y + 36.0,
                    },
                );
            }
        }
    } else {
        for prof in st.connectivity.vpn_profiles.clone() {
            let row_r = D2D_RECT_F {
                left: pad,
                top: y,
                right: w - pad,
                bottom: y + 46.0,
            };
            unsafe {
                draw_card(rt, row_r, pal.card.as_ref(), pal.border.as_ref());
            }
            let btn_r = (row_r.right - 56.0, y + 11.0, row_r.right - 12.0, y + 35.0);
            let is_this_busy = st
                .vpn_busy
                .as_ref()
                .filter(|(n, _)| n.eq_ignore_ascii_case(&prof.name))
                .map(|(_, connecting)| *connecting);

            let btn_idx = st.hits.len();
            if is_this_busy.is_none() {
                st.hits.push((
                    btn_r,
                    HitId::VpnToggle {
                        name: prof.name.clone(),
                        connect: !prof.connected,
                    },
                ));
            }

            let pulse_alpha = is_this_busy.map(|_| {
                let wave = 0.5 + 0.5 * st.vpn_anim_phase.sin();
                0.45 + 0.50 * wave
            });
            let switch_t = match is_this_busy {
                Some(true) => 0.72,
                Some(false) => 0.28,
                None => {
                    if prof.connected {
                        1.0
                    } else {
                        0.0
                    }
                }
            };

            let status_sub = match is_this_busy {
                Some(true) => {
                    let dots = match ((st.vpn_anim_phase / 1.5) as usize) % 3 {
                        0 => ".",
                        1 => "..",
                        _ => "...",
                    };
                    format!("Connecting{dots}")
                }
                Some(false) => {
                    let dots = match ((st.vpn_anim_phase / 1.5) as usize) % 3 {
                        0 => ".",
                        1 => "..",
                        _ => "...",
                    };
                    format!("Disconnecting{dots}")
                }
                None => {
                    if prof.connected {
                        "Connected".to_string()
                    } else {
                        "Disconnected".to_string()
                    }
                }
            };

            unsafe {
                draw_toggle_switch(
                    rt,
                    btn_r,
                    switch_t,
                    is_this_busy.is_none() && st.hovered_hit == Some(btn_idx),
                    pulse_alpha,
                    st.tokens,
                );
            }
            if let (Some(pb), Some(sb)) = (pal.tp.as_ref(), pal.ts.as_ref()) {
                unsafe {
                    draw_fluent_glyph(
                        rt,
                        &st.icon_sm,
                        if prof.connected || is_this_busy == Some(true) {
                            pal.accent.as_ref().unwrap_or(pb)
                        } else {
                            pb
                        },
                        GLYPH_VPN,
                        D2D_RECT_F {
                            left: pad + 8.0,
                            top: y + 8.0,
                            right: pad + 32.0,
                            bottom: y + 38.0,
                        },
                    );
                    draw_text(
                        rt,
                        &prof.name,
                        &st.title_fmt,
                        pb,
                        D2D_RECT_F {
                            left: pad + 36.0,
                            top: y + 5.0,
                            right: btn_r.0 - 8.0,
                            bottom: y + 25.0,
                        },
                    );
                    draw_text(
                        rt,
                        &status_sub,
                        &st.sub_fmt,
                        if prof.connected || is_this_busy.is_some() {
                            pal.accent.as_ref().unwrap_or(sb)
                        } else {
                            sb
                        },
                        D2D_RECT_F {
                            left: pad + 36.0,
                            top: y + 23.0,
                            right: btn_r.0 - 8.0,
                            bottom: y + 41.0,
                        },
                    );
                }
            }
            y += 52.0;
        }
    }

    let foot_r = (pad, h - 38.0, w - pad, h - 10.0);
    st.hits.push((foot_r, HitId::VpnSettings));
    unsafe {
        draw_card(
            rt,
            D2D_RECT_F {
                left: foot_r.0,
                top: foot_r.1,
                right: foot_r.2,
                bottom: foot_r.3,
            },
            pal.card.as_ref(),
            pal.border.as_ref(),
        );
        if let Some(pb) = pal.tp.as_ref() {
            draw_text(
                rt,
                "VPN Settings…",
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
