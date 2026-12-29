use super::*;

pub(super) fn format_mm_ss(ms: u64) -> String {
    let secs = ms / 1000;
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub(super) fn live_playback_pos_ms(np: &NowPlayingInfo) -> u64 {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let elapsed = if np.is_playing && np.position_updated_ms > 0 {
        now_ms.saturating_sub(np.position_updated_ms)
    } else {
        0
    };
    let pos = np.position_ms.saturating_add(elapsed);
    if np.duration_ms > 0 {
        pos.min(np.duration_ms)
    } else {
        pos
    }
}

pub(super) fn current_lyric_index(np: &NowPlayingInfo) -> Option<usize> {
    if np.synced_lyrics.is_empty() || !np.synced_lyrics.iter().any(|l| l.time_ms.is_some()) {
        return None;
    }
    let live_pos = live_playback_pos_ms(np);
    let mut best: Option<usize> = None;
    for (i, line) in np.synced_lyrics.iter().enumerate() {
        if let Some(ts) = line.time_ms {
            if ts <= live_pos + 150 {
                best = Some(i);
            } else {
                break;
            }
        }
    }
    best
}


pub(super) fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}


fn normalize_icon_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn is_generic_icon_token(tok: &str) -> bool {
    matches!(
        tok,
        "app"
            | "apps"
            | "desktop"
            | "client"
            | "windows"
            | "microsoft"
            | "win32"
            | "win"
            | "exe"
            | "lnk"
            | "url"
            | "electron"
            | "squirrel"
            | "update"
            | "setup"
            | "launcher"
            | "system"
            | "prod"
            | "beta"
            | "stable"
            | "release"
            | "main"
            | "ui"
            | "gui"
            | "com"
            | "org"
            | "net"
            | "io"
            | "ai"
            | "uwp"
    )
}

/// Extracts meaningful normalized app identifier tokens from a notification's `PrimaryId`,
/// ignoring directory paths, UWP publisher hashes (`_...`), and dynamic `!` activation suffixes.
fn primary_id_app_tokens(primary_id: &str) -> Vec<String> {
    let trimmed = primary_id.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // File path like `C:\Program Files\Mozilla Firefox\firefox.exe` -> only inspect leaf filename.
    if trimmed.contains('\\') || trimmed.contains('/') {
        let leaf = trimmed.rsplit(['\\', '/']).next().unwrap_or("");
        let stem = leaf
            .strip_suffix(".exe")
            .or_else(|| leaf.strip_suffix(".EXE"))
            .or_else(|| leaf.strip_suffix(".lnk"))
            .or_else(|| leaf.strip_suffix(".LNK"))
            .unwrap_or(leaf);
        let tok = normalize_icon_token(stem);
        if tok.len() >= 3 && !is_generic_icon_token(&tok) {
            return vec![tok];
        }
        return Vec::new();
    }

    // UWP AUMID (`Microsoft.YourPhone_8wekyb3d8bbwe!App...`) or reverse-DNS (`ai.opencode.desktop`):
    // drop everything after `!` (activation/handler suffix) and `_` (publisher hash).
    let before_bang = trimmed.split('!').next().unwrap_or(trimmed);
    let before_pkg = before_bang.split('_').next().unwrap_or(before_bang);
    let mut tokens = Vec::new();
    for seg in before_pkg.split('.') {
        let tok = normalize_icon_token(seg);
        if tok.len() >= 3 && !is_generic_icon_token(&tok) && !tokens.contains(&tok) {
            tokens.push(tok);
        }
    }
    tokens
}

pub(crate) fn find_notification_icon_key(
    cache: &HashMap<String, IconData>,
    app_name: &str,
    primary_id: &str,
) -> Option<String> {
    let compact_app = normalize_icon_token(app_name);
    let id_tokens = primary_id_app_tokens(primary_id);
    let app_valid = compact_app.len() >= 3 && !is_generic_icon_token(&compact_app);
    if !app_valid && id_tokens.is_empty() {
        return None;
    }

    let mut best: Option<(u8, usize, String)> = None;
    for key in cache.keys() {
        let lower_key = key.to_ascii_lowercase();
        let stem = lower_key
            .strip_suffix(".exe")
            .or_else(|| lower_key.strip_suffix(".lnk"))
            .or_else(|| lower_key.strip_suffix(".url"))
            .unwrap_or(&lower_key);
        let compact_stem = normalize_icon_token(stem);
        if compact_stem.len() < 3 || is_generic_icon_token(&compact_stem) {
            continue;
        }

        // Tier 0: Exact match against app_name or a parsed PrimaryId segment.
        let exact_app = app_valid && compact_stem == compact_app;
        let exact_id = id_tokens.iter().any(|t| t == &compact_stem);
        let score = if exact_app || exact_id {
            Some(0u8)
        } else {
            // Tier 1: Prefix match only for sufficiently specific stems (e.g. "telegram" <-> "telegramdesktop").
            let prefix_app = app_valid
                && compact_app.len() >= 4
                && compact_stem.len() >= 4
                && (compact_stem.starts_with(&compact_app)
                    || compact_app.starts_with(&compact_stem));
            let prefix_id = compact_stem.len() >= 4
                && id_tokens.iter().any(|t| {
                    t.len() >= 4 && (t.starts_with(&compact_stem) || compact_stem.starts_with(t))
                });
            if prefix_app || prefix_id {
                Some(1u8)
            } else {
                None
            }
        };

        if let Some(tier) = score {
            let len_diff = if app_valid {
                compact_stem.len().abs_diff(compact_app.len())
            } else {
                compact_stem.len()
            };
            let replace = match &best {
                None => true,
                Some((b_tier, b_diff, b_key)) => {
                    (tier, len_diff, key.as_str()) < (*b_tier, *b_diff, b_key.as_str())
                }
            };
            if replace {
                best = Some((tier, len_diff, key.clone()));
            }
        }
    }
    best.map(|(_, _, k)| k)
}

