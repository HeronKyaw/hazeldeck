use crate::config::{Config, TaskbarMode};

use super::super::components::ButtonTone;
use super::model::{ActionKind, SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "CUTOVER & SAFETY LATCH".to_string(),
            rows: vec![
                SettingRow {
                    key: "taskbar.mode",
                    icon: '\u{E7F4}',
                    label: "Taskbar Mode",
                    desc: "How HazelDeck manages the stock Windows taskbar",
                    keywords: "windows taskbar hide appbar autohide cutover",
                    control: SettingControl::Dropdown {
                        options: &["Safe Coexist (Auto-Hide)", "Hidden + AppBar", "Untouched"],
                        get: |c| match c.taskbar.mode {
                            TaskbarMode::AutoHideDevGate => 0,
                            TaskbarMode::HiddenWithAppbar => 1,
                            TaskbarMode::Untouched => 2,
                        },
                        set: |c, idx| {
                            c.taskbar.mode = match idx {
                                1 => TaskbarMode::HiddenWithAppbar,
                                2 => TaskbarMode::Untouched,
                                _ => TaskbarMode::AutoHideDevGate,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "taskbar.allow_permanent_hide",
                    icon: '\u{E72E}',
                    label: "Allow Permanent Hide",
                    desc: "Safety latch required before hiding stock taskbar",
                    keywords: "dev gate latch permanent hide safety",
                    control: SettingControl::Switch {
                        get: |c| c.taskbar.allow_permanent_hide,
                        toggle: |c| {
                            c.taskbar.allow_permanent_hide = !c.taskbar.allow_permanent_hide
                        },
                    },
                },
                SettingRow {
                    key: "taskbar.restore_on_exit",
                    icon: '\u{E72C}',
                    label: "Restore Taskbar on Exit",
                    desc: "Automatically restore Windows taskbar when HazelDeck closes",
                    keywords: "restore exit close safety",
                    control: SettingControl::Switch {
                        get: |c| c.taskbar.restore_on_exit,
                        toggle: |c| c.taskbar.restore_on_exit = !c.taskbar.restore_on_exit,
                    },
                },
            ],
        },
        SettingsSection {
            title: "STATUS & RECOVERY".to_string(),
            rows: vec![
                SettingRow {
                    key: "taskbar.effective_mode",
                    icon: '\u{E946}',
                    label: "Effective Mode",
                    desc: "Active taskbar policy after applying safety latch",
                    keywords: "effective mode policy status",
                    control: SettingControl::Readout {
                        value: match cfg.taskbar.effective_mode() {
                            TaskbarMode::AutoHideDevGate => "Auto-Hide Gate (Safe)".to_string(),
                            TaskbarMode::HiddenWithAppbar => "Hidden + AppBar Active".to_string(),
                            TaskbarMode::Untouched => "Untouched".to_string(),
                        },
                        tone: if cfg.taskbar.effective_mode() == TaskbarMode::HiddenWithAppbar {
                            super::model::ReadoutTone::Warning
                        } else {
                            super::model::ReadoutTone::Success
                        },
                    },
                },
                SettingRow {
                    key: "taskbar.restore_now",
                    icon: '\u{E777}',
                    label: "Emergency Recovery",
                    desc: "Immediately restore stock taskbar (Ctrl+Alt+Shift+R)",
                    keywords: "emergency recovery restore taskbar",
                    control: SettingControl::Action {
                        button: "Restore Taskbar",
                        tone: ButtonTone::Danger,
                        kind: ActionKind::RestoreTaskbarNow,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    cfg.taskbar = Config::default().taskbar;
    "Taskbar settings reset to safe defaults"
}
