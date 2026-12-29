use crate::config::{
    Config, FileIndexProvider, HudPosition, OverviewHotCorner, ScreenshotFormat,
};
use crate::index::everything::is_everything_running;

use super::model::{SettingControl, SettingRow, SettingsSection};

pub(super) fn build_sections(cfg: &Config) -> Vec<SettingsSection> {
    let everything_alive = is_everything_running();
    let ipc_status = match cfg.search.file_index.provider {
        FileIndexProvider::EverythingSdk if everything_alive => {
            "Connected (Everything IPC)".to_string()
        }
        FileIndexProvider::EverythingSdk => "Not Running (Fallback: Built-in)".to_string(),
        FileIndexProvider::Builtin => {
            if everything_alive {
                "Available (Currently using Built-in)".to_string()
            } else {
                "Built-in Indexer Active".to_string()
            }
        }
        FileIndexProvider::WindowsSearch => "Fallback: Built-in".to_string(),
        FileIndexProvider::Disabled => "Disabled".to_string(),
    };

    vec![
        SettingsSection {
            title: "ON-SCREEN HUD".to_string(),
            rows: vec![
                SettingRow {
                    key: "hud.enabled",
                    icon: '\u{E767}',
                    label: "Volume & Brightness HUD",
                    desc: "Show sleek glass pill on audio or backlight keys",
                    keywords: "hud volume brightness audio osd",
                    control: SettingControl::Switch {
                        get: |c| c.hud.enabled,
                        toggle: |c| c.hud.enabled = !c.hud.enabled,
                    },
                },
                SettingRow {
                    key: "hud.position",
                    icon: '\u{E738}',
                    label: "HUD Position",
                    desc: "Screen edge where the HUD overlay appears",
                    keywords: "hud placement bottom top right",
                    control: SettingControl::Segmented {
                        options: &["Bottom", "Top Right"],
                        width_dip: 168.0,
                        get: |c| match c.hud.position {
                            HudPosition::BottomCenter => 0,
                            HudPosition::TopRight => 1,
                        },
                        set: |c, idx| {
                            c.hud.position = match idx {
                                1 => HudPosition::TopRight,
                                _ => HudPosition::BottomCenter,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "hud.suppress_fullscreen",
                    icon: '\u{E740}',
                    label: "Suppress in Fullscreen",
                    desc: "Keep fullscreen games and movies unobstructed",
                    keywords: "hud fullscreen game hide suppress",
                    control: SettingControl::Switch {
                        get: |c| c.hud.suppress_in_fullscreen,
                        toggle: |c| c.hud.suppress_in_fullscreen = !c.hud.suppress_in_fullscreen,
                    },
                },
            ],
        },
        SettingsSection {
            title: "SWITCHER & OVERVIEW".to_string(),
            rows: vec![
                SettingRow {
                    key: "switcher.enabled",
                    icon: '\u{E737}',
                    label: "Alt+Tab App Switcher",
                    desc: "Icon-only app-grouped MRU switcher overlay",
                    keywords: "alt tab switcher mru windows",
                    control: SettingControl::Switch {
                        get: |c| c.switcher.enabled,
                        toggle: |c| c.switcher.enabled = !c.switcher.enabled,
                    },
                },
                SettingRow {
                    key: "overview.enabled",
                    icon: '\u{E7C4}',
                    label: "Window Overview (Mission Control)",
                    desc: "Live DWM thumbnail overview via Ctrl+Alt+Tab",
                    keywords: "mission control overview thumbnails expose",
                    control: SettingControl::Switch {
                        get: |c| c.overview.enabled,
                        toggle: |c| c.overview.enabled = !c.overview.enabled,
                    },
                },
                SettingRow {
                    key: "overview.hot_corner",
                    icon: '\u{E744}',
                    label: "Overview Hot Corner",
                    desc: "Trigger Window Overview by bumping a screen corner",
                    keywords: "hot corner trigger mission control overview",
                    control: SettingControl::Dropdown {
                        options: &["Off", "Top Left", "Top Right", "Bottom Left", "Bottom Right"],
                        get: |c| match c.overview.hot_corner {
                            OverviewHotCorner::None => 0,
                            OverviewHotCorner::TopLeft => 1,
                            OverviewHotCorner::TopRight => 2,
                            OverviewHotCorner::BottomLeft => 3,
                            OverviewHotCorner::BottomRight => 4,
                        },
                        set: |c, idx| {
                            c.overview.hot_corner = match idx {
                                1 => OverviewHotCorner::TopLeft,
                                2 => OverviewHotCorner::TopRight,
                                3 => OverviewHotCorner::BottomLeft,
                                4 => OverviewHotCorner::BottomRight,
                                _ => OverviewHotCorner::None,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "hotkeys.replace_win_key",
                    icon: '\u{E721}',
                    label: "Windows Key Opens Spotlight",
                    desc: "Tap Win to open Spotlight Search (preserves Win+D, Win+E, etc.)",
                    keywords: "start menu win key hotkey shortcut spotlight search",
                    control: SettingControl::Switch {
                        get: |c| c.hotkeys.replace_win_key,
                        toggle: |c| c.hotkeys.replace_win_key = !c.hotkeys.replace_win_key,
                    },
                },
            ],
        },
        SettingsSection {
            title: "WINDOW SNAPPING & HOTKEYS".to_string(),
            rows: vec![
                SettingRow {
                    key: "hotkeys.snap_drag_zones",
                    icon: '\u{E740}',
                    label: "Drag-to-Edge Snap Zones",
                    desc: "Release a dragged window at a screen edge or corner to snap it",
                    keywords: "snap drag edge corner zones tiling windows",
                    control: SettingControl::Switch {
                        get: |c| c.hotkeys.snap_drag_zones,
                        toggle: |c| c.hotkeys.snap_drag_zones = !c.hotkeys.snap_drag_zones,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_gap_dip",
                    icon: '\u{E744}',
                    label: "Snapped Window Gap",
                    desc: "Outer and inner spacing in DIPs between snapped windows",
                    keywords: "snap gap padding margin tiling",
                    control: SettingControl::Stepper {
                        format: |c| format!("{} px", c.hotkeys.snap_gap_dip),
                        dec: |c| c.hotkeys.snap_gap_dip = c.hotkeys.snap_gap_dip.saturating_sub(2),
                        inc: |c| c.hotkeys.snap_gap_dip = (c.hotkeys.snap_gap_dip + 2).min(32),
                    },
                },
                SettingRow {
                    key: "hotkeys.search",
                    icon: '\u{E721}',
                    label: "Spotlight Search Hotkey",
                    desc: "Global shortcut to toggle Spotlight Search",
                    keywords: "hotkey shortcut keybind spotlight search",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.search.clone(),
                        set: |c, v| c.hotkeys.search = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.overview",
                    icon: '\u{E7C4}',
                    label: "Window Overview Hotkey",
                    desc: "Global shortcut to toggle Mission Control window overview",
                    keywords: "hotkey shortcut keybind overview mission control",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.overview.clone(),
                        set: |c, v| c.hotkeys.overview = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_left",
                    icon: '\u{E72B}',
                    label: "Snap Left (Half / 2/3 / 1/3)",
                    desc: "Press repeatedly to cycle Left Half → Two-Thirds → Third",
                    keywords: "hotkey snap left half third",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_left.clone(),
                        set: |c, v| c.hotkeys.snap_left = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_right",
                    icon: '\u{E72A}',
                    label: "Snap Right (Half / 2/3 / 1/3)",
                    desc: "Press repeatedly to cycle Right Half → Two-Thirds → Third",
                    keywords: "hotkey snap right half third",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_right.clone(),
                        set: |c, v| c.hotkeys.snap_right = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_up",
                    icon: '\u{E74A}',
                    label: "Snap Maximize",
                    desc: "Fill monitor work area respecting snap gap",
                    keywords: "hotkey snap maximize up",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_up.clone(),
                        set: |c, v| c.hotkeys.snap_up = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_down",
                    icon: '\u{E74B}',
                    label: "Snap Bottom Half",
                    desc: "Tile active window to the bottom half",
                    keywords: "hotkey snap bottom down",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_down.clone(),
                        set: |c, v| c.hotkeys.snap_down = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_center",
                    icon: '\u{E73F}',
                    label: "Snap Center / Center Third",
                    desc: "Press repeatedly to toggle Center and Center Third",
                    keywords: "hotkey snap center third",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_center.clone(),
                        set: |c, v| c.hotkeys.snap_center = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_top_left",
                    icon: '\u{E744}',
                    label: "Snap Top-Left Quarter",
                    desc: "Tile active window to the top-left quadrant",
                    keywords: "hotkey snap quarter top left",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_top_left.clone(),
                        set: |c, v| c.hotkeys.snap_top_left = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_top_right",
                    icon: '\u{E744}',
                    label: "Snap Top-Right Quarter",
                    desc: "Tile active window to the top-right quadrant",
                    keywords: "hotkey snap quarter top right",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_top_right.clone(),
                        set: |c, v| c.hotkeys.snap_top_right = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_bottom_left",
                    icon: '\u{E744}',
                    label: "Snap Bottom-Left Quarter",
                    desc: "Tile active window to the bottom-left quadrant",
                    keywords: "hotkey snap quarter bottom left",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_bottom_left.clone(),
                        set: |c, v| c.hotkeys.snap_bottom_left = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_bottom_right",
                    icon: '\u{E744}',
                    label: "Snap Bottom-Right Quarter",
                    desc: "Tile active window to the bottom-right quadrant",
                    keywords: "hotkey snap quarter bottom right",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_bottom_right.clone(),
                        set: |c, v| c.hotkeys.snap_bottom_right = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_restore",
                    icon: '\u{E7A7}',
                    label: "Restore Pre-Snap Window",
                    desc: "Return the foreground window to its size before snapping",
                    keywords: "hotkey snap restore undo size",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_restore.clone(),
                        set: |c, v| c.hotkeys.snap_restore = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_next_monitor",
                    icon: '\u{E7F4}',
                    label: "Throw Window to Next Monitor",
                    desc: "Move active window to the display on the right",
                    keywords: "hotkey monitor throw move next display",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_next_monitor.clone(),
                        set: |c, v| c.hotkeys.snap_next_monitor = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.snap_prev_monitor",
                    icon: '\u{E7F4}',
                    label: "Throw Window to Previous Monitor",
                    desc: "Move active window to the display on the left",
                    keywords: "hotkey monitor throw move prev display",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.snap_prev_monitor.clone(),
                        set: |c, v| c.hotkeys.snap_prev_monitor = v,
                    },
                },
                SettingRow {
                    key: "hotkeys.recovery",
                    icon: '\u{E7BA}',
                    label: "Emergency Taskbar Recovery",
                    desc: "Always restores stock Windows taskbar and resets AppBars",
                    keywords: "hotkey recovery emergency taskbar restore",
                    control: SettingControl::Hotkey {
                        get: |c| c.hotkeys.recovery.clone(),
                        set: |c, v| c.hotkeys.recovery = v,
                    },
                },
            ],
        },
        SettingsSection {
            title: "SPOTLIGHT SEARCH & EXTENSIONS".to_string(),
            rows: vec![
                SettingRow {
                    key: "search.math",
                    icon: '\u{E8EF}',
                    label: "Inline Math & Unit Converter",
                    desc: "Evaluate math, units (10 km to mi), and currencies",
                    keywords: "calculator math units currency convert",
                    control: SettingControl::Switch {
                        get: |c| c.search.enable_math,
                        toggle: |c| c.search.enable_math = !c.search.enable_math,
                    },
                },
                SettingRow {
                    key: "search.clipboard",
                    icon: '\u{E77F}',
                    label: "Clipboard History (cb)",
                    desc: "Type `cb` in Spotlight to search recent clipboard text",
                    keywords: "clipboard history copy paste cb",
                    control: SettingControl::Switch {
                        get: |c| c.search.enable_clipboard_history,
                        toggle: |c| {
                            c.search.enable_clipboard_history = !c.search.enable_clipboard_history
                        },
                    },
                },
                SettingRow {
                    key: "search.web",
                    icon: '\u{E774}',
                    label: "Web Search & URL Launch",
                    desc: "Use `g `, `yt `, `ddg `, `gh `, or direct URLs",
                    keywords: "web google youtube github url browser",
                    control: SettingControl::Switch {
                        get: |c| c.search.enable_web_search,
                        toggle: |c| c.search.enable_web_search = !c.search.enable_web_search,
                    },
                },
                SettingRow {
                    key: "search.shell",
                    icon: '\u{E756}',
                    label: "Shell Command Runner (> )",
                    desc: "Prefix queries with `> ` to run shell commands",
                    keywords: "terminal cmd powershell shell run",
                    control: SettingControl::Switch {
                        get: |c| c.search.enable_shell_runner,
                        toggle: |c| c.search.enable_shell_runner = !c.search.enable_shell_runner,
                    },
                },
                SettingRow {
                    key: "search.file_index",
                    icon: '\u{E8B7}',
                    label: "Background File Index",
                    desc: "Index Desktop, Documents, and Downloads for instant lookup",
                    keywords: "files index search documents downloads",
                    control: SettingControl::Switch {
                        get: |c| c.search.file_index.enabled,
                        toggle: |c| c.search.file_index.enabled = !c.search.file_index.enabled,
                    },
                },
                SettingRow {
                    key: "search.file_provider",
                    icon: '\u{E721}',
                    label: "File Search Provider",
                    desc: "Choose Built-in indexer or Voidtools Everything IPC",
                    keywords: "everything voidtools indexer provider",
                    control: SettingControl::Segmented {
                        options: &["Built-in", "Everything", "Off"],
                        width_dip: 210.0,
                        get: |c| match c.search.file_index.provider {
                            FileIndexProvider::EverythingSdk => 1,
                            FileIndexProvider::Disabled => 2,
                            _ => 0,
                        },
                        set: |c, idx| {
                            c.search.file_index.provider = match idx {
                                1 => FileIndexProvider::EverythingSdk,
                                2 => FileIndexProvider::Disabled,
                                _ => FileIndexProvider::Builtin,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "search.everything_status",
                    icon: '\u{E946}',
                    label: "Everything IPC Status",
                    desc: "Live Voidtools Everything service detection",
                    keywords: "everything ipc status",
                    control: SettingControl::Readout {
                        value: ipc_status,
                        tone: if cfg.search.file_index.provider
                            == FileIndexProvider::EverythingSdk
                            && !everything_alive
                        {
                            super::model::ReadoutTone::Warning
                        } else {
                            super::model::ReadoutTone::Success
                        },
                    },
                },
            ],
        },
        SettingsSection {
            title: "SCREENSHOT & QUICK MARKUP".to_string(),
            rows: vec![
                SettingRow {
                    key: "screenshot.enabled",
                    icon: '\u{E722}',
                    label: "macOS-Style Screenshots & Recording",
                    desc: "Win+Shift+3 (Full), 4 (Area/Space=Window), 5 (Toolbar & Record)",
                    keywords: "screenshot capture snip macos markup",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.enabled,
                        toggle: |c| c.screenshot.enabled = !c.screenshot.enabled,
                    },
                },
                SettingRow {
                    key: "screenshot.format",
                    icon: '\u{EB9F}',
                    label: "Image Format",
                    desc: "PNG (lossless + transparent window shadow) or JPEG",
                    keywords: "screenshot png jpeg format image",
                    control: SettingControl::Segmented {
                        options: &["PNG", "JPEG"],
                        width_dip: 150.0,
                        get: |c| match c.screenshot.format {
                            ScreenshotFormat::Png => 0,
                            ScreenshotFormat::Jpeg => 1,
                        },
                        set: |c, idx| {
                            c.screenshot.format = match idx {
                                1 => ScreenshotFormat::Jpeg,
                                _ => ScreenshotFormat::Png,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "screenshot.thumbnail",
                    icon: '\u{E8A7}',
                    label: "Floating Preview Thumbnail",
                    desc: "Show bottom-right thumbnail after capture (click to annotate)",
                    keywords: "thumbnail preview floating markup",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.show_floating_thumbnail,
                        toggle: |c| {
                            c.screenshot.show_floating_thumbnail =
                                !c.screenshot.show_floating_thumbnail
                        },
                    },
                },
                SettingRow {
                    key: "screenshot.shadow",
                    icon: '\u{E790}',
                    label: "Window Drop Shadow",
                    desc: "Add soft macOS-style drop shadow around window captures",
                    keywords: "shadow window capture border padding",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.window_shadow,
                        toggle: |c| c.screenshot.window_shadow = !c.screenshot.window_shadow,
                    },
                },
                SettingRow {
                    key: "screenshot.record_system_audio",
                    icon: '\u{E767}',
                    label: "Record System Audio (MP4)",
                    desc: "Capture desktop audio via WASAPI loopback during screen recordings",
                    keywords: "audio sound loopback record mp4 video screen recording",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.record_system_audio,
                        toggle: |c| {
                            c.screenshot.record_system_audio = !c.screenshot.record_system_audio
                        },
                    },
                },
                SettingRow {
                    key: "screenshot.clipboard",
                    icon: '\u{E8C8}',
                    label: "Auto-Copy to Clipboard",
                    desc: "Immediately copy every screenshot for instant Ctrl+V paste",
                    keywords: "clipboard copy paste screenshot",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.copy_to_clipboard,
                        toggle: |c| {
                            c.screenshot.copy_to_clipboard = !c.screenshot.copy_to_clipboard
                        },
                    },
                },
                SettingRow {
                    key: "screenshot.auto_save",
                    icon: '\u{E74E}',
                    label: "Auto-Save to Folder",
                    desc: "Save timestamped captures to Pictures\\Screenshots",
                    keywords: "save folder file pictures screenshots",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.auto_save,
                        toggle: |c| c.screenshot.auto_save = !c.screenshot.auto_save,
                    },
                },
                SettingRow {
                    key: "screenshot.cursor",
                    icon: '\u{E8B0}',
                    label: "Include Mouse Cursor",
                    desc: "Render the system pointer inside captured screenshots",
                    keywords: "cursor pointer mouse screenshot",
                    control: SettingControl::Switch {
                        get: |c| c.screenshot.include_cursor,
                        toggle: |c| c.screenshot.include_cursor = !c.screenshot.include_cursor,
                    },
                },
            ],
        },
    ]
}

pub(super) fn reset_defaults(cfg: &mut Config) -> &'static str {
    let def = Config::default();
    cfg.hud = def.hud;
    cfg.switcher = def.switcher;
    cfg.overview = def.overview;
    cfg.hotkeys.replace_win_key = def.hotkeys.replace_win_key;
    cfg.search = def.search;
    cfg.screenshot = def.screenshot;
    "Search & Overlays settings reset to defaults"
}