pub(super) fn notification_category_icon(app_name: &str, title: &str, primary_id: &str) -> (char, ColorRgba) {
    let hay = format!(
        "{} {} {}",
        app_name.to_ascii_lowercase(),
        title.to_ascii_lowercase(),
        primary_id.to_ascii_lowercase()
    );
    let rgb = |r: f32, g: f32, b: f32| ColorRgba { r, g, b, a: 1.0 };
    if hay.contains("mail") || hay.contains("outlook") || hay.contains("gmail") || hay.contains("thunderbird") {
        ('\u{E715}', rgb(0.24, 0.56, 0.96)) // Mail
    } else if hay.contains("discord")
        || hay.contains("slack")
        || hay.contains("teams")
        || hay.contains("telegram")
        || hay.contains("whatsapp")
        || hay.contains("messenger")
        || hay.contains("chat")
        || hay.contains("signal")
    {
        ('\u{E8BD}', rgb(0.45, 0.42, 0.96)) // Chat
    } else if hay.contains("calendar") || hay.contains("reminder") || hay.contains("meeting") {
        ('\u{E787}', rgb(0.95, 0.48, 0.25)) // Calendar
    } else if hay.contains("security")
        || hay.contains("defender")
        || hay.contains("firewall")
        || hay.contains("virus")
        || hay.contains("guard")
    {
        ('\u{EA18}', rgb(0.20, 0.78, 0.48)) // Shield
    } else if hay.contains("chrome")
        || hay.contains("edge")
        || hay.contains("firefox")
        || hay.contains("brave")
        || hay.contains("opera")
        || hay.contains("browser")
    {
        ('\u{E774}', rgb(0.20, 0.68, 0.92)) // Globe
    } else if hay.contains("spotify")
        || hay.contains("music")
        || hay.contains("media")
        || hay.contains("audio")
    {
        ('\u{E8D6}', rgb(0.18, 0.80, 0.44)) // Music
    } else if hay.contains("update") || hay.contains("settings") || hay.contains("system") {
        ('\u{E713}', rgb(0.58, 0.62, 0.70)) // Settings
    } else if hay.contains("steam") || hay.contains("xbox") || hay.contains("game") {
        ('\u{E7FC}', rgb(0.22, 0.62, 0.92)) // Game
    } else if hay.contains("usb") || hay.contains("drive") || hay.contains("bluetooth") {
        ('\u{E88E}', rgb(0.32, 0.64, 0.95)) // Device
    } else if hay.contains("phone") {
        ('\u{E8EA}', rgb(0.28, 0.66, 0.96)) // Phone
    } else {
        ('\u{EA8F}', rgb(0.30, 0.62, 0.96)) // Bell
    }
}


pub(super) fn rgb_u32_to_rgba(rgb: u32, alpha: f32) -> ColorRgba {
    ColorRgba {
        r: ((rgb >> 16) & 0xFF) as f32 / 255.0,
        g: ((rgb >> 8) & 0xFF) as f32 / 255.0,
        b: (rgb & 0xFF) as f32 / 255.0,
        a: alpha,
    }
}

pub(super) fn format_event_time(ev: &CalendarEventItem) -> String {
    if ev.all_day {
        return "All day".to_string();
    }
    match (ev.start_minute, ev.end_minute) {
        (Some(s), Some(e)) if e > s => {
            format!("{:02}:{:02}–{:02}:{:02}", s / 60, s % 60, e / 60, e % 60)
        }
        (Some(s), _) => format!("{:02}:{:02}", s / 60, s % 60),
        _ => "All day".to_string(),
    }
}

