use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;
use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PCWSTR;

pub const DAILY_LOG_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyLogEntry {
    pub id: u64,
    /// Local date key in `YYYY-MM-DD` format.
    pub date: String,
    /// Task description.
    pub description: String,
    /// Optional start time in minutes from local midnight (`0..=1440`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_minute: Option<u16>,
    /// Optional end time in minutes from local midnight (`0..=1440`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_minute: Option<u16>,
    /// Task duration in minutes (computed from `from_minute..to_minute` or entered directly).
    pub duration_minutes: u32,
}

impl DailyLogEntry {
    pub fn time_range_label(&self) -> Option<String> {
        match (self.from_minute, self.to_minute) {
            (Some(from), Some(to)) => {
                Some(format!("{} – {}", format_time_of_day(from), format_time_of_day(to)))
            }
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DailyLogStore {
    pub schema_version: u32,
    pub next_id: u64,
    pub entries: Vec<DailyLogEntry>,
}

impl Default for DailyLogStore {
    fn default() -> Self {
        Self {
            schema_version: DAILY_LOG_SCHEMA_VERSION,
            next_id: 1,
            entries: Vec::new(),
        }
    }
}

impl DailyLogStore {
    pub fn load_or_default(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }
        match fs::read_to_string(path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(mut store) => {
                    let max_id = store.entries.iter().map(|e| e.id).max().unwrap_or(0);
                    if store.next_id <= max_id {
                        store.next_id = max_id + 1;
                    }
                    store
                }
                Err(err) => {
                    warn!(
                        path = %path.display(),
                        error = %err,
                        "failed to parse daily_log.toml; starting with empty store"
                    );
                    Self::default()
                }
            },
            Err(err) => {
                warn!(
                    path = %path.display(),
                    error = %err,
                    "failed to read daily_log.toml; starting with empty store"
                );
                Self::default()
            }
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create_dir_all {}: {e}", parent.display()))?;
        }
        let serialized = toml::to_string_pretty(self)
            .map_err(|e| format!("serialize daily_log.toml: {e}"))?;
        let tmp_path = path.with_extension("toml.tmp");
        {
            let mut f = File::create(&tmp_path)
                .map_err(|e| format!("create {}: {e}", tmp_path.display()))?;
            f.write_all(serialized.as_bytes())
                .map_err(|e| format!("write {}: {e}", tmp_path.display()))?;
            f.sync_all()
                .map_err(|e| format!("sync {}: {e}", tmp_path.display()))?;
        }
        let src_w = to_wide_null(tmp_path.as_os_str());
        let dst_w = to_wide_null(path.as_os_str());
        unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            )
            .map_err(|e| format!("MoveFileExW {}: {e}", path.display()))?;
        }
        Ok(())
    }

    pub fn add_entry(
        &mut self,
        date: String,
        description: String,
        from_minute: Option<u16>,
        to_minute: Option<u16>,
        duration_minutes: u32,
    ) -> DailyLogEntry {
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let entry = DailyLogEntry {
            id,
            date,
            description: description.trim().to_string(),
            from_minute,
            to_minute,
            duration_minutes,
        };
        self.entries.push(entry.clone());
        entry
    }

    pub fn update_entry(
        &mut self,
        id: u64,
        description: String,
        from_minute: Option<u16>,
        to_minute: Option<u16>,
        duration_minutes: u32,
    ) -> bool {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) {
            entry.description = description.trim().to_string();
            entry.from_minute = from_minute;
            entry.to_minute = to_minute;
            entry.duration_minutes = duration_minutes;
            true
        } else {
            false
        }
    }

    pub fn delete_entry(&mut self, id: u64) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn entries_for_date(&self, date: &str) -> Vec<DailyLogEntry> {
        self.entries
            .iter()
            .filter(|e| e.date == date)
            .cloned()
            .collect()
    }

    pub fn total_minutes_for_date(&self, date: &str) -> u32 {
        self.entries
            .iter()
            .filter(|e| e.date == date)
            .map(|e| e.duration_minutes)
            .sum()
    }

    pub fn format_day_summary(&self, date: &str, target_minutes: u32) -> String {
        let entries = self.entries_for_date(date);
        let total = self.total_minutes_for_date(date);
        let mut out = format!(
            "Daily Log ({date}) — Total: {} / {}\n",
            format_duration(total),
            format_duration(target_minutes)
        );
        for entry in entries {
            if let Some(range) = entry.time_range_label() {
                out.push_str(&format!(
                    "- {} ({}, {})\n",
                    entry.description,
                    range,
                    format_duration(entry.duration_minutes)
                ));
            } else {
                out.push_str(&format!(
                    "- {} ({})\n",
                    entry.description,
                    format_duration(entry.duration_minutes)
                ));
            }
        }
        out
    }
}

pub fn daily_log_path_for_config(config_file: &Path) -> PathBuf {
    config_file
        .parent()
        .map(|p| p.join("daily_log.toml"))
        .unwrap_or_else(|| PathBuf::from("daily_log.toml"))
}

