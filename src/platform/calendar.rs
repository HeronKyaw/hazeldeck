use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use tracing::{debug, warn};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};

use crate::config::{CalendarConfig, CalendarFeedConfig};
use crate::ipc::{CalendarEventItem, CalendarSnapshot, EventBus, ShellEvent};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const WINDOW_PAST_DAYS: i64 = 45;
const WINDOW_FUTURE_DAYS: i64 = 120;

const DEFAULT_FEED_COLORS: [u32; 6] = [
    0x3B82F6, // Blue
    0x10B981, // Emerald
    0xF59E0B, // Amber
    0xEC4899, // Pink
    0x8B5CF6, // Violet
    0x06B6D4, // Cyan
];

pub enum CalendarCmd {
    UpdateConfig(CalendarConfig),
    RefreshIfStale,
    RefreshNow,
    Shutdown,
}

/// On-demand background worker that fetches and parses connected iCal (.ics) feeds
/// without blocking the UI thread and with zero idle CPU usage.
pub struct CalendarService {
    tx: Option<Sender<CalendarCmd>>,
    thread: Option<JoinHandle<()>>,
}

impl CalendarService {
    pub fn start(bus: EventBus, initial_config: CalendarConfig) -> Self {
        let (tx, rx) = bounded::<CalendarCmd>(16);
        let handle = thread::Builder::new()
            .name("hazeldeck-calendar".to_string())
            .spawn(move || calendar_worker_loop(bus, rx, initial_config))
            .expect("failed to spawn calendar worker");
        Self {
            tx: Some(tx),
            thread: Some(handle),
        }
    }

    pub fn send(&self, cmd: CalendarCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(cmd);
        }
    }
}

