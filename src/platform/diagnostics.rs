use std::fs;
use std::path::{Path, PathBuf};

use crate::config::Config;
use crate::platform::monitors::MonitorInfo;

/// Redacts private iCal feed URLs before writing a shareable diagnostics bundle.
pub fn sanitize_config_toml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for line in raw.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("url =") || trimmed.starts_with("url=") {
            out.push_str("url = \"<redacted>\"\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Writes a sanitized diagnostics report (version, monitor/DPI geometry, sanitized config,
/// and recent log tail) into `log_dir\hazeldeck-diagnostics.txt`.
pub fn export_diagnostics_bundle(
    log_dir: &Path,
    cfg: &Config,
    monitors: &[MonitorInfo],
) -> Result<PathBuf, String> {
    fs::create_dir_all(log_dir).map_err(|e| format!("create log dir: {e}"))?;
    let out_path = log_dir.join("hazeldeck-diagnostics.txt");

    let mut report = String::with_capacity(8192);
    report.push_str(&format!(
        "HazelDeck Diagnostics Report\nVersion: v{}\nArch: {}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::ARCH
    ));

    report.push_str("=== MONITORS ===\n");
    for m in monitors {
        report.push_str(&format!(
            "- {} (primary={}, dpi={}, bounds={}x{}@{},{}, work={}x{}@{},{})\n",
            m.id,
            m.is_primary,
            m.dpi,
            m.bounds.width(),
            m.bounds.height(),
            m.bounds.left,
            m.bounds.top,
            m.work_area.width(),
            m.work_area.height(),
            m.work_area.left,
            m.work_area.top,
        ));
    }

    report.push_str("\n=== SANITIZED CONFIG ===\n");
    match toml::to_string_pretty(cfg) {
        Ok(raw) => report.push_str(&sanitize_config_toml(&raw)),
        Err(err) => report.push_str(&format!("<failed to serialize config: {err}>\n")),
    }

    report.push_str("\n=== RECENT LOG TAIL ===\n");
    let log_file = log_dir.join("hazeldeck.log");
    match fs::read_to_string(&log_file) {
        Ok(log_txt) => {
            let lines: Vec<&str> = log_txt.lines().collect();
            let start = lines.len().saturating_sub(120);
            for line in &lines[start..] {
                report.push_str(line);
                report.push('\n');
            }
        }
        Err(_) => report.push_str("(no hazeldeck.log found yet)\n"),
    }

    fs::write(&out_path, report).map_err(|e| format!("write diagnostics: {e}"))?;
    Ok(out_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_config_redacts_calendar_feed_urls() {
        let raw = "name = \"Work\"\nurl = \"https://secret.example.com/private.ics\"\nenabled = true\n";
        let clean = sanitize_config_toml(raw);
        assert!(!clean.contains("secret.example.com"));
        assert!(clean.contains("url = \"<redacted>\""));
        assert!(clean.contains("enabled = true"));
    }
}
