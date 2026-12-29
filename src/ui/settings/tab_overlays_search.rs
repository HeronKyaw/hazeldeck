use crate::config::{
    Config, FileIndexProvider, HudPosition, LauncherStyle, OverviewHotCorner, ScreenshotFormat,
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
            title: "LAUNCHER, SWITCHER & OVERVIEW".to_string(),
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
                    key: "launcher.style",
                    icon: '\u{E80A}',
                    label: "App Launcher Style",
                    desc: "Choose fullscreen glass grid or compact floating modal",
                    keywords: "launchpad launcher grid floating fullscreen",
                    control: SettingControl::Segmented {
                        options: &["Fullscreen", "Floating"],
                        width_dip: 168.0,
                        get: |c| match c.launcher.style {
                            LauncherStyle::Fullscreen => 0,
                            LauncherStyle::Floating => 1,
                        },
                        set: |c, idx| {
                            c.launcher.style = match idx {
                                1 => LauncherStyle::Floating,
                                _ => LauncherStyle::Fullscreen,
                            };
                        },
                    },
                },
                SettingRow {
                    key: "hotkeys.replace_win_key",
                    icon: '\u{E756}',
                    label: "Windows Key Opens Launcher",
                    desc: "Tap Win to open Launcher (preserves Win+D, Win+E, etc.)",
                    keywords: "start menu win key hotkey shortcut",
                    control: SettingControl::Switch {
                        get: |c| c.hotkeys.replace_win_key,
                        toggle: |c| c.hotkeys.replace_win_key = !c.hotkeys.replace_win_key,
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
                        highlight_warning: cfg.search.file_index.provider
                            == FileIndexProvider::EverythingSdk
                            && !everything_alive,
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
    cfg.launcher.style = def.launcher.style;
    cfg.hotkeys.replace_win_key = def.hotkeys.replace_win_key;
    cfg.search = def.search;
    cfg.screenshot = def.screenshot;
    "Search & Overlays settings reset to defaults"
}