impl Drop for CalendarService {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(CalendarCmd::Shutdown);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn calendar_worker_loop(
    bus: EventBus,
    rx: Receiver<CalendarCmd>,
    mut cfg: CalendarConfig,
) {
    let mut cached = CalendarSnapshot {
        feed_count: active_feeds(&cfg).len(),
        ..Default::default()
    };
    let mut last_sync: Option<Instant> = None;

    // Emit initial feed count so the UI knows immediately if calendars are configured.
    bus.emit(ShellEvent::CalendarChanged(cached.clone()));

    while let Ok(cmd) = rx.recv() {
        match cmd {
            CalendarCmd::Shutdown => break,
            CalendarCmd::UpdateConfig(next) => {
                let changed = next != cfg;
                cfg = next;
                if changed {
                    last_sync = None;
                    cached.feed_count = active_feeds(&cfg).len();
                    if cached.feed_count == 0 {
                        cached.events.clear();
                        cached.loading = false;
                        cached.last_error = None;
                        cached.last_synced_label = None;
                        bus.emit(ShellEvent::CalendarChanged(cached.clone()));
                    } else {
                        sync_all_feeds(&bus, &cfg, &mut cached, &mut last_sync);
                    }
                }
            }
            CalendarCmd::RefreshIfStale => {
                let min_age = Duration::from_secs(cfg.refresh_interval_minutes.max(1) as u64 * 60);
                let is_stale = last_sync.map(|t| t.elapsed() >= min_age).unwrap_or(true);
                if is_stale {
                    sync_all_feeds(&bus, &cfg, &mut cached, &mut last_sync);
                }
            }
            CalendarCmd::RefreshNow => {
                sync_all_feeds(&bus, &cfg, &mut cached, &mut last_sync);
            }
        }
    }
}

fn active_feeds(cfg: &CalendarConfig) -> Vec<&CalendarFeedConfig> {
    cfg.feeds
        .iter()
        .filter(|f| f.enabled && !f.url.trim().is_empty())
        .collect()
}

fn sync_all_feeds(
    bus: &EventBus,
    cfg: &CalendarConfig,
    cached: &mut CalendarSnapshot,
    last_sync: &mut Option<Instant>,
) {
    let feeds = active_feeds(cfg);
    cached.feed_count = feeds.len();
    if feeds.is_empty() {
        cached.events.clear();
        cached.loading = false;
        cached.last_error = None;
        cached.last_synced_label = None;
        bus.emit(ShellEvent::CalendarChanged(cached.clone()));
        return;
    }

    cached.loading = true;
    cached.last_error = None;
    bus.emit(ShellEvent::CalendarChanged(cached.clone()));

    let local = unsafe { GetLocalTime() };
    let today_z = civil_to_days(local.wYear as i32, local.wMonth as i32, local.wDay as i32);
    let win_start = today_z - WINDOW_PAST_DAYS;
    let win_end = today_z + WINDOW_FUTURE_DAYS;
    let utc_offset_min = current_utc_offset_minutes();

    let mut all_events: Vec<CalendarEventItem> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    let mut succeeded = 0usize;

    for (idx, feed) in feeds.iter().enumerate() {
        let color_rgb = feed
            .color
            .as_deref()
            .and_then(parse_hex_rgb)
            .unwrap_or(DEFAULT_FEED_COLORS[idx % DEFAULT_FEED_COLORS.len()]);
        let cal_name = if feed.name.trim().is_empty() {
            format!("Calendar {}", idx + 1)
        } else {
            feed.name.trim().to_string()
        };

        match fetch_ics_source(feed.url.trim()) {
            Ok(body) => {
                let parsed = parse_ics_events(
                    &body,
                    &cal_name,
                    color_rgb,
                    utc_offset_min,
                    win_start,
                    win_end,
                );
                debug!(
                    calendar = %cal_name,
                    events = parsed.len(),
                    "synced calendar feed"
                );
                all_events.extend(parsed);
                succeeded += 1;
            }
            Err(err) => {
                warn!(calendar = %cal_name, error = %err, "calendar feed fetch failed");
                errors.push(format!("{cal_name}: {err}"));
            }
        }
    }

    all_events.sort_by(|a, b| {
        (a.year, a.month, a.day, !a.all_day, a.start_minute.unwrap_or(0), &a.summary).cmp(&(
            b.year,
            b.month,
            b.day,
            !b.all_day,
            b.start_minute.unwrap_or(0),
            &b.summary,
        ))
    });
    all_events.dedup();

    // Only replace cached events if at least one feed succeeded (keep stale cache on total offline)
    if succeeded > 0 || cached.events.is_empty() {
        cached.events = all_events;
    }
    cached.loading = false;
    cached.last_error = if errors.is_empty() {
        None
    } else {
        Some(errors.join(" · "))
    };
    if succeeded > 0 {
        let now = unsafe { GetLocalTime() };
        cached.last_synced_label = Some(format!("{:02}:{:02}", now.wHour, now.wMinute));
        *last_sync = Some(Instant::now());
    }

    bus.emit(ShellEvent::CalendarChanged(cached.clone()));
}

const HTTP_CODE_MARKER: &str = "\n__HAZELDECK_HTTP__:";

/// Tests a calendar `.ics` URL or local file path on-demand and returns the number of
/// parsed events in the active calendar window, or a human-readable error message.
pub fn test_calendar_feed(raw_url: &str) -> Result<usize, String> {
    let body = fetch_ics_source(raw_url)?;
    let local = unsafe { GetLocalTime() };
    let today_z = civil_to_days(local.wYear as i32, local.wMonth as i32, local.wDay as i32);
    let win_start = today_z - WINDOW_PAST_DAYS;
    let win_end = today_z + WINDOW_FUTURE_DAYS;
    let utc_offset_min = current_utc_offset_minutes();
    let events = parse_ics_events(&body, "Test", 0x4285F4, utc_offset_min, win_start, win_end);
    Ok(events.len())
}

fn fetch_ics_source(raw_url: &str) -> Result<String, String> {
    let trimmed = raw_url.trim().trim_matches('"');
    let lower = trimmed.to_ascii_lowercase();
    let body = if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("webcal://")
        || lower.starts_with("webcals://")
    {
        let url = if let Some(rest) = trimmed
            .strip_prefix("webcals://")
            .or_else(|| trimmed.strip_prefix("webcal://"))
        {
            format!("https://{rest}")
        } else {
            trimmed.to_string()
        };
        let out = Command::new("curl.exe")
            .args([
                "-sSL",
                "--max-time",
                "8",
                "--connect-timeout",
                "4",
                "-w",
                "\n__HAZELDECK_HTTP__:%{http_code}",
                &url,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("curl failed: {e}"))?;

        let raw = String::from_utf8_lossy(&out.stdout);
        let (content, http_code) = if let Some(pos) = raw.rfind(HTTP_CODE_MARKER) {
            let code_str = raw[pos + HTTP_CODE_MARKER.len()..].trim();
            (&raw[..pos], code_str.parse::<u16>().unwrap_or(0))
        } else {
            (raw.as_ref(), 0)
        };

        if !out.status.success() && http_code == 0 {
            return Err(format!(
                "Network error (curl exit {:?}) — check your connection",
                out.status.code()
            ));
        }

        match http_code {
            200..=299 => content.to_string(),
            404 => {
                return Err(
                    "HTTP 404 (Not Found) — make the calendar public or use the Secret iCal address"
                        .to_string(),
                );
            }
            401 | 403 => {
                return Err(
                    format!("HTTP {http_code} (Access Denied) — use the Secret iCal address")
                );
            }
            0 => {
                return Err("No HTTP response received from server".to_string());
            }
            code => {
                return Err(format!("HTTP {code} error from calendar server"));
            }
        }
    } else {
        let path_str = trimmed
            .strip_prefix("file:///")
            .or_else(|| trimmed.strip_prefix("file://"))
            .unwrap_or(trimmed);
        std::fs::read_to_string(path_str).map_err(|e| format!("File read failed: {e}"))?
    };

    if !body.contains("BEGIN:VCALENDAR") {
        return Err("Response is not a valid .ics calendar feed (missing VCALENDAR)".to_string());
    }
    Ok(body)
}

fn parse_hex_rgb(raw: &str) -> Option<u32> {
    let hex = raw.trim().trim_start_matches('#');
    if hex.len() == 6 {
        u32::from_str_radix(hex, 16).ok()
    } else {
        None
    }
}

fn current_utc_offset_minutes() -> i64 {
    let local = unsafe { GetLocalTime() };
    let utc = unsafe { GetSystemTime() };
    let local_min = civil_to_days(local.wYear as i32, local.wMonth as i32, local.wDay as i32)
        * 1440
        + (local.wHour as i64) * 60
        + (local.wMinute as i64);
    let utc_min = civil_to_days(utc.wYear as i32, utc.wMonth as i32, utc.wDay as i32) * 1440
        + (utc.wHour as i64) * 60
        + (utc.wMinute as i64);
    local_min - utc_min
}

// =============================================================================
// RFC 5545 iCalendar (.ics) Parser & Recurrence Expander
// =============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ParsedDateTime {
    year: i32,
    month: i32,
    day: i32,
    minute_of_day: Option<u16>,
    all_day: bool,
}

#[derive(Debug, Default)]
struct RawVEvent {
    summary: String,
    location: String,
    description: String,
    url: Option<String>,
    conference_url: Option<String>,
    dtstart: Option<ParsedDateTime>,
    dtend: Option<ParsedDateTime>,
    duration_minutes: Option<i64>,
    rrule: Option<String>,
    exdates: HashSet<i64>,
    cancelled: bool,
}

/// Unfolds RFC 5545 continuation lines (CRLF or LF followed by a single space or tab).
fn unfold_ics_lines(input: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for raw in input.lines() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some(cont) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if let Some(last) = lines.last_mut() {
                last.push_str(cont);
            }
        } else if !line.is_empty() {
            lines.push(line.to_string());
        }
    }
    lines
}

