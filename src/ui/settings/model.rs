use crate::config::{Config, NotificationPosition};

use super::super::components::ButtonTone;
use super::{
    tab_appearance, tab_daily_log, tab_dock, tab_general, tab_notifications, tab_overlays_search,
    tab_taskbar, tab_topbar,
};

pub(super) const ROW_H_DIP: f32 = 54.0;
pub(super) const SECTION_HDR_H_DIP: f32 = 24.0;
pub(super) const SECTION_GAP_DIP: f32 = 16.0;

pub(super) const SIDEBAR_SEARCH_TOP: f32 = 58.0;
pub(super) const SIDEBAR_SEARCH_H: f32 = 30.0;
pub(super) const SIDEBAR_GROUPS_TOP: f32 = 98.0;
pub(super) const SIDEBAR_GROUP_HDR_H: f32 = 18.0;
pub(super) const SIDEBAR_GROUP_GAP: f32 = 8.0;
pub(super) const SIDEBAR_TAB_H: f32 = 30.0;
pub(super) const SIDEBAR_TAB_STEP: f32 = 34.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SidebarGroup {
    Shell,
    Surfaces,
    Integrations,
    System,
}

impl SidebarGroup {
    pub(super) const ALL: [Self; 4] = [
        Self::Shell,
        Self::Surfaces,
        Self::Integrations,
        Self::System,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Shell => "SHELL",
            Self::Surfaces => "SURFACES",
            Self::Integrations => "INTEGRATIONS",
            Self::System => "SYSTEM",
        }
    }

    pub(super) fn tabs(self) -> &'static [SettingsTab] {
        match self {
            Self::Shell => &[SettingsTab::General, SettingsTab::Appearance],
            Self::Surfaces => &[
                SettingsTab::TopBar,
                SettingsTab::Dock,
                SettingsTab::SearchAndOverlays,
            ],
            Self::Integrations => &[
                SettingsTab::Calendar,
                SettingsTab::DailyLog,
                SettingsTab::Notifications,
            ],
            Self::System => &[SettingsTab::TaskbarCutover],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SettingsTab {
    General,
    Appearance,
    TopBar,
    Dock,
    SearchAndOverlays,
    Calendar,
    DailyLog,
    Notifications,
    TaskbarCutover,
}

impl SettingsTab {
    pub(super) const ALL: [Self; 9] = [
        Self::General,
        Self::Appearance,
        Self::TopBar,
        Self::Dock,
        Self::SearchAndOverlays,
        Self::Calendar,
        Self::DailyLog,
        Self::Notifications,
        Self::TaskbarCutover,
    ];

    pub(super) fn title(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::TopBar => "Top Bar",
            Self::Dock => "Dock",
            Self::SearchAndOverlays => "Search & Overlays",
            Self::Calendar => "Calendar",
            Self::DailyLog => "Daily Log",
            Self::Notifications => "Notifications",
            Self::TaskbarCutover => "Taskbar",
        }
    }

    pub(super) fn subtitle(self) -> &'static str {
        match self {
            Self::General => "Startup, multi-monitor overlay targeting, and hardware controls",
            Self::Appearance => "Visual presets, glass material, opacity, and corner geometry",
            Self::TopBar => "Bar placement, height, status pills, and opt-in telemetry",
            Self::Dock => "Edge anchor, icon sizing, spacing, magnification, and auto-hide",
            Self::SearchAndOverlays => "Spotlight search, HUD, Switcher, Overview, and Screenshots",
            Self::Calendar => "Connect Google, Outlook, Apple iCloud, or local .ics feeds",
            Self::DailyLog => "Track daily tasks by time range or duration with a daily working-hour goal",
            Self::Notifications => "Native HazelDeck toast banners, placement grid, and timing",
            Self::TaskbarCutover => "Windows taskbar cutover safety latch and instant recovery",
        }
    }

    pub(super) fn icon(self) -> char {
        match self {
            Self::General => '\u{E713}',
            Self::Appearance => '\u{E790}',
            Self::TopBar => '\u{E740}',
            Self::Dock => '\u{E737}',
            Self::SearchAndOverlays => '\u{E721}',
            Self::Calendar => '\u{E787}',
            Self::DailyLog => '\u{E70B}',
            Self::Notifications => '\u{EA8F}',
            Self::TaskbarCutover => '\u{E7F4}',
        }
    }

    pub(super) fn supports_reset(self) -> bool {
        !matches!(self, Self::Calendar)
    }
}

