use crate::config::{Config, OverlayTarget};

use super::super::components::ButtonTone;
use super::model::{ActionKind, SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(_cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "STARTUP & DISPLAYS".to_string(),
            rows: vec![
                SettingRow {
                    key: "general.start_with_windows",
                    icon: '\u{E7E8}',
                    label: "Start with Windows",
                    desc: "Launch HazelDeck automatically when signing in",
                    keywords: "autostart boot login startup",
                    control: SettingControl::Switch {
                        get: |c| c.general.start_with_windows,
                        toggle: |c| c.general.start_with_windows = !c.general.start_with_windows,
                    },
                },
                SettingRow {
                    key: "monitors.active_overlay_target",
                    icon: '\u{E7F4}',
                    label: "Active Overlay Monitor",
                    desc: "Where Search, Launcher, Overview, and HUD appear",
                    keywords: "monitor display screen cursor focused primary",
                    control: SettingControl::Dropdown {
                        options: &["Cursor", "Focused", "Primary"],
                        get: |c| match c.monitors.active_overlay_target {
                            OverlayTarget::Cursor => 0,
                            OverlayTarget::Focused => 1,
                            OverlayTarget::Primary => 2,
                        },
                        set: |c, idx| {
                            c.monitors.active_overlay_target = match idx {
                                1 => OverlayTarget::Focused,
                                2 => OverlayTarget::Primary,
                                _ => OverlayTarget::Cursor,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "general.fullscreen_bypass",
                    icon: '\u{E740}',
                    label: "Fullscreen App Bypass",
                    desc: "Auto-hide bars during fullscreen games and video",
                    keywords: "game video hide fullscreen bypass",
                    control: SettingControl::Switch {
                        get: |c| c.general.fullscreen_bypass,
                        toggle: |c| c.general.fullscreen_bypass = !c.general.fullscreen_bypass,
                    },
                },
            ],
        },
        SettingsSection {
            title: "HARDWARE".to_string(),
            rows: vec![SettingRow {
                key: "media_hw.ddc_ci_enabled",
                icon: '\u{E706}',
                label: "DDC-CI External Brightness",
                desc: "Control external monitor backlight via DDC/CI",
                keywords: "monitor brightness backlight ddc hardware",
                control: SettingControl::Switch {
                    get: |c| c.media_hw.ddc_ci_enabled,
                    toggle: |c| c.media_hw.ddc_ci_enabled = !c.media_hw.ddc_ci_enabled,
                },
            }],
        },
        SettingsSection {
            title: "ABOUT & DIAGNOSTICS".to_string(),
            rows: vec![
                SettingRow {
                    key: "general.version",
                    icon: '\u{E946}',
                    label: "HazelDeck Version",
                    desc: "Native Rust/Win32/Direct2D Windows desktop shell",
                    keywords: "version about release build",
                    control: SettingControl::Readout {
                        value: format!("v{}", env!("CARGO_PKG_VERSION")),
                        highlight_warning: false,
                    },
                },
                SettingRow {
                    key: "general.open_config",
                    icon: '\u{E8A5}',
                    label: "Configuration File",
                    desc: "Open config.toml in your default editor (hot-reloads on save)",
                    keywords: "config toml file edit hotkeys overrides",
                    control: SettingControl::Action {
                        button: "Open config.toml",
                        tone: ButtonTone::Secondary,
                        kind: ActionKind::OpenConfigFile,
                    },
                },
                SettingRow {
                    key: "general.open_logs",
                    icon: '\u{E8B7}',
                    label: "Diagnostic Logs",
                    desc: "Open the local log directory for troubleshooting",
                    keywords: "logs diagnostics debug folder",
                    control: SettingControl::Action {
                        button: "Open Logs",
                        tone: ButtonTone::Secondary,
                        kind: ActionKind::OpenLogsFolder,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    let def = Config::default();
    cfg.general.start_with_windows = def.general.start_with_windows;
    cfg.general.fullscreen_bypass = def.general.fullscreen_bypass;
    cfg.monitors.active_overlay_target = def.monitors.active_overlay_target;
    cfg.media_hw.ddc_ci_enabled = def.media_hw.ddc_ci_enabled;
    "General settings reset to defaults"
}