fn unescape_ics_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push(' '),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(other) => out.push(other),
                None => break,
            }
        } else {
            out.push(c);
        }
    }
    out.trim().to_string()
}

fn parse_ics_datetime(params: &str, value: &str, utc_offset_min: i64) -> Option<ParsedDateTime> {
    let val = value.trim();
    let is_date_param = params.to_ascii_uppercase().contains("VALUE=DATE")
        && !params.to_ascii_uppercase().contains("VALUE=DATE-TIME");

    if is_date_param || (val.len() == 8 && val.chars().all(|c| c.is_ascii_digit())) {
        if val.len() < 8 {
            return None;
        }
        let year = val[0..4].parse::<i32>().ok()?;
        let month = val[4..6].parse::<i32>().ok()?;
        let day = val[6..8].parse::<i32>().ok()?;
        return Some(ParsedDateTime {
            year,
            month,
            day,
            minute_of_day: None,
            all_day: true,
        });
    }

    // YYYYMMDDTHHMMSS[Z]
    let t_idx = val.find('T')?;
    if t_idx < 8 || val.len() < t_idx + 5 {
        return None;
    }
    let year = val[0..4].parse::<i32>().ok()?;
    let month = val[4..6].parse::<i32>().ok()?;
    let day = val[6..8].parse::<i32>().ok()?;
    let hour = val[t_idx + 1..t_idx + 3].parse::<i64>().ok()?;
    let min = val[t_idx + 3..t_idx + 5].parse::<i64>().ok()?;
    let is_utc = val.ends_with('Z') || val.ends_with('z');

    let mut total_min = civil_to_days(year, month, day) * 1440 + hour * 60 + min;
    if is_utc {
        total_min += utc_offset_min;
    }
    let local_days = total_min.div_euclid(1440);
    let local_mod = total_min.rem_euclid(1440) as u16;
    let (ly, lm, ld) = days_to_civil(local_days);

    Some(ParsedDateTime {
        year: ly,
        month: lm,
        day: ld,
        minute_of_day: Some(local_mod),
        all_day: false,
    })
}