/// Computes the exact DIP Y coordinate for a sidebar tab, accounting for group headers.
pub(super) fn sidebar_tab_top(target: SettingsTab) -> f32 {
    let mut y = SIDEBAR_GROUPS_TOP;
    for (g_idx, group) in SidebarGroup::ALL.iter().enumerate() {
        if g_idx > 0 {
            y += SIDEBAR_GROUP_GAP;
        }
        y += SIDEBAR_GROUP_HDR_H;
        for &tab in group.tabs() {
            if tab == target {
                return y;
            }
            y += SIDEBAR_TAB_STEP;
        }
    }
    SIDEBAR_GROUPS_TOP + SIDEBAR_GROUP_HDR_H
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ActionKind {
    PreviewNotificationToast,
    RestoreTaskbarNow,
    OpenConfigFile,
    OpenDailyLogFile,
    OpenLogsFolder,
    CheckForUpdates,
    ExportDiagnostics,
    BackupConfig,
    ResetAllSettings,
    ShowWelcomeGuide,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ReadoutTone {
    Neutral,
    Success,
    Warning,
}

pub(super) enum SettingControl {
    Switch {
        get: fn(&Config) -> bool,
        toggle: fn(&mut Config),
    },
    Segmented {
        options: &'static [&'static str],
        width_dip: f32,
        get: fn(&Config) -> usize,
        set: fn(&mut Config, usize),
    },
    Dropdown {
        options: &'static [&'static str],
        get: fn(&Config) -> usize,
        set: fn(&mut Config, usize),
    },
    Stepper {
        format: fn(&Config) -> String,
        dec: fn(&mut Config),
        inc: fn(&mut Config),
    },
    Action {
        button: &'static str,
        tone: ButtonTone,
        kind: ActionKind,
    },
    Readout {
        value: String,
        tone: ReadoutTone,
    },
    Hotkey {
        get: fn(&Config) -> String,
        set: fn(&mut Config, String),
    },
    PositionGrid {
        selected: NotificationPosition,
    },
}

/// Returns all configured `(row_key, display_label, spec)` bindings for conflict detection.
pub(super) fn all_hotkey_bindings(cfg: &Config) -> Vec<(&'static str, &'static str, &str)> {
    vec![
        ("hotkeys.search", "Spotlight Search", cfg.hotkeys.search.as_str()),
        ("hotkeys.overview", "Window Overview", cfg.hotkeys.overview.as_str()),
        (
            "hotkeys.screenshot_fullscreen",
            "Screenshot Full Screen",
            cfg.hotkeys.screenshot_fullscreen.as_str(),
        ),
        (
            "hotkeys.screenshot_region",
            "Screenshot Selection",
            cfg.hotkeys.screenshot_region.as_str(),
        ),
        (
            "hotkeys.screenshot_toolbar",
            "Screenshot Toolbar",
            cfg.hotkeys.screenshot_toolbar.as_str(),
        ),
        ("hotkeys.snap_left", "Snap Left", cfg.hotkeys.snap_left.as_str()),
        ("hotkeys.snap_right", "Snap Right", cfg.hotkeys.snap_right.as_str()),
        ("hotkeys.snap_up", "Snap Maximize", cfg.hotkeys.snap_up.as_str()),
        ("hotkeys.snap_down", "Snap Bottom", cfg.hotkeys.snap_down.as_str()),
        ("hotkeys.snap_center", "Snap Center", cfg.hotkeys.snap_center.as_str()),
        ("hotkeys.snap_top_left", "Snap Top-Left Quarter", cfg.hotkeys.snap_top_left.as_str()),
        ("hotkeys.snap_top_right", "Snap Top-Right Quarter", cfg.hotkeys.snap_top_right.as_str()),
        (
            "hotkeys.snap_bottom_left",
            "Snap Bottom-Left Quarter",
            cfg.hotkeys.snap_bottom_left.as_str(),
        ),
        (
            "hotkeys.snap_bottom_right",
            "Snap Bottom-Right Quarter",
            cfg.hotkeys.snap_bottom_right.as_str(),
        ),
        ("hotkeys.snap_restore", "Restore Pre-Snap Window", cfg.hotkeys.snap_restore.as_str()),
        ("hotkeys.snap_next_monitor", "Throw to Next Monitor", cfg.hotkeys.snap_next_monitor.as_str()),
        ("hotkeys.snap_prev_monitor", "Throw to Prev Monitor", cfg.hotkeys.snap_prev_monitor.as_str()),
        ("hotkeys.recovery", "Emergency Taskbar Recovery", cfg.hotkeys.recovery.as_str()),
    ]
}

