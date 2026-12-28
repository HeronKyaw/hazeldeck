use crate::config::{Config, DockEdge, SurfacePlacement};

use super::model::{SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(_cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "POSITION & SIZING".to_string(),
            rows: vec![
                SettingRow {
                    key: "dock.monitors",
                    icon: '\u{E737}',
                    label: "Dock Monitors",
                    desc: "Displays where the floating Dock appears",
                    keywords: "monitors displays multi-monitor dock",
                    control: SettingControl::Dropdown {
                        options: &["Primary Only", "All Monitors", "Active Monitor", "None"],
                        get: |c| match c.monitors.default_dock {
                            SurfacePlacement::Primary => 0,
                            SurfacePlacement::All => 1,
                            SurfacePlacement::Active => 2,
                            SurfacePlacement::None => 3,
                        },
                        set: |c, idx| {
                            c.monitors.default_dock = match idx {
                                1 => SurfacePlacement::All,
                                2 => SurfacePlacement::Active,
                                3 => SurfacePlacement::None,
                                _ => SurfacePlacement::Primary,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "dock.edge",
                    icon: '\u{E738}',
                    label: "Dock Screen Edge",
                    desc: "Anchor the Dock to Bottom, Left, or Right edge",
                    keywords: "position edge bottom left right vertical",
                    control: SettingControl::Segmented {
                        options: &["Bottom", "Left", "Right"],
                        width_dip: 192.0,
                        get: |c| match c.monitors.dock_edge {
                            DockEdge::Bottom => 0,
                            DockEdge::Left => 1,
                            DockEdge::Right => 2,
                        },
                        set: |c, idx| {
                            c.monitors.dock_edge = match idx {
                                1 => DockEdge::Left,
                                2 => DockEdge::Right,
                                _ => DockEdge::Bottom,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "dock.icon_size",
                    icon: '\u{E71E}',
                    label: "Icon Size",
                    desc: "Base size of app icons in the Dock",
                    keywords: "icon size scale px dip",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} px", c.dock.icon_size_dip),
                        dec: |c| {
                            c.dock.icon_size_dip = c.dock.icon_size_dip.saturating_sub(2).max(24);
                        },
                        inc: |c| {
                            c.dock.icon_size_dip = (c.dock.icon_size_dip + 2).min(72);
                        },
                    },
                },
                SettingRow {
                    key: "dock.spacing",
                    icon: '\u{E76F}',
                    label: "Icon Spacing",
                    desc: "Gap between adjacent icons in the Dock",
                    keywords: "gap padding spacing density",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} px", c.theme.dock_spacing_dip.round() as u32),
                        dec: |c| {
                            c.theme.dock_spacing_dip = (c.theme.dock_spacing_dip - 2.0).max(4.0);
                        },
                        inc: |c| {
                            c.theme.dock_spacing_dip = (c.theme.dock_spacing_dip + 2.0).min(24.0);
                        },
                    },
                },
            ],
        },
        SettingsSection {
            title: "BEHAVIOR & INDICATORS".to_string(),
            rows: vec![
                SettingRow {
                    key: "dock.magnification",
                    icon: '\u{E71E}',
                    label: "Hover Magnification",
                    desc: "Smoothly enlarge Dock icons as your cursor glides",
                    keywords: "zoom wave hover magnify animation",
                    control: SettingControl::Switch {
                        get: |c| c.dock.magnification,
                        toggle: |c| c.dock.magnification = !c.dock.magnification,
                    },
                },
                SettingRow {
                    key: "dock.auto_hide",
                    icon: '\u{ED1A}',
                    label: "Dock Auto-Hide",
                    desc: "Slide Dock out of view until cursor hits screen edge",
                    keywords: "autohide hide reveal edge",
                    control: SettingControl::Switch {
                        get: |c| c.dock.auto_hide,
                        toggle: |c| c.dock.auto_hide = !c.dock.auto_hide,
                    },
                },
                SettingRow {
                    key: "dock.smart_auto_hide",
                    icon: '\u{E740}',
                    label: "Smart Auto-Hide (Intellihide)",
                    desc: "Hide Dock only when an open window overlaps it",
                    keywords: "intellihide overlap smart autohide",
                    control: SettingControl::Switch {
                        get: |c| c.dock.smart_auto_hide,
                        toggle: |c| c.dock.smart_auto_hide = !c.dock.smart_auto_hide,
                    },
                },
                SettingRow {
                    key: "dock.show_recycle_bin",
                    icon: '\u{E74D}',
                    label: "Show Recycle Bin",
                    desc: "Keep the Recycle Bin icon on the trailing end of the Dock",
                    keywords: "trash recycle bin",
                    control: SettingControl::Switch {
                        get: |c| c.dock.show_recycle_bin,
                        toggle: |c| c.dock.show_recycle_bin = !c.dock.show_recycle_bin,
                    },
                },
                SettingRow {
                    key: "dock.show_badges",
                    icon: '\u{EA8F}',
                    label: "Unread Notification Badges",
                    desc: "Show unread count pills on matching Dock app icons",
                    keywords: "badge unread count notification",
                    control: SettingControl::Switch {
                        get: |c| c.dock.show_badges,
                        toggle: |c| c.dock.show_badges = !c.dock.show_badges,
                    },
                },
                SettingRow {
                    key: "dock.show_progress",
                    icon: '\u{E896}',
                    label: "Active Progress Strips",
                    desc: "Show thin progress bars under downloading/copying apps",
                    keywords: "progress download copy bar",
                    control: SettingControl::Switch {
                        get: |c| c.dock.show_progress,
                        toggle: |c| c.dock.show_progress = !c.dock.show_progress,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    let def = Config::default();
    let pinned_apps = cfg.dock.pinned_apps.clone();
    let pinned_folders = cfg.dock.pinned_folders.clone();
    let pin_overrides = cfg.dock.pin_overrides.clone();
    cfg.monitors.default_dock = def.monitors.default_dock;
    cfg.monitors.dock_edge = def.monitors.dock_edge;
    cfg.theme.dock_spacing_dip = def.theme.dock_spacing_dip;
    cfg.dock = def.dock;
    // Preserve user pins & overrides when resetting dock preferences
    cfg.dock.pinned_apps = pinned_apps;
    cfg.dock.pinned_folders = pinned_folders;
    cfg.dock.pin_overrides = pin_overrides;
    "Dock preferences reset (pinned items preserved)"
}