fn parse_ics_duration_minutes(raw: &str) -> Option<i64> {
    let s = raw.trim();
    let s = s.strip_prefix('+').unwrap_or(s);
    if s.starts_with('-') {
        return None;
    }
    let s = s.strip_prefix('P')?;
    let mut total = 0i64;
    let mut num = 0i64;
    let mut in_time = false;
    for c in s.chars() {
        match c {
            'T' => in_time = true,
            '0'..='9' => num = num * 10 + (c as i64 - '0' as i64),
            'W' => {
                total += num * 7 * 1440;
                num = 0;
            }
            'D' => {
                total += num * 1440;
                num = 0;
            }
            'H' if in_time => {
                total += num * 60;
                num = 0;
            }
            'M' if in_time => {
                total += num;
                num = 0;
            }
            'S' if in_time => {
                num = 0;
            }
            _ => {}
        }
    }
    if total > 0 { Some(total) } else { None }
}

fn extract_meeting_url(ev: &RawVEvent) -> Option<String> {
    for candidate in [&ev.conference_url, &ev.url] {
        if let Some(u) = candidate.as_deref() {
            let trimmed = u.trim();
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                return Some(trimmed.to_string());
            }
        }
    }
    let haystacks = [ev.location.as_str(), ev.description.as_str()];
    let priority_hosts = [
        "https://meet.google.com/",
        "https://teams.microsoft.com/",
        "https://zoom.us/",
        "zoom.us/j/",
        "webex.com/",
    ];
    for hay in haystacks {
        for needle in priority_hosts {
            if let Some(pos) = hay.find(needle) {
                let start = hay[..pos].rfind("https://").unwrap_or(pos);
                let rest = &hay[start..];
                let end = rest
                    .find(|c: char| c.is_whitespace() || matches!(c, '>' | ')' | '"' | '\'' | '<'))
                    .unwrap_or(rest.len());
                let url = rest[..end].trim_end_matches(['.', ',', ';']);
                if url.starts_with("https://") {
                    return Some(url.to_string());
                }
            }
        }
    }
    None
}