pub fn format_date_key(year: i32, month: i32, day: i32) -> String {
    format!("{year:04}-{month:02}-{day:02}")
}

#[allow(dead_code)]
pub fn today_date_key() -> String {
    let now = unsafe { GetLocalTime() };
    format_date_key(now.wYear as i32, now.wMonth as i32, now.wDay as i32)
}

pub fn working_hours_to_minutes(hours: f32) -> u32 {
    (hours.clamp(0.5, 24.0) * 60.0).round() as u32
}

pub fn format_duration(minutes: u32) -> String {
    let h = minutes / 60;
    let m = minutes % 60;
    match (h, m) {
        (0, 0) => "0m".to_string(),
        (0, m) => format!("{m}m"),
        (h, 0) => format!("{h}h"),
        (h, m) => format!("{h}h {m}m"),
    }
}

pub fn format_time_of_day(minute: u16) -> String {
    let clamped = minute.min(1440);
    let h = clamped / 60;
    let m = clamped % 60;
    format!("{h:02}:{m:02}")
}

/// Computes elapsed minutes between `from_minute` and `to_minute`.
/// Supports overnight spans (e.g. 23:30 -> 00:45 = 75m). Returns `None` when equal.
pub fn duration_from_range(from_minute: u16, to_minute: u16) -> Option<u32> {
    if from_minute > 1440 || to_minute > 1440 || from_minute == to_minute {
        return None;
    }
    if to_minute > from_minute {
        Some((to_minute - from_minute) as u32)
    } else {
        Some(((1440 - from_minute) + to_minute) as u32)
    }
}

/// Parses a time-of-day string into minutes from midnight (`0..=1440`).
/// Accepts formats like `"9:30"`, `"09:30"`, `"14:15"`, `"9:30am"`, `"2:15 pm"`, `"2pm"`,
/// `"0930"`, `"14"`, or `"24:00"`.
pub fn parse_time_of_day(input: &str) -> Option<u16> {
    let raw = input.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }

    let (body, meridiem) = if let Some(s) = raw.strip_suffix("am") {
        (s.trim(), Some(false))
    } else if let Some(s) = raw.strip_suffix("pm") {
        (s.trim(), Some(true))
    } else if let Some(s) = raw.strip_suffix('a') {
        (s.trim(), Some(false))
    } else if let Some(s) = raw.strip_suffix('p') {
        (s.trim(), Some(true))
    } else {
        (raw.as_str(), None)
    };

    let (hour_raw, min_raw): (u16, u16) = if let Some((h_s, m_s)) = body.split_once(':') {
        let h: u16 = h_s.trim().parse().ok()?;
        let m: u16 = m_s.trim().parse().ok()?;
        (h, m)
    } else if body.len() == 4 && body.chars().all(|c| c.is_ascii_digit()) {
        let h: u16 = body[0..2].parse().ok()?;
        let m: u16 = body[2..4].parse().ok()?;
        (h, m)
    } else if body.len() == 3 && body.chars().all(|c| c.is_ascii_digit()) {
        let h: u16 = body[0..1].parse().ok()?;
        let m: u16 = body[1..3].parse().ok()?;
        (h, m)
    } else if body.chars().all(|c| c.is_ascii_digit()) && !body.is_empty() {
        let h: u16 = body.parse().ok()?;
        (h, 0)
    } else {
        return None;
    };

    if min_raw >= 60 {
        return None;
    }

    let hour = match meridiem {
        Some(is_pm) => {
            if hour_raw == 0 || hour_raw > 12 {
                return None;
            }
            match (is_pm, hour_raw) {
                (false, 12) => 0,
                (false, h) => h,
                (true, 12) => 12,
                (true, h) => h + 12,
            }
        }
        None => {
            if hour_raw == 24 && min_raw == 0 {
                return Some(1440);
            }
            if hour_raw > 23 {
                return None;
            }
            hour_raw
        }
    };

    Some(hour * 60 + min_raw)
}