pub(super) fn shift_calendar_month(st: &mut FlyoutState, delta: i32) {
    let total = (st.cal_year * 12 + (st.cal_month - 1)) + delta;
    st.cal_year = total.div_euclid(12);
    st.cal_month = total.rem_euclid(12) + 1;
}

#[allow(dead_code)]
pub(super) fn days_in_month(y: i32, m: i32) -> i32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(y) {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

pub(super) fn days_in_year(y: i32) -> i32 {
    if is_leap_year(y) { 366 } else { 365 }
}

pub(super) fn day_of_year(y: i32, m: i32, d: i32) -> i32 {
    let mut sum = 0;
    for mm in 1..m.clamp(1, 12) {
        sum += days_in_month(y, mm);
    }
    sum + d.max(1)
}

/// Howard Hinnant's proleptic Gregorian civil-date to days since 1970-01-01.
pub(super) fn civil_to_days(y: i32, m: i32, d: i32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let d = d as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of `civil_to_days`: converts days since 1970-01-01 to `(year, month, day)`.
pub(super) fn days_to_civil(z: i64) -> (i32, i32, i32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as i32, d as i32)
}

/// Exact ISO-8601 week number (1..=53).
pub(super) fn iso_week_number(y: i32, m: i32, d: i32) -> i32 {
    let z = civil_to_days(y, m, d);
    // 1970-01-01 was Thursday (ISO weekday 4 -> 0=Mon..6=Sun is 3)
    let iso_dow = (z + 3).rem_euclid(7); // 0=Mon..6=Sun
    let thursday_z = z + (3 - iso_dow);
    let (ty, _, _) = days_to_civil(thursday_z);
    let jan4_z = civil_to_days(ty, 1, 4);
    let jan4_dow = (jan4_z + 3).rem_euclid(7);
    let week1_mon_z = jan4_z - jan4_dow;
    ((thursday_z - week1_mon_z) / 7 + 1) as i32
}

pub(super) fn format_relative_days(delta: i64) -> String {
    match delta {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        d if d > 1 => format!("In {d} days"),
        d => format!("{} days ago", -d),
    }
}

pub(super) fn local_utc_offset_label() -> String {
    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };
    let local_min = civil_to_days(local.wYear as i32, local.wMonth as i32, local.wDay as i32)
        * 1440
        + (local.wHour as i64) * 60
        + (local.wMinute as i64);
    let utc_min = civil_to_days(utc.wYear as i32, utc.wMonth as i32, utc.wDay as i32) * 1440
        + (utc.wHour as i64) * 60
        + (utc.wMinute as i64);
    let diff = local_min - utc_min;
    if diff == 0 {
        return "UTC".to_string();
    }
    let sign = if diff >= 0 { '+' } else { '-' };
    let abs_m = diff.abs();
    let h = abs_m / 60;
    let m = abs_m % 60;
    if m == 0 {
        format!("UTC{sign}{h}")
    } else {
        format!("UTC{sign}{h}:{m:02}")
    }
}

pub(super) fn day_of_week(mut y: i32, m: i32, d: i32) -> i32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    (y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d) % 7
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
            SetClipboardData(
                CF_UNICODETEXT,
                windows::Win32::Foundation::HANDLE(hmem.0),
            )
            .ok()?;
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
            let ptr = GlobalLock(windows::Win32::Foundation::HGLOBAL(h.0 as *mut _)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 256 && *ptr.add(len) != 0 {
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

#[cfg(test)]
mod calendar_tests {
    use super::*;

    #[test]
    fn civil_days_roundtrip_and_leap_years() {
        let cases = [
            (1970, 1, 1),
            (2000, 2, 29),
            (2024, 2, 29),
            (2026, 12, 24),
            (2026, 12, 31),
            (2027, 1, 1),
        ];
        for (y, m, d) in cases {
            let z = civil_to_days(y, m, d);
            assert_eq!(days_to_civil(z), (y, m, d));
        }
        assert_eq!(civil_to_days(1970, 1, 1), 0);
        assert_eq!(civil_to_days(2027, 1, 1) - civil_to_days(2026, 12, 31), 1);
    }

    #[test]
    fn iso_week_and_day_of_year_values() {
        assert_eq!(day_of_year(2026, 12, 24), 358);
        assert_eq!(day_of_year(2024, 12, 31), 366);
        assert_eq!(iso_week_number(2026, 1, 1), 1);
        assert_eq!(iso_week_number(2026, 12, 24), 52);
        assert_eq!(iso_week_number(2026, 12, 31), 53);
    }

    #[test]
    fn relative_day_labels() {
        assert_eq!(format_relative_days(0), "Today");
        assert_eq!(format_relative_days(1), "Tomorrow");
        assert_eq!(format_relative_days(-1), "Yesterday");
        assert_eq!(format_relative_days(7), "In 7 days");
        assert_eq!(format_relative_days(-14), "14 days ago");
    }
}