pub fn parse_ics_events(
    ics: &str,
    calendar_name: &str,
    color_rgb: u32,
    utc_offset_min: i64,
    win_start_z: i64,
    win_end_z: i64,
) -> Vec<CalendarEventItem> {
    let lines = unfold_ics_lines(ics);
    let mut out = Vec::new();
    let mut current: Option<RawVEvent> = None;
    let mut in_valarm = false;

    for line in lines {
        if line.eq_ignore_ascii_case("BEGIN:VEVENT") {
            current = Some(RawVEvent::default());
            in_valarm = false;
            continue;
        }
        if line.eq_ignore_ascii_case("END:VEVENT") {
            if let Some(ev) = current.take() {
                if !ev.cancelled {
                    expand_vevent(
                        &ev,
                        calendar_name,
                        color_rgb,
                        utc_offset_min,
                        win_start_z,
                        win_end_z,
                        &mut out,
                    );
                }
            }
            in_valarm = false;
            continue;
        }
        if line.eq_ignore_ascii_case("BEGIN:VALARM") {
            in_valarm = true;
            continue;
        }
        if line.eq_ignore_ascii_case("END:VALARM") {
            in_valarm = false;
            continue;
        }
        if in_valarm {
            continue;
        }
        let Some(ev) = current.as_mut() else {
            continue;
        };
        let Some((lhs, val)) = line.split_once(':') else {
            continue;
        };
        let (prop_name, params) = lhs.split_once(';').unwrap_or((lhs, ""));
        match prop_name.to_ascii_uppercase().as_str() {
            "SUMMARY" => ev.summary = unescape_ics_text(val),
            "LOCATION" => ev.location = unescape_ics_text(val),
            "DESCRIPTION" => ev.description = unescape_ics_text(val),
            "URL" => ev.url = Some(val.trim().to_string()),
            "X-GOOGLE-CONFERENCE" => ev.conference_url = Some(val.trim().to_string()),
            "STATUS" => {
                if val.trim().eq_ignore_ascii_case("CANCELLED") {
                    ev.cancelled = true;
                }
            }
            "DTSTART" => {
                ev.dtstart = parse_ics_datetime(params, val, utc_offset_min);
            }
            "DTEND" => {
                ev.dtend = parse_ics_datetime(params, val, utc_offset_min);
            }
            "DURATION" => {
                ev.duration_minutes = parse_ics_duration_minutes(val);
            }
            "RRULE" => {
                ev.rrule = Some(val.trim().to_string());
            }
            "EXDATE" => {
                for part in val.split(',') {
                    if let Some(dt) = parse_ics_datetime(params, part, utc_offset_min) {
                        ev.exdates.insert(civil_to_days(dt.year, dt.month, dt.day));
                    }
                }
            }
            _ => {}
        }
    }

    out
}

