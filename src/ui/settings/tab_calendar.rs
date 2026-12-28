use crossbeam_channel::Receiver;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

use crate::config::{CalendarFeedConfig, Config};
use crate::ipc::EventBus;

use super::super::components::{
    ButtonTone, paint_button, paint_capsule_stepper, paint_card_group, paint_icon_badge,
    paint_toggle_switch,
};
use super::super::d2d::{draw_fluent_glyph, to_d2d_color};
use super::super::theme::{
    ColorRgba, FluentTokens, RADIUS_CARD, RADIUS_CHIP, RADIUS_CONTROL, paint_badge_pill,
    paint_elevated_card,
};
use super::model::{ROW_H_DIP, SECTION_GAP_DIP, SECTION_HDR_H_DIP};
use super::{HitAction, SettingsState, commit_instant_save, push_clipped_hit};

pub(super) const CAL_PRESET_COLORS: [&str; 6] = [
    "#4285F4", // Google Blue
    "#0078D4", // Outlook Blue
    "#FF3B30", // iCloud Red
    "#10B981", // Emerald
    "#F59E0B", // Amber
    "#8B5CF6", // Violet
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CalendarProvider {
    Google,
    Outlook,
    ICloud,
    Custom,
}

impl CalendarProvider {
    pub(super) const ALL: [Self; 4] = [Self::Google, Self::Outlook, Self::ICloud, Self::Custom];

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Outlook => "Outlook",
            Self::ICloud => "iCloud",
            Self::Custom => "Custom .ics",
        }
    }

    pub(super) fn default_name(self) -> &'static str {
        match self {
            Self::Google => "Google Calendar",
            Self::Outlook => "Outlook",
            Self::ICloud => "iCloud",
            Self::Custom => "My Calendar",
        }
    }

    pub(super) fn default_color_idx(self) -> usize {
        match self {
            Self::Google => 0,
            Self::Outlook => 1,
            Self::ICloud => 2,
            Self::Custom => 3,
        }
    }

    pub(super) fn subtitle(self) -> &'static str {
        match self {
            Self::Google => "iCal link",
            Self::Outlook => "ICS publish",
            Self::ICloud => "webcal://",
            Self::Custom => "URL or file",
        }
    }

    pub(super) fn icon(self) -> char {
        match self {
            Self::Google => '\u{E787}',
            Self::Outlook => '\u{E715}',
            Self::ICloud => '\u{E753}',
            Self::Custom => '\u{E71B}',
        }
    }

    pub(super) fn hint(self) -> &'static str {
        match self {
            Self::Google => {
                "Google Calendar → Settings → Integrate calendar → Secret address in iCal format"
            }
            Self::Outlook => {
                "Outlook Web → Settings → Calendar → Shared calendars → Publish (ICS link)"
            }
            Self::ICloud => {
                "iCloud Calendar → Share Calendar → Public Calendar → Copy Link (webcal://)"
            }
            Self::Custom => "Paste any HTTPS / webcal:// .ics feed URL or local .ics file path",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CalFormField {
    Name,
    Url,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CalTestState {
    Idle,
    Testing,
    Ok(String),
    Err(String),
}

pub(super) struct CalendarFormState {
    pub(super) open: bool,
    pub(super) edit_idx: Option<usize>,
    pub(super) provider: CalendarProvider,
    pub(super) name: String,
    pub(super) url: String,
    pub(super) color_idx: usize,
    pub(super) focus: CalFormField,
    pub(super) select_all: bool,
    pub(super) error: Option<String>,
    pub(super) test_state: CalTestState,
    pub(super) test_rx: Option<Receiver<Result<usize, String>>>,
    pub(super) last_field_click: Option<(CalFormField, std::time::Instant)>,
}

impl Default for CalendarFormState {
    fn default() -> Self {
        Self {
            open: false,
            edit_idx: None,
            provider: CalendarProvider::Google,
            name: String::new(),
            url: String::new(),
            color_idx: 0,
            focus: CalFormField::Url,
            select_all: false,
            error: None,
            test_state: CalTestState::Idle,
            test_rx: None,
            last_field_click: None,
        }
    }
}

pub(super) fn delete_prev_word(buf: &mut String) -> bool {
    if buf.is_empty() {
        return false;
    }
    let orig_len = buf.len();
    while buf
        .chars()
        .last()
        .map(|c| {
            c.is_whitespace() || matches!(c, '/' | '-' | '_' | '.' | '?' | '&' | '=' | ':')
        })
        .unwrap_or(false)
    {
        buf.pop();
    }
    while buf
        .chars()
        .last()
        .map(|c| {
            !c.is_whitespace() && !matches!(c, '/' | '-' | '_' | '.' | '?' | '&' | '=' | ':')
        })
        .unwrap_or(false)
    {
        buf.pop();
    }
    buf.len() != orig_len
}

pub(super) fn write_clipboard_text(text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return false;
        }
        let ok = (|| {
            let _ = EmptyClipboard();
            let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len).ok()?;
            let ptr = GlobalLock(hmem) as *mut u16;
            if ptr.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            SetClipboardData(CF_UNICODETEXT, windows::Win32::Foundation::HANDLE(hmem.0)).ok()?;
            Some(())
        })()
        .is_some();
        let _ = CloseClipboard();
        ok
    }
}

