use crate::config::{BatteryDisplayStyle, Config, SurfacePlacement, TilingWmBackend};

use super::model::{SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(_cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "LAYOUT & DISPLAYS".to_string(),
            rows: vec![
                SettingRow {
                    key: "topbar.monitors",
                    icon: '\u{E7F4}',
                    label: "Top Bar Monitors",
                    desc: "Choose which displays show the Top Bar",
                    keywords: "monitors displays multi-monitor topbar",
                    control: SettingControl::Dropdown {
                        options: &["All Monitors", "Primary Only", "None"],
                        get: |c| match c.monitors.default_topbar {
                            SurfacePlacement::All | SurfacePlacement::Active => 0,
                            SurfacePlacement::Primary => 1,
                            SurfacePlacement::None => 2,
                        },
                        set: |c, idx| {
                            c.monitors.default_topbar = match idx {
                                1 => SurfacePlacement::Primary,
                                2 => SurfacePlacement::None,
                                _ => SurfacePlacement::All,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "topbar.height",
                    icon: '\u{E76F}',
                    label: "Top Bar Height",
                    desc: "Vertical thickness in device-independent pixels",
                    keywords: "height size thickness dip px",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} px", c.monitors.topbar_height_dip),
                        dec: |c| {
                            c.monitors.topbar_height_dip =
                                c.monitors.topbar_height_dip.saturating_sub(2).max(24);
                        },
                        inc: |c| {
                            c.monitors.topbar_height_dip =
                                (c.monitors.topbar_height_dip + 2).min(64);
                        },
                    },
                },
                SettingRow {
                    key: "topbar.center_clock",
                    icon: '\u{E823}',
                    label: "Center Clock",
                    desc: "Pin date and clock pill to the center of the bar",
                    keywords: "clock time date center alignment",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.center_clock,
                        toggle: |c| c.topbar.center_clock = !c.topbar.center_clock,
                    },
                },
            ],
        },
        SettingsSection {
            title: "WORKSPACES & STATUS PILLS".to_string(),
            rows: vec![
                SettingRow {
                    key: "topbar.virtual_desktops",
                    icon: '\u{E7C4}',
                    label: "Virtual Desktops Pills",
                    desc: "Show clickable/scrollable Windows Virtual Desktop pills",
                    keywords: "virtual desktop workspace pills",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_virtual_desktops,
                        toggle: |c| {
                            c.topbar.show_virtual_desktops = !c.topbar.show_virtual_desktops
                        },
                    },
                },
                SettingRow {
                    key: "topbar.tiling_wm",
                    icon: '\u{F0E2}',
                    label: "Tiling WM Workspace Bridge",
                    desc: "Show live GlazeWM or Komorebi workspaces in Top Bar",
                    keywords: "glazewm komorebi tiling wm workspaces",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_tiling_wm,
                        toggle: |c| c.topbar.show_tiling_wm = !c.topbar.show_tiling_wm,
                    },
                },
                SettingRow {
                    key: "topbar.tiling_wm_backend",
                    icon: '\u{E737}',
                    label: "Tiling WM Backend",
                    desc: "Select automatic detection or pin GlazeWM / Komorebi",
                    keywords: "glazewm komorebi backend auto",
                    control: SettingControl::Dropdown {
                        options: &["Auto Detect", "GlazeWM", "Komorebi", "Disabled"],
                        get: |c| match c.topbar.tiling_wm_backend {
                            TilingWmBackend::Auto => 0,
                            TilingWmBackend::GlazeWm => 1,
                            TilingWmBackend::Komorebi => 2,
                            TilingWmBackend::Disabled => 3,
                        },
                        set: |c, idx| {
                            c.topbar.tiling_wm_backend = match idx {
                                1 => TilingWmBackend::GlazeWm,
                                2 => TilingWmBackend::Komorebi,
                                3 => TilingWmBackend::Disabled,
                                _ => TilingWmBackend::Auto,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "topbar.battery_style",
                    icon: '\u{E83F}',
                    label: "Battery Display",
                    desc: "How charge percentage appears in the Top Bar",
                    keywords: "battery power percent charge",
                    control: SettingControl::Segmented {
                        options: &["Beside", "Inside", "Icon", "Text"],
                        width_dip: 236.0,
                        get: |c| match c.topbar.battery_style {
                            BatteryDisplayStyle::Beside => 0,
                            BatteryDisplayStyle::Inside => 1,
                            BatteryDisplayStyle::IconOnly => 2,
                            BatteryDisplayStyle::PercentOnly => 3,
                        },
                        set: |c, idx| {
                            c.topbar.battery_style = match idx {
                                1 => BatteryDisplayStyle::Inside,
                                2 => BatteryDisplayStyle::IconOnly,
                                3 => BatteryDisplayStyle::PercentOnly,
                                _ => BatteryDisplayStyle::Beside,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "topbar.media",
                    icon: '\u{EC4F}',
                    label: "Now Playing Pill",
                    desc: "Show live media controls in the right cluster",
                    keywords: "music spotify media player smtc",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_media,
                        toggle: |c| c.topbar.show_media = !c.topbar.show_media,
                    },
                },
                SettingRow {
                    key: "topbar.tray",
                    icon: '\u{E70D}',
                    label: "System Tray Overflow",
                    desc: "Surface live background Windows tray icons (UIA)",
                    keywords: "tray icons notification area uia",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_tray,
                        toggle: |c| c.topbar.show_tray = !c.topbar.show_tray,
                    },
                },
                SettingRow {
                    key: "topbar.notifications",
                    icon: '\u{EA8F}',
                    label: "Notification Bell",
                    desc: "Show unread count and Notification Center button",
                    keywords: "bell unread notifications center",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_notifications,
                        toggle: |c| c.topbar.show_notifications = !c.topbar.show_notifications,
                    },
                },
                SettingRow {
                    key: "topbar.language",
                    icon: '\u{E774}',
                    label: "Input Language",
                    desc: "Display active keyboard layout indicator",
                    keywords: "keyboard layout ime language",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_language,
                        toggle: |c| c.topbar.show_language = !c.topbar.show_language,
                    },
                },
            ],
        },
        SettingsSection {
            title: "TELEMETRY PILLS (OPT-IN)".to_string(),
            rows: vec![
                SettingRow {
                    key: "topbar.cpu",
                    icon: '\u{E9D9}',
                    label: "CPU Usage Pill",
                    desc: "Show live CPU % (paused when Top Bar is hidden)",
                    keywords: "cpu processor telemetry monitor",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_cpu,
                        toggle: |c| c.topbar.show_cpu = !c.topbar.show_cpu,
                    },
                },
                SettingRow {
                    key: "topbar.ram",
                    icon: '\u{E964}',
                    label: "RAM Usage Pill",
                    desc: "Show live memory utilization percentage",
                    keywords: "ram memory telemetry usage",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_ram,
                        toggle: |c| c.topbar.show_ram = !c.topbar.show_ram,
                    },
                },
                SettingRow {
                    key: "topbar.net_speed",
                    icon: '\u{E839}',
                    label: "Network Speed Pill",
                    desc: "Show live download/upload throughput",
                    keywords: "network bandwidth download upload speed",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_net_speed,
                        toggle: |c| c.topbar.show_net_speed = !c.topbar.show_net_speed,
                    },
                },
                SettingRow {
                    key: "topbar.weather",
                    icon: '\u{E753}',
                    label: "Weather Pill",
                    desc: "Show compact temperature readout (refreshes every 30m)",
                    keywords: "weather temperature forecast",
                    control: SettingControl::Switch {
                        get: |c| c.topbar.show_weather,
                        toggle: |c| c.topbar.show_weather = !c.topbar.show_weather,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    let def = Config::default();
    cfg.monitors.default_topbar = def.monitors.default_topbar;
    cfg.monitors.topbar_height_dip = def.monitors.topbar_height_dip;
    cfg.topbar = def.topbar;
    "Top Bar settings reset to defaults"
}