fn expand_vevent(
    ev: &RawVEvent,
    calendar_name: &str,
    color_rgb: u32,
    utc_offset_min: i64,
    win_start_z: i64,
    win_end_z: i64,
    out: &mut Vec<CalendarEventItem>,
) {
    let Some(start) = ev.dtstart else {
        return;
    };
    let summary = if ev.summary.is_empty() {
        "(No title)".to_string()
    } else {
        ev.summary.clone()
    };
    let meeting_url = extract_meeting_url(ev);

    let start_z = civil_to_days(start.year, start.month, start.day);
    let span_days: i64 = if start.all_day {
        if let Some(end) = ev.dtend {
            let end_z = civil_to_days(end.year, end.month, end.day);
            (end_z - start_z).clamp(1, 31)
        } else if let Some(dur_m) = ev.duration_minutes {
            (dur_m / 1440).clamp(1, 31)
        } else {
            1
        }
    } else {
        1
    };

    let end_minute: Option<u16> = if start.all_day {
        None
    } else if let Some(end) = ev.dtend {
        let end_z = civil_to_days(end.year, end.month, end.day);
        if end_z == start_z {
            end.minute_of_day
        } else {
            Some(23 * 60 + 59)
        }
    } else if let (Some(sm), Some(dur_m)) = (start.minute_of_day, ev.duration_minutes) {
        Some(((sm as i64 + dur_m).clamp(0, 1439)) as u16)
    } else {
        None
    };

    let emit_occurrence = |occ_z: i64, out: &mut Vec<CalendarEventItem>| {
        if ev.exdates.contains(&occ_z) {
            return;
        }
        for offset in 0..span_days {
            let day_z = occ_z + offset;
            if day_z < win_start_z || day_z > win_end_z {
                continue;
            }
            let (y, m, d) = days_to_civil(day_z);
            out.push(CalendarEventItem {
                year: y,
                month: m,
                day: d,
                start_minute: start.minute_of_day,
                end_minute,
                all_day: start.all_day,
                summary: summary.clone(),
                location: ev.location.clone(),
                calendar_name: calendar_name.to_string(),
                color_rgb,
                meeting_url: meeting_url.clone(),
            });
        }
    };

    let Some(rrule) = ev.rrule.as_deref() else {
        emit_occurrence(start_z, out);
        return;
    };

    // Parse basic RRULE fields
    let mut freq = "";
    let mut interval: i64 = 1;
    let mut count: Option<usize> = None;
    let mut until_z: Option<i64> = None;
    let mut byday: Vec<i32> = Vec::new(); // 0=Sun..6=Sat

    for part in rrule.split(';') {
        if let Some((k, v)) = part.split_once('=') {
            match k.to_ascii_uppercase().as_str() {
                "FREQ" => freq = v,
                "INTERVAL" => {
                    if let Ok(n) = v.parse::<i64>() {
                        interval = n.max(1);
                    }
                }
                "COUNT" => {
                    if let Ok(n) = v.parse::<usize>() {
                        count = Some(n);
                    }
                }
                "UNTIL" => {
                    if let Some(dt) = parse_ics_datetime("", v, utc_offset_min) {
                        until_z = Some(civil_to_days(dt.year, dt.month, dt.day));
                    }
                }
                "BYDAY" => {
                    for token in v.split(',') {
                        let suffix = if token.len() >= 2 {
                            &token[token.len() - 2..]
                        } else {
                            token
                        };
                        let dow = match suffix.to_ascii_uppercase().as_str() {
                            "SU" => Some(0),
                            "MO" => Some(1),
                            "TU" => Some(2),
                            "WE" => Some(3),
                            "TH" => Some(4),
                            "FR" => Some(5),
                            "SA" => Some(6),
                            _ => None,
                        };
                        if let Some(d) = dow {
                            if !byday.contains(&d) {
                                byday.push(d);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let max_z = until_z.map(|u| u.min(win_end_z)).unwrap_or(win_end_z);
    if start_z > max_z {
        return;
    }

    let mut emitted_count = 0usize;
    let cap = count.unwrap_or(500).min(500);

    match freq.to_ascii_uppercase().as_str() {
        "DAILY" => {
            let mut z = start_z;
            if count.is_none() && z < win_start_z {
                let skip = (win_start_z - z) / interval;
                z += skip * interval;
            }
            while z <= max_z && emitted_count < cap {
                emit_occurrence(z, out);
                emitted_count += 1;
                z += interval;
            }
        }
        "WEEKLY" => {
            if byday.is_empty() {
                let mut z = start_z;
                let step = interval * 7;
                if count.is_none() && z < win_start_z {
                    let skip = (win_start_z - z) / step;
                    z += skip * step;
                }
                while z <= max_z && emitted_count < cap {
                    emit_occurrence(z, out);
                    emitted_count += 1;
                    z += step;
                }
            } else {
                byday.sort_unstable();
                let start_dow = ((start_z + 4).rem_euclid(7)) as i32; // 0=Sun..6=Sat
                let mut week_sun = start_z - start_dow as i64;
                let step = interval * 7;
                if count.is_none() && week_sun + 6 < win_start_z {
                    let skip = (win_start_z - (week_sun + 6)) / step;
                    week_sun += skip * step;
                }
                while week_sun <= max_z && emitted_count < cap {
                    for &d in &byday {
                        let cand = week_sun + d as i64;
                        if cand < start_z {
                            continue;
                        }
                        if cand > max_z || emitted_count >= cap {
                            break;
                        }
                        emit_occurrence(cand, out);
                        emitted_count += 1;
                    }
                    week_sun += step;
                }
            }
        }
        "MONTHLY" => {
            let mut ym_idx = start.year * 12 + (start.month - 1);
            while emitted_count < cap {
                let y = ym_idx.div_euclid(12);
                let m = ym_idx.rem_euclid(12) + 1;
                let dim = days_in_month(y, m);
                if start.day <= dim {
                    let z = civil_to_days(y, m, start.day);
                    if z > max_z {
                        break;
                    }
                    emit_occurrence(z, out);
                    emitted_count += 1;
                }
                ym_idx += interval as i32;
                if civil_to_days(ym_idx.div_euclid(12), ym_idx.rem_euclid(12) + 1, 1) > max_z {
                    break;
                }
            }
        }
        "YEARLY" => {
            let mut y = start.year;
            while emitted_count < cap {
                let dim = days_in_month(y, start.month);
                if start.day <= dim {
                    let z = civil_to_days(y, start.month, start.day);
                    if z > max_z {
                        break;
                    }
                    emit_occurrence(z, out);
                    emitted_count += 1;
                }
                y += interval as i32;
                if civil_to_days(y, 1, 1) > max_z {
                    break;
                }
            }
        }
        _ => {
            emit_occurrence(start_z, out);
        }
    }
}

fn is_leap_year(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || (y % 400 == 0)
}

fn days_in_month(y: i32, m: i32) -> i32 {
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

fn civil_to_days(y: i32, m: i32, d: i32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let m = m as i64;
    let d = d as i64;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn days_to_civil(z: i64) -> (i32, i32, i32) {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_timed_utc_all_day_and_meeting_links() {
        let ics = "\
BEGIN:VCALENDAR\r\n\
BEGIN:VEVENT\r\n\
SUMMARY:Design Review\\, Q4\r\n\
LOCATION:Room 4B\r\n\
X-GOOGLE-CONFERENCE:https://meet.google.com/abc-defg-hij\r\n\
DTSTART:20261225T023000Z\r\n\
DTEND:20261225T033000Z\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
SUMMARY:Winter Break\r\n\
DTSTART;VALUE=DATE:20261225\r\n\
DTEND;VALUE=DATE:20261227\r\n\
END:VEVENT\r\n\
BEGIN:VEVENT\r\n\
SUMMARY:Cancelled Sync\r\n\
STATUS:CANCELLED\r\n\
DTSTART:20261225T050000Z\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

        let start_z = civil_to_days(2026, 12, 1);
        let end_z = civil_to_days(2027, 1, 10);
        // UTC+7 (+420 min) -> 02:30Z becomes 09:30 local
        let events = parse_ics_events(ics, "Work", 0x3B82F6, 420, start_z, end_z);
        assert_eq!(events.len(), 3); // 1 timed + 2 days of Winter Break; Cancelled excluded

        let review = events.iter().find(|e| e.summary == "Design Review, Q4").unwrap();
        assert_eq!((review.year, review.month, review.day), (2026, 12, 25));
        assert_eq!(review.start_minute, Some(9 * 60 + 30));
        assert_eq!(review.end_minute, Some(10 * 60 + 30));
        assert_eq!(
            review.meeting_url.as_deref(),
            Some("https://meet.google.com/abc-defg-hij")
        );

        let break_days: Vec<i32> = events
            .iter()
            .filter(|e| e.summary == "Winter Break")
            .map(|e| e.day)
            .collect();
        assert_eq!(break_days, vec![25, 26]);
    }

    #[test]
    fn expands_weekly_byday_recurrence_with_exdate() {
        let ics = "\
BEGIN:VCALENDAR\r\n\
BEGIN:VEVENT\r\n\
SUMMARY:Standup\r\n\
DTSTART:20261221T090000\r\n\
DURATION:PT15M\r\n\
RRULE:FREQ=WEEKLY;BYDAY=MO,WE,FR;COUNT=4\r\n\
EXDATE:20261225T090000\r\n\
END:VEVENT\r\n\
END:VCALENDAR\r\n";

        let start_z = civil_to_days(2026, 12, 1);
        let end_z = civil_to_days(2027, 1, 10);
        let events = parse_ics_events(ics, "Team", 0x10B981, 0, start_z, end_z);
        // 2026-12-21 (Mon), 2026-12-23 (Wed), 2026-12-25 (Fri - excluded), 2026-12-28 (Mon)
        let days: Vec<(i32, i32)> = events.iter().map(|e| (e.month, e.day)).collect();
        assert_eq!(days, vec![(12, 21), (12, 23), (12, 28)]);
        assert_eq!(events[0].start_minute, Some(9 * 60));
        assert_eq!(events[0].end_minute, Some(9 * 60 + 15));
    }
}