pub(super) struct SettingRow {
    pub(super) key: &'static str,
    pub(super) icon: char,
    pub(super) label: &'static str,
    pub(super) desc: &'static str,
    pub(super) keywords: &'static str,
    pub(super) control: SettingControl,
}

impl SettingRow {
    pub(super) fn height(&self) -> f32 {
        match self.control {
            SettingControl::PositionGrid { .. } => 132.0,
            _ => ROW_H_DIP,
        }
    }

    pub(super) fn matches_query(&self, tab_title: &str, section_title: &str, query: &str) -> bool {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return true;
        }
        q.split_whitespace().all(|term| {
            self.label.to_ascii_lowercase().contains(term)
                || self.desc.to_ascii_lowercase().contains(term)
                || self.keywords.to_ascii_lowercase().contains(term)
                || section_title.to_ascii_lowercase().contains(term)
                || tab_title.to_ascii_lowercase().contains(term)
        })
    }
}

pub(super) struct SettingsSection {
    pub(super) title: String,
    pub(super) rows: Vec<SettingRow>,
}

pub(super) fn build_tab_sections(tab: SettingsTab, cfg: &Config) -> Vec<SettingsSection> {
    match tab {
        SettingsTab::General => tab_general::build_sections(cfg),
        SettingsTab::Appearance => tab_appearance::build_sections(cfg),
        SettingsTab::TopBar => tab_topbar::build_sections(cfg),
        SettingsTab::Dock => tab_dock::build_sections(cfg),
        SettingsTab::SearchAndOverlays => tab_overlays_search::build_sections(cfg),
        SettingsTab::Calendar => vec![],
        SettingsTab::DailyLog => tab_daily_log::build_sections(cfg),
        SettingsTab::Notifications => tab_notifications::build_sections(cfg),
        SettingsTab::TaskbarCutover => tab_taskbar::build_sections(cfg),
    }
}

/// Searches all declarative settings across every tab and returns grouped sections.
pub(super) fn search_all_sections(query: &str, cfg: &Config) -> Vec<SettingsSection> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let mut results = Vec::new();
    for &tab in &SettingsTab::ALL {
        if tab == SettingsTab::Calendar {
            continue;
        }
        let mut matched_rows = Vec::new();
        for sec in build_tab_sections(tab, cfg) {
            for row in sec.rows {
                if row.matches_query(tab.title(), &sec.title, q) {
                    matched_rows.push(row);
                }
            }
        }
        if !matched_rows.is_empty() {
            results.push(SettingsSection {
                title: tab.title().to_ascii_uppercase(),
                rows: matched_rows,
            });
        }
    }
    results
}

/// Looks up a single setting row by its unique static key across all tabs.
pub(super) fn find_row_by_key(key: &'static str, cfg: &Config) -> Option<SettingRow> {
    for &tab in &SettingsTab::ALL {
        if tab == SettingsTab::Calendar {
            continue;
        }
        for sec in build_tab_sections(tab, cfg) {
            for row in sec.rows {
                if row.key == key {
                    return Some(row);
                }
            }
        }
    }
    None
}

/// Resets only the independent config fields owned by `tab` back to defaults.
pub(super) fn reset_tab_defaults(tab: SettingsTab, cfg: &mut Config) -> &'static str {
    match tab {
        SettingsTab::General => tab_general::reset_defaults(cfg),
        SettingsTab::Appearance => tab_appearance::reset_defaults(cfg),
        SettingsTab::TopBar => tab_topbar::reset_defaults(cfg),
        SettingsTab::Dock => tab_dock::reset_defaults(cfg),
        SettingsTab::SearchAndOverlays => tab_overlays_search::reset_defaults(cfg),
        SettingsTab::Calendar => "Calendar feeds unchanged",
        SettingsTab::DailyLog => tab_daily_log::reset_defaults(cfg),
        SettingsTab::Notifications => tab_notifications::reset_defaults(cfg),
        SettingsTab::TaskbarCutover => tab_taskbar::reset_defaults(cfg),
    }
}

pub(super) fn measure_sections_height(sections: &[SettingsSection]) -> f32 {
    let mut total = 4.0;
    for (idx, sec) in sections.iter().enumerate() {
        total += SECTION_HDR_H_DIP;
        for row in &sec.rows {
            total += row.height();
        }
        if idx + 1 < sections.len() {
            total += SECTION_GAP_DIP;
        }
    }
    total + 16.0
}