pub(super) fn read_clipboard_text() -> Option<String> {
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let ptr =
                GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0 as *mut _)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 1024 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(h.0 as *mut _));
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub(super) fn infer_calendar_provider(url: &str) -> CalendarProvider {
    let lower = url.to_ascii_lowercase();
    if lower.contains("google.com") {
        CalendarProvider::Google
    } else if lower.contains("outlook.")
        || lower.contains("office365.")
        || lower.contains("live.com")
    {
        CalendarProvider::Outlook
    } else if lower.contains("icloud.com") || lower.starts_with("webcal://") {
        CalendarProvider::ICloud
    } else {
        CalendarProvider::Custom
    }
}

pub(super) fn submit_calendar_form(st: &mut SettingsState) -> Option<(EventBus, Config)> {
    let url = st.cal.url.trim().trim_matches('"').to_string();
    if url.is_empty() {
        st.cal.error =
            Some("Paste an https://, webcal://, or local .ics file path first".to_string());
        return None;
    }
    let lower = url.to_ascii_lowercase();
    let looks_valid = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("webcal://")
        || lower.starts_with("webcals://")
        || lower.ends_with(".ics")
        || std::path::Path::new(&url).exists();
    if !looks_valid {
        st.cal.error = Some(
            "URL must start with https://, webcal://, or point to a local .ics file".to_string(),
        );
        return None;
    }
    let name = if st.cal.name.trim().is_empty() {
        st.cal.provider.default_name().to_string()
    } else {
        st.cal.name.trim().to_string()
    };
    let color = CAL_PRESET_COLORS[st.cal.color_idx % CAL_PRESET_COLORS.len()].to_string();
    let msg = if let Some(idx) = st.cal.edit_idx {
        if let Some(existing) = st.config.calendar.feeds.get_mut(idx) {
            existing.name = name.clone();
            existing.url = url;
            existing.color = Some(color);
        }
        format!("Updated \"{name}\" — syncing now")
    } else {
        st.config.calendar.feeds.push(CalendarFeedConfig {
            name: name.clone(),
            url,
            color: Some(color),
            enabled: true,
        });
        format!("Connected \"{name}\" — syncing now")
    };
    st.cal.open = false;
    st.cal.edit_idx = None;
    st.cal.url.clear();
    st.cal.error = None;
    st.cal.test_state = CalTestState::Idle;
    st.cal.test_rx = None;
    Some(commit_instant_save(st, Some(msg)))
}

pub(super) fn tail_display(s: &str, max_chars: usize, show_caret: bool) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = if chars.len() > max_chars && max_chars > 2 {
        let start = chars.len() - (max_chars - 1);
        let tail: String = chars[start..].iter().collect();
        format!("…{tail}")
    } else {
        s.to_string()
    };
    if show_caret {
        out.push('|');
    }
    out
}

fn friendly_feed_url(url: &str) -> String {
    let trimmed = url.trim();
    for prefix in ["https://", "http://", "webcal://", "webcals://"] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            let host = rest.split('/').next().unwrap_or(rest);
            return format!("{host}  ·  iCal subscription");
        }
    }
    if let Some(fname) = std::path::Path::new(trimmed)
        .file_name()
        .and_then(|n| n.to_str())
    {
        return format!("{fname}  ·  Local .ics file");
    }
    trimmed.to_string()
}

