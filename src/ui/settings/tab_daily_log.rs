use crate::config::{Config, DailyLogConfig};
use crate::daily_log::{format_duration, working_hours_to_minutes};

use super::super::components::ButtonTone;
use super::model::{ActionKind, SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(_cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "WORKING HOURS".to_string(),
            rows: vec![SettingRow {
                key: "daily_log.default_working_hours",
                icon: '\u{E823}',
                label: "Default Working Hours",
                desc: "Daily target working hours shown alongside Calendar (default: 8h)",
                keywords: "working hours target default 8h goal overtime daily log calendar",
                control: SettingControl::Stepper {
                    format: |c| {
                        format_duration(working_hours_to_minutes(
                            c.daily_log.default_working_hours,
                        ))
                    },
                    dec: |c| {
                        let next =
                            ((c.daily_log.default_working_hours * 2.0).round() - 1.0).max(1.0)
                                / 2.0;
                        c.daily_log.default_working_hours = next;
                    },
                    inc: |c| {
                        let next =
                            ((c.daily_log.default_working_hours * 2.0).round() + 1.0).min(48.0)
                                / 2.0;
                        c.daily_log.default_working_hours = next;
                    },
                },
            }],
        },
        SettingsSection {
            title: "STORAGE".to_string(),
            rows: vec![SettingRow {
                key: "daily_log.open_file",
                icon: '\u{E8E5}',
                label: "Daily Log Data File",
                desc: "Open daily_log.toml in your default editor to view or back up entries",
                keywords: "daily_log.toml file storage backup export",
                control: SettingControl::Action {
                    button: "Open File",
                    tone: ButtonTone::Secondary,
                    kind: ActionKind::OpenDailyLogFile,
                },
            }],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    cfg.daily_log = DailyLogConfig::default();
    "Daily Log settings reset to defaults (8h)"
}