/// Parses flexible duration strings into total minutes (`> 0`).
/// Examples: `"1h 14m"`, `"1h14m"`, `"1h 14"`, `"2h"`, `"45m"`, `"1.5h"`, `"1:14"`,
/// `"1.5"` (hours), `"45"` (minutes).
pub fn parse_duration_minutes(input: &str) -> Option<u32> {
    let raw = input.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }

    // H:MM format (e.g. "1:14" -> 74m)
    if let Some((h_s, m_s)) = raw.split_once(':') {
        let h: u32 = h_s.trim().parse().ok()?;
        let m: u32 = m_s.trim().parse().ok()?;
        if m >= 60 {
            return None;
        }
        let total = h.checked_mul(60)?.checked_add(m)?;
        return (total > 0).then_some(total);
    }

    // Plain number without units: decimal = hours ("1.5" -> 90m), integer = minutes ("45" -> 45m).
    if raw.chars().all(|c| c.is_ascii_digit() || c == '.') {
        if raw.contains('.') {
            let hrs: f64 = raw.parse().ok()?;
            if hrs <= 0.0 || !hrs.is_finite() {
                return None;
            }
            let total = (hrs * 60.0).round() as u32;
            return (total > 0).then_some(total);
        } else {
            let mins: u32 = raw.parse().ok()?;
            return (mins > 0).then_some(mins);
        }
    }

    // Tokenized unit parser: e.g. "1h 14m", "1h14m", "1 hr 14 min", "1.5h", "1h 14"
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut total_mins: f64 = 0.0;
    let mut saw_hours = false;
    let mut saw_any = false;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let num_start = i;
        let mut saw_dot = false;
        while i < bytes.len() && (bytes[i].is_ascii_digit() || (!saw_dot && bytes[i] == b'.')) {
            if bytes[i] == b'.' {
                saw_dot = true;
            }
            i += 1;
        }
        if i == num_start {
            return None;
        }
        let value: f64 = raw[num_start..i].parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let unit_start = i;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        let unit = &raw[unit_start..i];
        match unit {
            "h" | "hr" | "hrs" | "hour" | "hours" => {
                total_mins += value * 60.0;
                saw_hours = true;
                saw_any = true;
            }
            "m" | "min" | "mins" | "minute" | "minutes" => {
                total_mins += value;
                saw_any = true;
            }
            "" if saw_hours => {
                // Allow shorthand like "1h 14" -> 1h 14m
                total_mins += value;
                saw_any = true;
            }
            _ => return None,
        }
    }

    if !saw_any {
        return None;
    }
    let rounded = total_mins.round() as u32;
    (rounded > 0).then_some(rounded)
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_durations_various_formats() {
        assert_eq!(parse_duration_minutes("1h 14m"), Some(74));
        assert_eq!(parse_duration_minutes("1h14m"), Some(74));
        assert_eq!(parse_duration_minutes("1h 14"), Some(74));
        assert_eq!(parse_duration_minutes("1 hr 14 mins"), Some(74));
        assert_eq!(parse_duration_minutes("2h"), Some(120));
        assert_eq!(parse_duration_minutes("45m"), Some(45));
        assert_eq!(parse_duration_minutes("1.5h"), Some(90));
        assert_eq!(parse_duration_minutes("1:14"), Some(74));
        assert_eq!(parse_duration_minutes("1.5"), Some(90));
        assert_eq!(parse_duration_minutes("45"), Some(45));
        assert_eq!(parse_duration_minutes("0m"), None);
        assert_eq!(parse_duration_minutes(""), None);
        assert_eq!(parse_duration_minutes("abc"), None);
    }

    #[test]
    fn parse_time_of_day_and_ranges() {
        assert_eq!(parse_time_of_day("09:30"), Some(570));
        assert_eq!(parse_time_of_day("9:30"), Some(570));
        assert_eq!(parse_time_of_day("14:15"), Some(855));
        assert_eq!(parse_time_of_day("2:15pm"), Some(855));
        assert_eq!(parse_time_of_day("12:00am"), Some(0));
        assert_eq!(parse_time_of_day("12:00pm"), Some(720));
        assert_eq!(parse_time_of_day("0930"), Some(570));
        assert_eq!(parse_time_of_day("25:00"), None);
        assert_eq!(parse_time_of_day("10:60"), None);

        assert_eq!(duration_from_range(570, 644), Some(74));
        assert_eq!(duration_from_range(23 * 60 + 30, 45), Some(75));
        assert_eq!(duration_from_range(600, 600), None);
    }

    #[test]
    fn format_durations_and_store_roundtrip() {
        assert_eq!(format_duration(0), "0m");
        assert_eq!(format_duration(45), "45m");
        assert_eq!(format_duration(60), "1h");
        assert_eq!(format_duration(74), "1h 14m");
        assert_eq!(format_duration(480), "8h");

        let dir = std::env::temp_dir().join(format!("hazeldeck_dlog_test_{}", std::process::id()));
        let path = dir.join("daily_log.toml");

        let mut store = DailyLogStore::default();
        let e1 = store.add_entry(
            "2026-12-29".to_string(),
            "Implement daily log".to_string(),
            Some(540),
            Some(614),
            74,
        );
        let e2 = store.add_entry(
            "2026-12-29".to_string(),
            "Code review".to_string(),
            None,
            None,
            45,
        );
        assert_eq!(store.total_minutes_for_date("2026-12-29"), 119);
        store.save_atomic(&path).expect("save should succeed");

        let mut loaded = DailyLogStore::load_or_default(&path);
        assert_eq!(loaded.entries.len(), 2);
        assert_eq!(loaded.total_minutes_for_date("2026-12-29"), 119);
        assert!(loaded.update_entry(e2.id, "Code review & PR".to_string(), None, None, 60));
        assert_eq!(loaded.total_minutes_for_date("2026-12-29"), 134);
        assert!(loaded.delete_entry(e1.id));
        assert_eq!(loaded.total_minutes_for_date("2026-12-29"), 60);

        let _ = fs::remove_dir_all(&dir);
    }
}