fn parse_hex_rgba(raw: &str, alpha: f32) -> ColorRgba {
    let hex = raw.trim().trim_start_matches('#');
    let rgb = if hex.len() == 6 {
        u32::from_str_radix(hex, 16).unwrap_or(0x3B82F6)
    } else {
        0x3B82F6
    };
    ColorRgba {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn paint_calendar_tab(
    rt: &ID2D1HwndRenderTarget,
    st: &mut SettingsState,
    content_l: f32,
    content_r: f32,
    start_y: f32,
    clip_top: f32,
    clip_bot: f32,
    hovered: Option<HitAction>,
    tokens: FluentTokens,
) -> f32 {
    let border_b = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_border), None)
            .ok()
    };
    let input_b = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(tokens.input_bg), None)
            .ok()
    };
    let accent_b = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent), None).ok() };
    let accent_soft = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent_soft), None)
            .ok()
    };
    let tp = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
            .ok()
    };
    let ts = unsafe {
        rt.CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
            .ok()
    };
    let danger_b = unsafe { rt.CreateSolidColorBrush(&to_d2d_color(tokens.danger), None).ok() };

    let mut cur_y = start_y + 4.0;

    // Section 1: Connect a Calendar (4 spacious provider cards)
    if let Some(sb) = ts.as_ref() {
        let hdr: Vec<u16> = "ADD A CALENDAR".encode_utf16().collect();
        unsafe {
            rt.DrawText(
                &hdr,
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

    let card_gap = 10.0;
    let total_w = (content_r - content_l).max(1.0);
    let prov_w = (total_w - card_gap * 3.0) / 4.0;
    let prov_h = 64.0;
    for (i, &prov) in CalendarProvider::ALL.iter().enumerate() {
        let bl = content_l + (i as f32) * (prov_w + card_gap);
        let r = (bl, cur_y, bl + prov_w, cur_y + prov_h);
        let act = HitAction::CalStartAdd(prov);
        push_clipped_hit(&mut st.hit_regions, r, clip_top, clip_bot, act);
        let is_selected = st.cal.open && st.cal.provider == prov;
        let is_hov = hovered == Some(act);
        let brand_col = parse_hex_rgba(CAL_PRESET_COLORS[prov.default_color_idx()], 1.0);
        let fill = if is_selected {
            brand_col.with_alpha(if tokens.is_dark { 0.20 } else { 0.12 })
        } else if is_hov {
            tokens.card_bg_elevated
        } else {
            tokens.card_bg
        };
        let bd = if is_selected {
            brand_col.with_alpha(0.75)
        } else {
            tokens.card_border
        };
        unsafe {
            paint_elevated_card(
                rt,
                D2D_RECT_F {
                    left: r.0,
                    top: r.1,
                    right: r.2,
                    bottom: r.3,
                },
                RADIUS_CARD,
                fill,
                bd,
                tokens,
            );
            let badge_sz = 28.0;
            let badge_rect = D2D_RECT_F {
                left: r.0 + 11.0,
                top: r.1 + (prov_h - badge_sz) * 0.5,
                right: r.0 + 11.0 + badge_sz,
                bottom: r.1 + (prov_h + badge_sz) * 0.5,
            };
            paint_icon_badge(
                rt,
                badge_rect,
                7.5,
                prov.icon(),
                &st.icon_sm_fmt,
                brand_col.with_alpha(if tokens.is_dark { 0.24 } else { 0.14 }),
                Some(brand_col.with_alpha(0.38)),
                brand_col,
            );
            if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                let lbl: Vec<u16> = prov.label().encode_utf16().collect();
                rt.DrawText(
                    &lbl,
                    &st.label_fmt,
                    &D2D_RECT_F {
                        left: badge_rect.right + 9.0,
                        top: r.1 + 12.0,
                        right: r.2 - 8.0,
                        bottom: r.1 + 32.0,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                let sub: Vec<u16> = prov.subtitle().encode_utf16().collect();
                rt.DrawText(
                    &sub,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: badge_rect.right + 9.0,
                        top: r.1 + 31.0,
                        right: r.2 - 8.0,
                        bottom: r.1 + 50.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
    }
    cur_y += prov_h + 12.0;

    // Section 2: Inline "Connect Calendar" Form
    if st.cal.open {
        let is_editing = st.cal.edit_idx.is_some();
        let has_err =
            st.cal.error.is_some() || matches!(st.cal.test_state, CalTestState::Err(_));
        let has_banner =
            st.cal.error.is_some() || !matches!(st.cal.test_state, CalTestState::Idle);
        let form_h = if has_banner { 226.0 } else { 190.0 };
        let brand_col =
            parse_hex_rgba(CAL_PRESET_COLORS[st.cal.color_idx % CAL_PRESET_COLORS.len()], 1.0);
        unsafe {
            paint_elevated_card(
                rt,
                D2D_RECT_F {
                    left: content_l,
                    top: cur_y,
                    right: content_r,
                    bottom: cur_y + form_h,
                },
                RADIUS_CARD,
                tokens.card_bg_elevated,
                brand_col.with_alpha(0.65),
                tokens,
            );

            let hint_rect = D2D_RECT_F {
                left: content_l + 14.0,
                top: cur_y + 12.0,
                right: content_r - 14.0,
                bottom: cur_y + 38.0,
            };
            paint_badge_pill(
                rt,
                hint_rect,
                RADIUS_CONTROL,
                tokens.input_bg,
                Some(tokens.divider),
            );
            if let Some(sb) = ts.as_ref() {
                draw_fluent_glyph(
                    rt,
                    &st.icon_sm_fmt,
                    sb,
                    '\u{E946}',
                    D2D_RECT_F {
                        left: hint_rect.left + 6.0,
                        top: hint_rect.top,
                        right: hint_rect.left + 26.0,
                        bottom: hint_rect.bottom,
                    },
                );
                let hint: Vec<u16> = st.cal.provider.hint().encode_utf16().collect();
                rt.DrawText(
                    &hint,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: hint_rect.left + 28.0,
                        top: hint_rect.top,
                        right: hint_rect.right - 10.0,
                        bottom: hint_rect.bottom,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // Row 1: Display Name + Color Swatches
        let swatches_w = (CAL_PRESET_COLORS.len() as f32) * 26.0;
        let sw_start_x = (content_r - 14.0 - swatches_w).max(content_l + 190.0);
        let name_r = (
            content_l + 14.0,
            cur_y + 56.0,
            (sw_start_x - 16.0).max(content_l + 140.0),
            cur_y + 88.0,
        );
        unsafe {
            if let Some(sb) = ts.as_ref() {
                let n_lbl: Vec<u16> = "DISPLAY NAME".encode_utf16().collect();
                rt.DrawText(
                    &n_lbl,
                    &st.section_fmt,
                    &D2D_RECT_F {
                        left: name_r.0 + 2.0,
                        top: cur_y + 42.0,
                        right: name_r.2,
                        bottom: cur_y + 56.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                let c_lbl: Vec<u16> = "COLOR".encode_utf16().collect();
                rt.DrawText(
                    &c_lbl,
                    &st.section_fmt,
                    &D2D_RECT_F {
                        left: sw_start_x,
                        top: cur_y + 42.0,
                        right: content_r - 14.0,
                        bottom: cur_y + 56.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        push_clipped_hit(
            &mut st.hit_regions,
            name_r,
            clip_top,
            clip_bot,
            HitAction::CalFocusField(CalFormField::Name),
        );
        let name_focused = !st.search_focused && st.cal.focus == CalFormField::Name;
        let name_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: name_r.0,
                top: name_r.1,
                right: name_r.2,
                bottom: name_r.3,
            },
            radiusX: RADIUS_CONTROL,
            radiusY: RADIUS_CONTROL,
        };
        unsafe {
            if let Some(ib) = input_b.as_ref() {
                rt.FillRoundedRectangle(&name_rr, ib);
            }
            if name_focused && st.cal.select_all && !st.cal.name.is_empty() {
                if let Some(asb) = accent_soft.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: name_r.0 + 4.0,
                                top: name_r.1 + 4.0,
                                right: name_r.2 - 4.0,
                                bottom: name_r.3 - 4.0,
                            },
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        asb,
                    );
                }
            }
            if let Some(bd) = if name_focused {
                accent_b.as_ref()
            } else {
                border_b.as_ref()
            } {
                rt.DrawRoundedRectangle(&name_rr, bd, if name_focused { 1.3 } else { 0.85 }, None);
            }
            let max_name_chars = (((name_r.2 - name_r.0) - 20.0) / 6.8).max(12.0) as usize;
            let display = if st.cal.name.is_empty() {
                if name_focused {
                    "|".to_string()
                } else {
                    "Calendar name".to_string()
                }
            } else {
                tail_display(&st.cal.name, max_name_chars, name_focused && !st.cal.select_all)
            };
            if let Some(b) = if st.cal.name.is_empty() && !name_focused {
                ts.as_ref()
            } else {
                tp.as_ref()
            } {
                let u16s: Vec<u16> = display.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: name_r.0 + 10.0,
                        top: name_r.1,
                        right: name_r.2 - 10.0,
                        bottom: name_r.3,
                    },
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        let sw_cy = (name_r.1 + name_r.3) * 0.5;
        for (ci, &hex) in CAL_PRESET_COLORS.iter().enumerate() {
            let cx = sw_start_x + (ci as f32) * 26.0 + 11.0;
            push_clipped_hit(
                &mut st.hit_regions,
                (cx - 10.0, sw_cy - 10.0, cx + 10.0, sw_cy + 10.0),
                clip_top,
                clip_bot,
                HitAction::CalSelectColor(ci),
            );
            let col = parse_hex_rgba(hex, 1.0);
            unsafe {
                if let Ok(cb) = rt.CreateSolidColorBrush(&to_d2d_color(col), None) {
                    rt.FillEllipse(
                        &D2D1_ELLIPSE {
                            point: D2D_POINT_2F { x: cx, y: sw_cy },
                            radiusX: 7.5,
                            radiusY: 7.5,
                        },
                        &cb,
                    );
                }
                if st.cal.color_idx == ci {
                    if let Some(pb) = tp.as_ref() {
                        rt.DrawEllipse(
                            &D2D1_ELLIPSE {
                                point: D2D_POINT_2F { x: cx, y: sw_cy },
                                radiusX: 10.2,
                                radiusY: 10.2,
                            },
                            pb,
                            1.5,
                            None,
                        );
                    }
                }
            }
        }

        // Row 2: iCal Feed URL (.ics) + Paste button
        let paste_r = (
            content_r - 86.0,
            cur_y + 110.0,
            content_r - 14.0,
            cur_y + 142.0,
        );
        let url_r = (
            content_l + 14.0,
            cur_y + 110.0,
            paste_r.0 - 8.0,
            cur_y + 142.0,
        );
        unsafe {
            if let Some(sb) = ts.as_ref() {
                let u_lbl: Vec<u16> = "ICAL FEED URL (.ICS)".encode_utf16().collect();
                rt.DrawText(
                    &u_lbl,
                    &st.section_fmt,
                    &D2D_RECT_F {
                        left: url_r.0 + 2.0,
                        top: cur_y + 96.0,
                        right: url_r.2,
                        bottom: cur_y + 110.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        push_clipped_hit(
            &mut st.hit_regions,
            url_r,
            clip_top,
            clip_bot,
            HitAction::CalFocusField(CalFormField::Url),
        );
        push_clipped_hit(
            &mut st.hit_regions,
            paste_r,
            clip_top,
            clip_bot,
            HitAction::CalPasteUrl,
        );
        let url_focused = !st.search_focused && st.cal.focus == CalFormField::Url;
        let url_rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: url_r.0,
                top: url_r.1,
                right: url_r.2,
                bottom: url_r.3,
            },
            radiusX: RADIUS_CONTROL,
            radiusY: RADIUS_CONTROL,
        };
        unsafe {
            if let Some(ib) = input_b.as_ref() {
                rt.FillRoundedRectangle(&url_rr, ib);
            }
            if url_focused && st.cal.select_all && !st.cal.url.is_empty() {
                if let Some(asb) = accent_soft.as_ref() {
                    rt.FillRoundedRectangle(
                        &D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: url_r.0 + 4.0,
                                top: url_r.1 + 4.0,
                                right: url_r.2 - 4.0,
                                bottom: url_r.3 - 4.0,
                            },
                            radiusX: 4.0,
                            radiusY: 4.0,
                        },
                        asb,
                    );
                }
            }
            let url_bd = if has_err {
                danger_b.as_ref()
            } else if url_focused {
                accent_b.as_ref()
            } else {
                border_b.as_ref()
            };
            if let Some(bd) = url_bd {
                rt.DrawRoundedRectangle(
                    &url_rr,
                    bd,
                    if url_focused || has_err { 1.3 } else { 0.85 },
                    None,
                );
            }
            let max_url_chars = (((url_r.2 - url_r.0) - 20.0) / 6.3).max(20.0) as usize;
            let url_disp = if st.cal.url.is_empty() {
                "Paste https://... or webcal://... .ics URL (Ctrl+V)".to_string()
            } else {
                tail_display(&st.cal.url, max_url_chars, url_focused && !st.cal.select_all)
            };
            if let Some(b) = if st.cal.url.is_empty() {
                ts.as_ref()
            } else {
                tp.as_ref()
            } {
                let u16s: Vec<u16> = url_disp.encode_utf16().collect();
                rt.DrawText(
                    &u16s,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: url_r.0 + 10.0,
                        top: url_r.1,
                        right: url_r.2 - 10.0,
                        bottom: url_r.3,
                    },
                    b,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }

            paint_button(
                rt,
                D2D_RECT_F {
                    left: paste_r.0,
                    top: paste_r.1,
                    right: paste_r.2,
                    bottom: paste_r.3,
                },
                "Paste",
                ButtonTone::Secondary,
                hovered == Some(HitAction::CalPasteUrl),
                false,
                &st.value_fmt,
                tokens,
            );
        }

        // Inline validation error or live connection test status banner
        let mut btn_row_y = cur_y + 150.0;
        let banner_info: Option<(ColorRgba, ColorRgba, String)> =
            if let Some(err_msg) = st.cal.error.as_deref() {
                Some((tokens.danger_soft, tokens.danger, format!("✕  {err_msg}")))
            } else {
                match &st.cal.test_state {
                    CalTestState::Idle => None,
                    CalTestState::Testing => Some((
                        tokens.accent_soft,
                        tokens.accent,
                        "Testing calendar feed…".to_string(),
                    )),
                    CalTestState::Ok(msg) => {
                        Some((tokens.success_soft, tokens.success, format!("✓  {msg}")))
                    }
                    CalTestState::Err(msg) => {
                        Some((tokens.danger_soft, tokens.danger, format!("✕  {msg}")))
                    }
                }
            };
        if let Some((bg_col, fg_col, msg)) = banner_info {
            let b_rect = D2D_RECT_F {
                left: content_l + 14.0,
                top: cur_y + 148.0,
                right: content_r - 14.0,
                bottom: cur_y + 176.0,
            };
            unsafe {
                paint_badge_pill(
                    rt,
                    b_rect,
                    RADIUS_CONTROL,
                    bg_col,
                    Some(fg_col.with_alpha(0.45)),
                );
                if let Ok(fb) = rt.CreateSolidColorBrush(&to_d2d_color(fg_col), None) {
                    let u16s: Vec<u16> = msg.encode_utf16().collect();
                    rt.DrawText(
                        &u16s,
                        &st.sub_fmt,
                        &D2D_RECT_F {
                            left: b_rect.left + 10.0,
                            top: b_rect.top,
                            right: b_rect.right - 10.0,
                            bottom: b_rect.bottom,
                        },
                        &fb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }
            }
            btn_row_y = cur_y + 184.0;
        }

        // Row 3: Test | Cancel & Connect/Save
        let test_r = (
            content_l + 14.0,
            btn_row_y,
            content_l + 118.0,
            btn_row_y + 32.0,
        );
        let add_r = (
            content_r - 144.0,
            btn_row_y,
            content_r - 14.0,
            btn_row_y + 32.0,
        );
        let cancel_r = (
            add_r.0 - 82.0,
            btn_row_y,
            add_r.0 - 8.0,
            btn_row_y + 32.0,
        );
        let can_add = !st.cal.url.trim().is_empty();
        let is_testing = matches!(st.cal.test_state, CalTestState::Testing);
        push_clipped_hit(
            &mut st.hit_regions,
            test_r,
            clip_top,
            clip_bot,
            HitAction::CalTestUrl,
        );
        push_clipped_hit(
            &mut st.hit_regions,
            add_r,
            clip_top,
            clip_bot,
            HitAction::CalSubmitAdd,
        );
        push_clipped_hit(
            &mut st.hit_regions,
            cancel_r,
            clip_top,
            clip_bot,
            HitAction::CalCancelAdd,
        );
        unsafe {
            paint_button(
                rt,
                D2D_RECT_F {
                    left: test_r.0,
                    top: test_r.1,
                    right: test_r.2,
                    bottom: test_r.3,
                },
                if is_testing { "Testing…" } else { "Test Feed" },
                ButtonTone::Secondary,
                hovered == Some(HitAction::CalTestUrl),
                !can_add || is_testing,
                &st.value_fmt,
                tokens,
            );
            paint_button(
                rt,
                D2D_RECT_F {
                    left: cancel_r.0,
                    top: cancel_r.1,
                    right: cancel_r.2,
                    bottom: cancel_r.3,
                },
                "Cancel",
                ButtonTone::Ghost,
                hovered == Some(HitAction::CalCancelAdd),
                false,
                &st.value_fmt,
                tokens,
            );
            paint_button(
                rt,
                D2D_RECT_F {
                    left: add_r.0,
                    top: add_r.1,
                    right: add_r.2,
                    bottom: add_r.3,
                },
                if is_editing {
                    "Save Changes"
                } else {
                    "+ Connect Calendar"
                },
                ButtonTone::Primary,
                hovered == Some(HitAction::CalSubmitAdd),
                !can_add,
                &st.value_fmt,
                tokens,
            );
        }
        cur_y += form_h + SECTION_GAP_DIP;
    }

    // Section 3: Sync Schedule
    if let Some(sb) = ts.as_ref() {
        let hdr: Vec<u16> = "SYNC SCHEDULE".encode_utf16().collect();
        unsafe {
            rt.DrawText(
                &hdr,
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

    let sync_card_h = ROW_H_DIP * 2.0;
    unsafe {
        paint_card_group(
            rt,
            D2D_RECT_F {
                left: content_l,
                top: cur_y,
                right: content_r,
                bottom: cur_y + sync_card_h,
            },
            &[cur_y + ROW_H_DIP],
            54.0,
            14.0,
            tokens,
        );
        paint_icon_badge(
            rt,
            D2D_RECT_F {
                left: content_l + 14.0,
                top: cur_y + (ROW_H_DIP - 28.0) * 0.5,
                right: content_l + 42.0,
                bottom: cur_y + (ROW_H_DIP + 28.0) * 0.5,
            },
            7.5,
            '\u{E916}',
            &st.icon_sm_fmt,
            tokens.accent_soft,
            Some(tokens.accent.with_alpha(0.28)),
            tokens.accent,
        );
        if let Some(pb) = tp.as_ref() {
            let lbl: Vec<u16> = "Auto-Refresh Interval".encode_utf16().collect();
            rt.DrawText(
                &lbl,
                &st.label_fmt,
                &D2D_RECT_F {
                    left: content_l + 54.0,
                    top: cur_y + 9.0,
                    right: content_r - 154.0,
                    bottom: cur_y + 29.0,
                },
                pb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        if let Some(sb) = ts.as_ref() {
            let d: Vec<u16> = "Minutes between background calendar refreshes"
                .encode_utf16()
                .collect();
            rt.DrawText(
                &d,
                &st.sub_fmt,
                &D2D_RECT_F {
                    left: content_l + 54.0,
                    top: cur_y + 28.0,
                    right: content_r - 154.0,
                    bottom: cur_y + 47.0,
                },
                sb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    let cap_rect = D2D_RECT_F {
        left: content_r - 14.0 - 124.0,
        top: cur_y + (ROW_H_DIP - 32.0) * 0.5,
        right: content_r - 14.0,
        bottom: cur_y + (ROW_H_DIP + 32.0) * 0.5,
    };
    let val_str = format!("{} min", st.config.calendar.refresh_interval_minutes);
    let (m_rect, p_rect) = unsafe {
        paint_capsule_stepper(
            rt,
            cap_rect,
            &val_str,
            hovered == Some(HitAction::CalRefreshMinus),
            hovered == Some(HitAction::CalRefreshPlus),
            &st.value_fmt,
            tokens,
        )
    };
    push_clipped_hit(
        &mut st.hit_regions,
        (m_rect.left, m_rect.top, m_rect.right, m_rect.bottom),
        clip_top,
        clip_bot,
        HitAction::CalRefreshMinus,
    );
    push_clipped_hit(
        &mut st.hit_regions,
        (p_rect.left, p_rect.top, p_rect.right, p_rect.bottom),
        clip_top,
        clip_bot,
        HitAction::CalRefreshPlus,
    );

    // Row 2: Manual Sync Now
    let row2_y = cur_y + ROW_H_DIP;
    let sync_btn = D2D_RECT_F {
        left: content_r - 14.0 - 112.0,
        top: row2_y + (ROW_H_DIP - 32.0) * 0.5,
        right: content_r - 14.0,
        bottom: row2_y + (ROW_H_DIP + 32.0) * 0.5,
    };
    push_clipped_hit(
        &mut st.hit_regions,
        (sync_btn.left, sync_btn.top, sync_btn.right, sync_btn.bottom),
        clip_top,
        clip_bot,
        HitAction::CalSyncNow,
    );
    unsafe {
        paint_icon_badge(
            rt,
            D2D_RECT_F {
                left: content_l + 14.0,
                top: row2_y + (ROW_H_DIP - 28.0) * 0.5,
                right: content_l + 42.0,
                bottom: row2_y + (ROW_H_DIP + 28.0) * 0.5,
            },
            7.5,
            '\u{E72C}',
            &st.icon_sm_fmt,
            tokens.accent_soft,
            Some(tokens.accent.with_alpha(0.28)),
            tokens.accent,
        );
        if let Some(pb) = tp.as_ref() {
            let lbl: Vec<u16> = "Sync Calendars Now".encode_utf16().collect();
            rt.DrawText(
                &lbl,
                &st.label_fmt,
                &D2D_RECT_F {
                    left: content_l + 54.0,
                    top: row2_y + 9.0,
                    right: sync_btn.left - 12.0,
                    bottom: row2_y + 29.0,
                },
                pb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        if let Some(sb) = ts.as_ref() {
            let d: Vec<u16> = "Fetch latest events from all connected .ics feeds"
                .encode_utf16()
                .collect();
            rt.DrawText(
                &d,
                &st.sub_fmt,
                &D2D_RECT_F {
                    left: content_l + 54.0,
                    top: row2_y + 28.0,
                    right: sync_btn.left - 12.0,
                    bottom: row2_y + 47.0,
                },
                sb,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
        paint_button(
            rt,
            sync_btn,
            "Sync Now",
            ButtonTone::Secondary,
            hovered == Some(HitAction::CalSyncNow),
            false,
            &st.value_fmt,
            tokens,
        );
    }
    cur_y += sync_card_h + SECTION_GAP_DIP;

    // Section 4: Connected Calendars
    let feeds = st.config.calendar.feeds.clone();
    if let Some(sb) = ts.as_ref() {
        let hdr_txt = if feeds.is_empty() {
            "CONNECTED CALENDARS".to_string()
        } else {
            format!("CONNECTED CALENDARS  ·  {}", feeds.len())
        };
        let hdr: Vec<u16> = hdr_txt.encode_utf16().collect();
        unsafe {
            rt.DrawText(
                &hdr,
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

    if feeds.is_empty() {
        let empty_h = 74.0;
        unsafe {
            paint_card_group(
                rt,
                D2D_RECT_F {
                    left: content_l,
                    top: cur_y,
                    right: content_r,
                    bottom: cur_y + empty_h,
                },
                &[],
                0.0,
                0.0,
                tokens,
            );
            paint_icon_badge(
                rt,
                D2D_RECT_F {
                    left: content_l + 16.0,
                    top: cur_y + (empty_h - 32.0) * 0.5,
                    right: content_l + 48.0,
                    bottom: cur_y + (empty_h + 32.0) * 0.5,
                },
                8.5,
                '\u{E787}',
                &st.icon_fmt,
                tokens.card_bg_elevated,
                Some(tokens.card_border),
                tokens.text_secondary,
            );
            if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                let t1: Vec<u16> = "No calendars connected yet".encode_utf16().collect();
                rt.DrawText(
                    &t1,
                    &st.label_fmt,
                    &D2D_RECT_F {
                        left: content_l + 60.0,
                        top: cur_y + 16.0,
                        right: content_r - 16.0,
                        bottom: cur_y + 36.0,
                    },
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
                let t2: Vec<u16> =
                    "Pick Google, Outlook, iCloud, or Custom .ics above to sync your agenda."
                        .encode_utf16()
                        .collect();
                rt.DrawText(
                    &t2,
                    &st.sub_fmt,
                    &D2D_RECT_F {
                        left: content_l + 60.0,
                        top: cur_y + 36.0,
                        right: content_r - 16.0,
                        bottom: cur_y + 56.0,
                    },
                    sb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }
        cur_y += empty_h + 14.0;
    } else {
        let feed_row_h = 56.0;
        let card_top = cur_y;
        let div_ys: Vec<f32> = (1..feeds.len())
            .map(|i| card_top + (i as f32) * feed_row_h)
            .collect();
        let card_bot = card_top + (feeds.len() as f32) * feed_row_h;
        unsafe {
            paint_card_group(
                rt,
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

        for (idx, feed) in feeds.iter().enumerate() {
            let fy = card_top + (idx as f32) * feed_row_h;
            let badge_r = (
                content_l + 14.0,
                fy + (feed_row_h - 28.0) * 0.5,
                content_l + 42.0,
                fy + (feed_row_h + 28.0) * 0.5,
            );
            let color_act = HitAction::CalCycleFeedColor(idx);
            push_clipped_hit(&mut st.hit_regions, badge_r, clip_top, clip_bot, color_act);
            let color_hex = feed
                .color
                .as_deref()
                .unwrap_or(CAL_PRESET_COLORS[idx % CAL_PRESET_COLORS.len()]);
            let dot_col = parse_hex_rgba(color_hex, if feed.enabled { 1.0 } else { 0.45 });
            let color_hov = hovered == Some(color_act);
            unsafe {
                paint_icon_badge(
                    rt,
                    D2D_RECT_F {
                        left: badge_r.0,
                        top: badge_r.1,
                        right: badge_r.2,
                        bottom: badge_r.3,
                    },
                    7.5,
                    '\u{E787}',
                    &st.icon_sm_fmt,
                    dot_col.with_alpha(if tokens.is_dark { 0.24 } else { 0.16 }),
                    Some(dot_col.with_alpha(if color_hov { 0.95 } else { 0.42 })),
                    dot_col,
                );
            }

            let toggle_r = (
                content_r - 128.0,
                fy + (feed_row_h - 24.0) * 0.5,
                content_r - 84.0,
                fy + (feed_row_h + 24.0) * 0.5,
            );
            let edit_r = (
                content_r - 74.0,
                fy + (feed_row_h - 28.0) * 0.5,
                content_r - 46.0,
                fy + (feed_row_h + 28.0) * 0.5,
            );
            let del_r = (
                content_r - 40.0,
                fy + (feed_row_h - 28.0) * 0.5,
                content_r - 12.0,
                fy + (feed_row_h + 28.0) * 0.5,
            );
            push_clipped_hit(
                &mut st.hit_regions,
                toggle_r,
                clip_top,
                clip_bot,
                HitAction::CalToggleFeed(idx),
            );
            push_clipped_hit(
                &mut st.hit_regions,
                edit_r,
                clip_top,
                clip_bot,
                HitAction::CalStartEdit(idx),
            );
            push_clipped_hit(
                &mut st.hit_regions,
                del_r,
                clip_top,
                clip_bot,
                HitAction::CalRemoveFeed(idx),
            );

            unsafe {
                if let (Some(pb), Some(sb)) = (tp.as_ref(), ts.as_ref()) {
                    let name_u16: Vec<u16> = feed.name.encode_utf16().collect();
                    rt.DrawText(
                        &name_u16,
                        &st.label_fmt,
                        &D2D_RECT_F {
                            left: content_l + 54.0,
                            top: fy + 9.0,
                            right: toggle_r.0 - 12.0,
                            bottom: fy + 29.0,
                        },
                        if feed.enabled { pb } else { sb },
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                    let summary = friendly_feed_url(&feed.url);
                    let url_u16: Vec<u16> = summary.encode_utf16().collect();
                    rt.DrawText(
                        &url_u16,
                        &st.sub_fmt,
                        &D2D_RECT_F {
                            left: content_l + 54.0,
                            top: fy + 28.0,
                            right: toggle_r.0 - 12.0,
                            bottom: fy + 47.0,
                        },
                        sb,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                        DWRITE_MEASURING_MODE_NATURAL,
                    );
                }

                paint_toggle_switch(
                    rt,
                    D2D_RECT_F {
                        left: toggle_r.0,
                        top: toggle_r.1,
                        right: toggle_r.2,
                        bottom: toggle_r.3,
                    },
                    if feed.enabled { 1.0 } else { 0.0 },
                    hovered == Some(HitAction::CalToggleFeed(idx)),
                    tokens,
                );

                let edit_hov = hovered == Some(HitAction::CalStartEdit(idx))
                    || st.cal.edit_idx == Some(idx);
                let edit_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: edit_r.0,
                        top: edit_r.1,
                        right: edit_r.2,
                        bottom: edit_r.3,
                    },
                    radiusX: RADIUS_CHIP,
                    radiusY: RADIUS_CHIP,
                };
                if edit_hov {
                    if let Ok(eb) =
                        rt.CreateSolidColorBrush(&to_d2d_color(tokens.accent_soft), None)
                    {
                        rt.FillRoundedRectangle(&edit_rr, &eb);
                    }
                }
                if let Some(fg) = if edit_hov {
                    accent_b.as_ref()
                } else {
                    ts.as_ref()
                } {
                    draw_fluent_glyph(rt, &st.icon_sm_fmt, fg, '\u{E70F}', edit_rr.rect);
                }

                let del_hov = hovered == Some(HitAction::CalRemoveFeed(idx));
                let del_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: del_r.0,
                        top: del_r.1,
                        right: del_r.2,
                        bottom: del_r.3,
                    },
                    radiusX: RADIUS_CHIP,
                    radiusY: RADIUS_CHIP,
                };
                if del_hov {
                    if let Ok(db) =
                        rt.CreateSolidColorBrush(&to_d2d_color(tokens.danger_soft), None)
                    {
                        rt.FillRoundedRectangle(&del_rr, &db);
                    }
                }
                if let Some(fg) = if del_hov {
                    danger_b.as_ref()
                } else {
                    ts.as_ref()
                } {
                    draw_fluent_glyph(rt, &st.icon_sm_fmt, fg, '\u{E74D}', del_rr.rect);
                }
            }
        }
        cur_y = card_bot + 14.0;
    }

    cur_y - start_y
}
