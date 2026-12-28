use crate::config::{BackdropMode, Config, ThemeMode, ThemePreset};

use super::super::theme::apply_theme_preset;
use super::model::{SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(_cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "VISUAL THEME".to_string(),
            rows: vec![
                SettingRow {
                    key: "theme.preset",
                    icon: '\u{E790}',
                    label: "Visual Preset Template",
                    desc: "Applies glass, opacity, and radius without changing Dock/Bar sizes",
                    keywords: "preset hazeldeck fluent macos linux minimal style theme",
                    control: SettingControl::Dropdown {
                        options: &[
                            "HazelDeck Signature",
                            "Fluent Native",
                            "macOS Floating Pill",
                            "Linux Slim Bar",
                            "High-Contrast Minimal",
                        ],
                        get: |c| match c.theme.preset {
                            ThemePreset::HazelDeck => 0,
                            ThemePreset::FluentNative => 1,
                            ThemePreset::MacosFloatingPill => 2,
                            ThemePreset::LinuxSlimBar => 3,
                            ThemePreset::HighContrastMinimal => 4,
                        },
                        set: |c, idx| {
                            let preset = match idx {
                                1 => ThemePreset::FluentNative,
                                2 => ThemePreset::MacosFloatingPill,
                                3 => ThemePreset::LinuxSlimBar,
                                4 => ThemePreset::HighContrastMinimal,
                                _ => ThemePreset::HazelDeck,
                            };
                            apply_theme_preset(c, preset);
                        },
                    },
                },
                SettingRow {
                    key: "general.theme_mode",
                    icon: '\u{E793}',
                    label: "Theme Mode",
                    desc: "Follow Windows theme or lock Dark / Light",
                    keywords: "dark light system color scheme",
                    control: SettingControl::Segmented {
                        options: &["System", "Light", "Dark"],
                        width_dip: 192.0,
                        get: |c| match c.general.theme_mode {
                            ThemeMode::System => 0,
                            ThemeMode::Light => 1,
                            ThemeMode::Dark => 2,
                        },
                        set: |c, idx| {
                            c.general.theme_mode = match idx {
                                1 => ThemeMode::Light,
                                2 => ThemeMode::Dark,
                                _ => ThemeMode::System,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "general.backdrop",
                    icon: '\u{E771}',
                    label: "Window Backdrop",
                    desc: "Windows 11 DWM glass blur material",
                    keywords: "mica acrylic solid blur glass material",
                    control: SettingControl::Segmented {
                        options: &["Mica", "Acrylic", "Solid"],
                        width_dip: 192.0,
                        get: |c| match c.general.backdrop {
                            BackdropMode::Mica => 0,
                            BackdropMode::Acrylic => 1,
                            BackdropMode::Solid => 2,
                        },
                        set: |c, idx| {
                            c.general.backdrop = match idx {
                                1 => BackdropMode::Acrylic,
                                2 => BackdropMode::Solid,
                                _ => BackdropMode::Mica,
                            };
                        },
                    },
                },
            ],
        },
        SettingsSection {
            title: "SURFACE GEOMETRY & GLASS".to_string(),
            rows: vec![
                SettingRow {
                    key: "theme.opacity",
                    icon: '\u{E706}',
                    label: "Glass Opacity",
                    desc: "Surface translucency multiplier across floating panels",
                    keywords: "transparency alpha opacity glass",
                    control: SettingControl::Stepper {
                        format: |c| format!("{}%", (c.theme.opacity * 100.0).round() as u32),
                        dec: |c| {
                            c.theme.opacity = ((c.theme.opacity - 0.04) * 100.0).round() / 100.0;
                            c.theme.opacity = c.theme.opacity.clamp(0.30, 1.0);
                        },
                        inc: |c| {
                            c.theme.opacity = ((c.theme.opacity + 0.04) * 100.0).round() / 100.0;
                            c.theme.opacity = c.theme.opacity.clamp(0.30, 1.0);
                        },
                    },
                },
                SettingRow {
                    key: "theme.corner_radius",
                    icon: '\u{E744}',
                    label: "Corner Radius",
                    desc: "Roundness of Dock and floating glass surfaces",
                    keywords: "corners rounded radius geometry pill",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} px", c.theme.corner_radius_dip.round() as u32),
                        dec: |c| {
                            c.theme.corner_radius_dip = (c.theme.corner_radius_dip - 2.0).max(0.0);
                        },
                        inc: |c| {
                            c.theme.corner_radius_dip = (c.theme.corner_radius_dip + 2.0).min(24.0);
                        },
                    },
                },
                SettingRow {
                    key: "theme.topbar_floating",
                    icon: '\u{E738}',
                    label: "Floating Top Bar Style",
                    desc: "Render Top Bar as a detached rounded pill with margins",
                    keywords: "floating pill margins topbar detached",
                    control: SettingControl::Switch {
                        get: |c| c.theme.topbar_floating,
                        toggle: |c| c.theme.topbar_floating = !c.theme.topbar_floating,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    let def = Config::default();
    cfg.general.theme_mode = def.general.theme_mode;
    cfg.general.backdrop = def.general.backdrop;
    cfg.theme.preset = def.theme.preset;
    cfg.theme.opacity = def.theme.opacity;
    cfg.theme.corner_radius_dip = def.theme.corner_radius_dip;
    cfg.theme.topbar_floating = def.theme.topbar_floating;
    "Appearance settings reset to defaults"
}
