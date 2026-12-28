use crate::config::{Config, NotificationBannerMode};

use super::super::components::ButtonTone;
use super::model::{ActionKind, SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(cfg: &Config) -> Vec<SettingsSection> {
    vec![
        SettingsSection {
            title: "BANNER ENGINE".to_string(),
            rows: vec![
                SettingRow {
                    key: "notif.use_hazeldeck",
                    icon: '\u{EA8F}',
                    label: "Use HazelDeck Banners",
                    desc: "Render native Fluent glass toasts (Off = Windows default)",
                    keywords: "notifications toast banners popups",
                    control: SettingControl::Switch {
                        get: |c| c.notifications.banner_mode == NotificationBannerMode::Hazeldeck,
                        toggle: |c| {
                            c.notifications.banner_mode = match c.notifications.banner_mode {
                                NotificationBannerMode::Windows => NotificationBannerMode::Hazeldeck,
                                NotificationBannerMode::Hazeldeck => NotificationBannerMode::Windows,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "notif.timeout",
                    icon: '\u{E916}',
                    label: "Auto-Dismiss Duration",
                    desc: "Seconds before a toast fades out (pauses on hover)",
                    keywords: "timeout duration dismiss seconds",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} s", c.notifications.timeout_ms / 1000),
                        dec: |c| {
                            c.notifications.timeout_ms =
                                c.notifications.timeout_ms.saturating_sub(1000).max(2000);
                        },
                        inc: |c| {
                            c.notifications.timeout_ms =
                                (c.notifications.timeout_ms + 1000).min(15000);
                        },
                    },
                },
            ],
        },
        SettingsSection {
            title: "PLACEMENT & PREVIEW".to_string(),
            rows: vec![
                SettingRow {
                    key: "notif.position_grid",
                    icon: '\u{E738}',
                    label: "Banner Screen Anchor",
                    desc: "",
                    keywords: "anchor position corner top bottom left right",
                    control: SettingControl::PositionGrid {
                        selected: cfg.notifications.position,
                    },
                },
                SettingRow {
                    key: "notif.preview",
                    icon: '\u{E890}',
                    label: "Test Notification Banner",
                    desc: "Fire a live sample toast at the selected anchor",
                    keywords: "test preview sample toast",
                    control: SettingControl::Action {
                        button: "Preview Toast",
                        tone: ButtonTone::Secondary,
                        kind: ActionKind::PreviewNotificationToast,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    cfg.notifications = Config::default().notifications;
    "Notification settings reset to defaults"
}
