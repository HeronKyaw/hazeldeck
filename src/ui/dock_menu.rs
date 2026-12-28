use std::cell::RefCell;
use std::process::Command;

use tracing::warn;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT, ID2D1HwndRenderTarget,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, IDWriteTextFormat,
};
use windows::Win32::Graphics::Gdi::{BeginPaint, EndPaint, InvalidateRect, PAINTSTRUCT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_DOWN, VK_ESCAPE, VK_MENU,
    VK_RETURN, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, HWND_TOPMOST, IDC_ARROW, KillTimer,
    LoadCursorW, PostMessageW, RegisterClassW, SW_HIDE, SW_SHOW, SW_SHOWNORMAL, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow, SetTimer, SetWindowPos,
    ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MOUSEMOVE, WM_PAINT, WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::config::BackdropMode;
use crate::index::{SystemActionKind, execute_system_action};
use crate::ipc::{EventBus, ShellEvent, UiAction};
use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::MonitorInfo;
use crate::platform::win_events::{
    activate_window, empty_recycle_bin, force_quit_windows, launch_path, minimize_window,
    uninstall_app,
};

use super::anim::{AnimClock, Tween};
use super::d2d::{D2dContext, draw_fluent_glyph, to_d2d_color};
use super::theme::{
    FluentTokens, apply_dwm_surface_style, paint_ambient_glow, paint_glass_frame,
};

const MENU_W_DIP: i32 = 232;
const MENU_ROW_H_DIP: f32 = 34.0;
const MENU_HEADER_H_DIP: f32 = 24.0;
const MENU_SEP_H_DIP: f32 = 10.0;
const MENU_PAD_DIP: f32 = 7.0;
const WM_MOUSELEAVE: u32 = 0x02A3;

#[derive(Clone)]
pub enum MenuAction {
    FocusWindow { hwnd: isize },
    TogglePin { app_key: String, exe_path: String },
    LaunchNew { exe_path: String },
    LaunchAdmin { exe_path: String },
    UninstallApp { app_label: String, exe_path: String },
    ShowInExplorer { path: String },
    MinimizeWindow { hwnd: isize },
    MinimizeAll { hwnds: Vec<isize> },
    CloseWindow { hwnd: isize },
    QuitAll { hwnds: Vec<isize> },
    ForceQuitAll { hwnds: Vec<isize> },
    OpenSettings,
    ToggleLauncher,
    ToggleDockAutoHide,
    ToggleDockSmartAutoHide,
    ToggleDockMagnification,
    RestoreTaskbar,
    QuitHazelDeck,
    NativeTrayMenu { app_name: String, tooltip: String },
    QuitTrayApp { app_key: String },
    SystemAction(SystemActionKind),
    RestartPc,
    ShutdownPc,
    EmptyRecycleBin,
    EmitUi(UiAction),
}

#[derive(Clone)]
pub enum MenuEntry {
    Header(String),
    Separator,
    Item {
        label: String,
        icon: Option<char>,
        checked: bool,
        destructive: bool,
        action: MenuAction,
    },
}

#[derive(Clone)]
enum LayoutRow {
    Header {
        text: String,
        top: f32,
        bottom: f32,
    },
    Separator {
        y: f32,
    },
    Item {
        label: String,
        icon: Option<char>,
        checked: bool,
        destructive: bool,
        action: MenuAction,
        top: f32,
        bottom: f32,
    },
}

struct MenuState {
    hwnd: HWND,
    d2d: D2dContext,
    bus: EventBus,
    item_fmt: IDWriteTextFormat,
    header_fmt: IDWriteTextFormat,
    icon_fmt: IDWriteTextFormat,
    target: Option<ID2D1HwndRenderTarget>,
    dpi: u32,
    width_px: u32,
    height_px: u32,
    height_dip: f32,
    tokens: FluentTokens,
    backdrop: BackdropMode,
    rows: Vec<LayoutRow>,
    hovered_idx: Option<usize>,
    tracking_mouse: bool,
    visible: bool,
    last_anchor: Option<(i32, i32)>,
    last_hidden_at: Option<std::time::Instant>,
    open_tween: Tween,
    anim_clock: AnimClock,
    target_left_px: i32,
    target_top_px: i32,
    slide_dir: f32,
}

const MENU_ANIM_TIMER_ID: usize = 82;

thread_local! {
    static MENU_STATE: RefCell<Option<MenuState>> = const { RefCell::new(None) };
}

/// Unified macOS-style Fluent glass context menu shared by Dock, App Launcher, and Top Bar.
pub struct DockContextMenu;

impl DockContextMenu {
    pub fn init(d2d: D2dContext, bus: EventBus) -> windows::core::Result<Self> {
        let item_fmt = d2d.create_text_format_weighted(12.5, false)?;
        let header_fmt = d2d.create_text_format_weighted(10.5, true)?;
        let icon_fmt = d2d.create_icon_format(13.0)?;
        d2d.set_single_line_ellipsis(&item_fmt);
        d2d.set_single_line_ellipsis(&header_fmt);
        unsafe {
            let _ = item_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = item_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = header_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
            let _ = header_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(dock_menu_wndproc),
            hInstance: hinstance.into(),
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszClassName: w!("HazelDeck_Menu"),
            ..Default::default()
        };
        unsafe {
            RegisterClassW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("HazelDeck_Menu"),
                w!("HazelDeck Menu"),
                WS_POPUP,
                0,
                0,
                MENU_W_DIP,
                36,
                HWND::default(),
                None,
                hinstance,
                None,
            )?
        };

        MENU_STATE.with(|cell| {
            *cell.borrow_mut() = Some(MenuState {
                hwnd,
                d2d,
                bus,
                item_fmt,
                header_fmt,
                icon_fmt,
                target: None,
                dpi: 96,
                width_px: MENU_W_DIP as u32,
                height_px: 36,
                height_dip: 36.0,
                tokens: FluentTokens::resolve(
                    crate::config::ThemeMode::Dark,
                    crate::ipc::SystemThemeSnapshot {
                        dark_mode: true,
                        accent_argb: 0xFF0078D4,
                    },
                ),
                backdrop: BackdropMode::Acrylic,
                rows: Vec::new(),
                hovered_idx: None,
                tracking_mouse: false,
                visible: false,
                last_anchor: None,
                last_hidden_at: None,
                open_tween: Tween::settled(1.0),
                anim_clock: AnimClock::new(),
                target_left_px: 0,
                target_top_px: 0,
                slide_dir: -1.0,
            });
        });

        Ok(Self)
    }

    /// Shows a macOS-style Dock app context menu (window switcher, Open/New Window, Keep/Remove in Dock,
    /// Show in Explorer, Minimize All, Quit).
    #[allow(clippy::too_many_arguments)]
    pub fn show_dock_app(
        anchor_center_x_px: i32,
        dock_top_y_px: i32,
        mon: &MonitorInfo,
        app_label: &str,
        app_key: &str,
        exe_path: &str,
        is_pinned: bool,
        windows: &[(isize, String)],
        active_hwnd: Option<isize>,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        let mut entries = Vec::new();
        entries.push(MenuEntry::Header(app_label.to_string()));

        // Open windows list (macOS Dock behavior: click any window title to bring to front)
        if !windows.is_empty() {
            for (hwnd, title) in windows.iter().take(6) {
                let display = if title.trim().is_empty() {
                    app_label.to_string()
                } else {
                    truncate_label(title, 26)
                };
                entries.push(MenuEntry::Item {
                    label: display,
                    icon: Some('\u{E737}'),
                    checked: active_hwnd == Some(*hwnd),
                    destructive: false,
                    action: MenuAction::FocusWindow { hwnd: *hwnd },
                });
            }
            entries.push(MenuEntry::Separator);
        }

        if !exe_path.is_empty() {
            entries.push(MenuEntry::Item {
                label: if windows.is_empty() {
                    "Open".to_string()
                } else {
                    "New Window".to_string()
                },
                icon: Some('\u{E8A7}'),
                checked: false,
                destructive: false,
                action: MenuAction::LaunchNew {
                    exe_path: exe_path.to_string(),
                },
            });
            entries.push(MenuEntry::Item {
                label: if is_pinned {
                    "Remove from Dock".to_string()
                } else {
                    "Keep in Dock".to_string()
                },
                icon: Some(if is_pinned { '\u{E77A}' } else { '\u{E718}' }),
                checked: false,
                destructive: false,
                action: MenuAction::TogglePin {
                    app_key: app_key.to_string(),
                    exe_path: exe_path.to_string(),
                },
            });
            if !exe_path.starts_with("steam://") {
                entries.push(MenuEntry::Item {
                    label: "Show in Explorer".to_string(),
                    icon: Some('\u{E8B7}'),
                    checked: false,
                    destructive: false,
                    action: MenuAction::ShowInExplorer {
                        path: exe_path.to_string(),
                    },
                });
            }
        }

        if !windows.is_empty() {
            entries.push(MenuEntry::Separator);
            let hwnds: Vec<isize> = windows.iter().map(|(h, _)| *h).collect();
            let option_held =
                unsafe { (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
            entries.push(MenuEntry::Item {
                label: if hwnds.len() > 1 {
                    "Minimize All".to_string()
                } else {
                    "Minimize".to_string()
                },
                icon: Some('\u{E921}'),
                checked: false,
                destructive: false,
                action: MenuAction::MinimizeAll {
                    hwnds: hwnds.clone(),
                },
            });
            if !option_held {
                entries.push(MenuEntry::Item {
                    label: if hwnds.len() > 1 {
                        "Close All Windows".to_string()
                    } else {
                        "Close Window".to_string()
                    },
                    icon: Some('\u{E8BB}'),
                    checked: false,
                    destructive: false,
                    action: MenuAction::QuitAll {
                        hwnds: hwnds.clone(),
                    },
                });
            }
            entries.push(MenuEntry::Item {
                label: if option_held {
                    "Force Quit (End Task)".to_string()
                } else {
                    "End Task".to_string()
                },
                icon: Some('\u{EA39}'),
                checked: false,
                destructive: true,
                action: MenuAction::ForceQuitAll { hwnds },
            });
        }

        let gap_px = dip_to_px(10, mon.dpi);
        Self::show_entries(
            anchor_center_x_px,
            dock_top_y_px - gap_px,
            true,
            mon,
            entries,
            tokens,
            backdrop,
        );
    }

    pub fn show_recycle_bin(
        anchor_x_px: i32,
        dock_top_px: i32,
        mon: &MonitorInfo,
        item_count: u64,
        total_bytes: u64,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        let header = if item_count == 0 {
            "Recycle Bin · Empty".to_string()
        } else {
            let size_str = if total_bytes >= 1_073_741_824 {
                format!("{:.1} GB", total_bytes as f64 / 1_073_741_824.0)
            } else if total_bytes >= 1_048_576 {
                format!("{:.1} MB", total_bytes as f64 / 1_048_576.0)
            } else if total_bytes >= 1024 {
                format!("{} KB", total_bytes / 1024)
            } else {
                format!("{total_bytes} B")
            };
            format!("Recycle Bin · {item_count} ({size_str})")
        };

        let entries = vec![
            MenuEntry::Header(truncate_label(&header, 28)),
            MenuEntry::Item {
                label: "Open Recycle Bin".to_string(),
                icon: Some('\u{E8B7}'),
                checked: false,
                destructive: false,
                action: MenuAction::LaunchNew {
                    exe_path: "shell:RecycleBinFolder".to_string(),
                },
            },
            MenuEntry::Separator,
            MenuEntry::Item {
                label: if item_count > 0 {
                    format!("Empty Recycle Bin ({item_count})…")
                } else {
                    "Empty Recycle Bin…".to_string()
                },
                icon: Some('\u{E74D}'),
                checked: false,
                destructive: true,
                action: MenuAction::EmptyRecycleBin,
            },
        ];

        Self::show_entries(
            anchor_x_px,
            dock_top_px,
            true,
            mon,
            entries,
            tokens,
            backdrop,
        );
    }

    /// Shows a macOS-style context menu for an App Launcher tile.
    #[allow(clippy::too_many_arguments)]
    pub fn show_launcher_app(
        cursor_x_px: i32,
        cursor_y_px: i32,
        mon: &MonitorInfo,
        app_label: &str,
        app_key: &str,
        exe_path: &str,
        is_pinned: bool,
        folders: &[String],
        in_folder: Option<&str>,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        let mut entries = vec![
            MenuEntry::Header(truncate_label(app_label, 24)),
            MenuEntry::Item {
                label: "Open".to_string(),
                icon: Some('\u{E8A7}'),
                checked: false,
                destructive: false,
                action: MenuAction::LaunchNew {
                    exe_path: exe_path.to_string(),
                },
            },
            MenuEntry::Item {
                label: if is_pinned {
                    "Remove from Dock".to_string()
                } else {
                    "Keep in Dock".to_string()
                },
                icon: Some(if is_pinned { '\u{E77A}' } else { '\u{E718}' }),
                checked: false,
                destructive: false,
                action: MenuAction::TogglePin {
                    app_key: app_key.to_string(),
                    exe_path: exe_path.to_string(),
                },
            },
        ];

        entries.push(MenuEntry::Separator);
        if let Some(fname) = in_folder {
            entries.push(MenuEntry::Item {
                label: format!("Remove from {}", truncate_label(fname, 14)),
                icon: Some('\u{E894}'),
                checked: false,
                destructive: false,
                action: MenuAction::EmitUi(UiAction::LauncherRemoveFromFolder {
                    folder_name: fname.to_string(),
                    app_key: app_key.to_string(),
                }),
            });
        } else {
            for fname in folders.iter().take(4) {
                entries.push(MenuEntry::Item {
                    label: format!("Move to {}", truncate_label(fname, 16)),
                    icon: Some('\u{E8B7}'),
                    checked: false,
                    destructive: false,
                    action: MenuAction::EmitUi(UiAction::LauncherAddToFolder {
                        folder_name: fname.clone(),
                        app_key: app_key.to_string(),
                    }),
                });
            }
            let next_num = folders.len() + 1;
            entries.push(MenuEntry::Item {
                label: "New Folder".to_string(),
                icon: Some('\u{E8F4}'),
                checked: false,
                destructive: false,
                action: MenuAction::EmitUi(UiAction::LauncherCreateFolder {
                    name: format!("Folder {next_num}"),
                    app_keys: vec![app_key.to_string()],
                }),
            });
        }

        if !exe_path.starts_with("steam://")
            && !exe_path.to_ascii_lowercase().starts_with("shell:appsfolder\\")
        {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Item {
                label: "Open File Location".to_string(),
                icon: Some('\u{E8B7}'),
                checked: false,
                destructive: false,
                action: MenuAction::ShowInExplorer {
                    path: exe_path.to_string(),
                },
            });
            entries.push(MenuEntry::Item {
                label: "Run as Administrator".to_string(),
                icon: Some('\u{EA18}'),
                checked: false,
                destructive: false,
                action: MenuAction::LaunchAdmin {
                    exe_path: exe_path.to_string(),
                },
            });
        }

        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item {
            label: "Hide from Launcher".to_string(),
            icon: Some('\u{ED1A}'),
            checked: false,
            destructive: false,
            action: MenuAction::EmitUi(UiAction::LauncherHideApp(app_key.to_string())),
        });
        entries.push(MenuEntry::Item {
            label: "Uninstall…".to_string(),
            icon: Some('\u{E74D}'),
            checked: false,
            destructive: true,
            action: MenuAction::UninstallApp {
                app_label: app_label.to_string(),
                exe_path: exe_path.to_string(),
            },
        });

        Self::show_entries(
            cursor_x_px + dip_to_px(MENU_W_DIP / 2, mon.dpi),
            cursor_y_px,
            false,
            mon,
            entries,
            tokens,
            backdrop,
        );
    }

    pub fn show_launcher_folder(
        cursor_x_px: i32,
        cursor_y_px: i32,
        mon: &MonitorInfo,
        folder_name: &str,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        let entries = vec![
            MenuEntry::Header(truncate_label(folder_name, 24)),
            MenuEntry::Item {
                label: "Ungroup Folder".to_string(),
                icon: Some('\u{E74D}'),
                checked: false,
                destructive: true,
                action: MenuAction::EmitUi(UiAction::LauncherDeleteFolder(
                    folder_name.to_string(),
                )),
            },
        ];
        Self::show_entries(
            cursor_x_px + dip_to_px(MENU_W_DIP / 2, mon.dpi),
            cursor_y_px,
            false,
            mon,
            entries,
            tokens,
            backdrop,
        );
    }

    /// Shows a responsive context menu for a System Tray icon (Open, Native Windows Tray Menu,
    /// Show in Explorer, and Quit App).
    #[allow(clippy::too_many_arguments)]
    pub fn show_tray_app(
        cursor_x_px: i32,
        cursor_y_px: i32,
        mon: &MonitorInfo,
        app_name: &str,
        tooltip: &str,
        app_key: &str,
        exe_path: &str,
        hwnd: Option<isize>,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        let mut entries = vec![
            MenuEntry::Header(truncate_label(app_name, 26)),
            MenuEntry::Item {
                label: "Open App".to_string(),
                icon: Some('\u{E8A7}'),
                checked: false,
                destructive: false,
                action: if let Some(h) = hwnd {
                    MenuAction::FocusWindow { hwnd: h }
                } else {
                    MenuAction::LaunchNew {
                        exe_path: exe_path.to_string(),
                    }
                },
            },
            MenuEntry::Item {
                label: "Windows Tray Menu…".to_string(),
                icon: Some('\u{E712}'),
                checked: false,
                destructive: false,
                action: MenuAction::NativeTrayMenu {
                    app_name: app_name.to_string(),
                    tooltip: tooltip.to_string(),
                },
            },
        ];

        if !exe_path.is_empty() {
            entries.push(MenuEntry::Item {
                label: "Show in Explorer".to_string(),
                icon: Some('\u{E8B7}'),
                checked: false,
                destructive: false,
                action: MenuAction::ShowInExplorer {
                    path: exe_path.to_string(),
                },
            });
        }

        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Item {
            label: format!("Quit {}", truncate_label(app_name, 18)),
            icon: Some('\u{E7E8}'),
            checked: false,
            destructive: true,
            action: MenuAction::QuitTrayApp {
                app_key: app_key.to_string(),
            },
        });

        Self::show_entries(
            cursor_x_px + dip_to_px(MENU_W_DIP / 2, mon.dpi),
            cursor_y_px,
            false,
            mon,
            entries,
            tokens,
            backdrop,
        );
    }

    /// Generic entry-point for Dock background, Top Bar System Menu, and Active App menus.
    pub fn show_entries(
        anchor_center_x_px: i32,
        anchor_y_px: i32,
        grow_upward: bool,
        mon: &MonitorInfo,
        entries: Vec<MenuEntry>,
        tokens: FluentTokens,
        backdrop: BackdropMode,
    ) {
        if entries.is_empty() {
            return;
        }

        let mut rows = Vec::with_capacity(entries.len());
        let mut y = MENU_PAD_DIP;
        for entry in entries {
            match entry {
                MenuEntry::Header(text) => {
                    rows.push(LayoutRow::Header {
                        text,
                        top: y,
                        bottom: y + MENU_HEADER_H_DIP,
                    });
                    y += MENU_HEADER_H_DIP;
                }
                MenuEntry::Separator => {
                    rows.push(LayoutRow::Separator {
                        y: y + MENU_SEP_H_DIP * 0.5,
                    });
                    y += MENU_SEP_H_DIP;
                }
                MenuEntry::Item {
                    label,
                    icon,
                    checked,
                    destructive,
                    action,
                } => {
                    rows.push(LayoutRow::Item {
                        label,
                        icon,
                        checked,
                        destructive,
                        action,
                        top: y,
                        bottom: y + MENU_ROW_H_DIP,
                    });
                    y += MENU_ROW_H_DIP;
                }
            }
        }

        let total_h_dip = (y + MENU_PAD_DIP).ceil() as i32;
        let w_px = dip_to_px(MENU_W_DIP, mon.dpi).max(1);
        let h_px = dip_to_px(total_h_dip, mon.dpi).max(1);
        let margin = dip_to_px(8, mon.dpi);

        let min_left = mon.bounds.left + margin;
        let max_left = (mon.bounds.right - w_px - margin).max(min_left);
        let left = (anchor_center_x_px - w_px / 2).clamp(min_left, max_left);
        let raw_top = if grow_upward {
            anchor_y_px - h_px
        } else {
            anchor_y_px
        };
        let top = raw_top.clamp(mon.bounds.top + margin, (mon.bounds.bottom - h_px - margin).max(mon.bounds.top + margin));

        let anchor_key = (anchor_center_x_px, anchor_y_px);
        let should_toggle_close = MENU_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let Some(st) = borrow.as_mut() else {
                return false;
            };
            let same_anchor = st.last_anchor == Some(anchor_key);
            let open_same = st.visible && same_anchor;
            let just_closed_same = !st.visible
                && same_anchor
                && st
                    .last_hidden_at
                    .map(|t| t.elapsed().as_millis() < 280)
                    .unwrap_or(false);
            if open_same || just_closed_same {
                st.last_anchor = None;
                st.last_hidden_at = None;
                true
            } else {
                false
            }
        });
        if should_toggle_close {
            Self::hide();
            return;
        }

        let show_hwnd: Option<HWND> = MENU_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;

            let size_changed =
                st.dpi != mon.dpi || st.width_px != w_px as u32 || st.height_px != h_px as u32;
            st.dpi = mon.dpi;
            st.width_px = w_px as u32;
            st.height_px = h_px as u32;
            st.height_dip = total_h_dip as f32;
            st.tokens = tokens;
            st.backdrop = backdrop;
            st.rows = rows;
            st.hovered_idx = None;
            st.visible = true;
            st.last_anchor = Some(anchor_key);
            st.last_hidden_at = None;
            st.target_left_px = left;
            st.target_top_px = top;
            st.slide_dir = if grow_upward { 1.0 } else { -1.0 };
            st.open_tween.start(0.0, 1.0, 0.14);
            st.anim_clock.reset();

            let eff_backdrop = match backdrop {
                BackdropMode::Mica => BackdropMode::Acrylic,
                other => other,
            };
            apply_dwm_surface_style(st.hwnd, tokens.is_dark, eff_backdrop);
            if size_changed {
                if let Some(rt) = st.target.as_ref() {
                    unsafe {
                        rt.SetDpi(mon.dpi as f32, mon.dpi as f32);
                        let _ = rt.Resize(&D2D_SIZE_U {
                            width: st.width_px,
                            height: st.height_px,
                        });
                    }
                }
            }
            Some(st.hwnd)
        });

        if let Some(hwnd) = show_hwnd {
            let start_top = top + if grow_upward {
                dip_to_px(10, mon.dpi)
            } else {
                -dip_to_px(10, mon.dpi)
            };
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_TOPMOST,
                    left,
                    start_top,
                    w_px,
                    h_px,
                    SWP_SHOWWINDOW,
                );
                let _ = ShowWindow(hwnd, SW_SHOW);
                let _ = SetForegroundWindow(hwnd);
                let _ = SetTimer(hwnd, MENU_ANIM_TIMER_ID, 16, None);
                let _ = InvalidateRect(hwnd, None, false);
            }
        }
    }

    pub fn is_visible() -> bool {
        MENU_STATE.with(|cell| cell.borrow().as_ref().map(|s| s.visible).unwrap_or(false))
    }

    pub fn hide() {
        let hide_hwnd: Option<HWND> = MENU_STATE.with(|cell| {
            let mut borrow = cell.borrow_mut();
            let st = borrow.as_mut()?;
            if !st.visible {
                return None;
            }
            st.visible = false;
            st.hovered_idx = None;
            st.last_hidden_at = Some(std::time::Instant::now());
            Some(st.hwnd)
        });
        if let Some(hwnd) = hide_hwnd {
            unsafe {
                let _ = KillTimer(hwnd, MENU_ANIM_TIMER_ID);
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }
    }
}

impl Drop for DockContextMenu {
    fn drop(&mut self) {
        MENU_STATE.with(|cell| {
            if let Some(st) = cell.borrow_mut().take() {
                unsafe {
                    let _ = DestroyWindow(st.hwnd);
                }
            }
        });
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn launch_as_admin(path: &str) {
    let mut wide_path: Vec<u16> = path.encode_utf16().collect();
    wide_path.push(0);
    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("runas"),
            PCWSTR(wide_path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn reveal_in_explorer(path: &str) {
    let _ = Command::new("explorer.exe")
        .arg(format!("/select,{path}"))
        .spawn();
}

fn execute_menu_action(act: MenuAction, bus: &EventBus) {
    match act {
        MenuAction::FocusWindow { hwnd } => activate_window(hwnd),
        MenuAction::TogglePin { app_key, exe_path } => {
            bus.emit(ShellEvent::Ui(UiAction::TogglePinApp { app_key, exe_path }));
        }
        MenuAction::LaunchNew { exe_path } => launch_path(&exe_path),
        MenuAction::LaunchAdmin { exe_path } => launch_as_admin(&exe_path),
        MenuAction::UninstallApp {
            app_label,
            exe_path,
        } => uninstall_app(&app_label, &exe_path),
        MenuAction::ShowInExplorer { path } => reveal_in_explorer(&path),
        MenuAction::MinimizeWindow { hwnd } => minimize_window(hwnd),
        MenuAction::MinimizeAll { hwnds } => {
            for h in hwnds {
                minimize_window(h);
            }
        }
        MenuAction::CloseWindow { hwnd } => unsafe {
            let _ = PostMessageW(HWND(hwnd as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
        },
        MenuAction::QuitAll { hwnds } => unsafe {
            for h in hwnds {
                let _ = PostMessageW(HWND(h as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        },
        MenuAction::ForceQuitAll { hwnds } => force_quit_windows(&hwnds),
        MenuAction::OpenSettings => bus.emit(ShellEvent::Ui(UiAction::OpenSettings)),
        MenuAction::ToggleLauncher => bus.emit(ShellEvent::Ui(UiAction::ToggleLauncher)),
        MenuAction::ToggleDockAutoHide => bus.emit(ShellEvent::Ui(UiAction::ToggleDockAutoHide)),
        MenuAction::ToggleDockSmartAutoHide => {
            bus.emit(ShellEvent::Ui(UiAction::ToggleDockSmartAutoHide))
        }
        MenuAction::ToggleDockMagnification => {
            bus.emit(ShellEvent::Ui(UiAction::ToggleDockMagnification));
        }
        MenuAction::RestoreTaskbar => bus.emit(ShellEvent::Ui(UiAction::RestoreTaskbarNow)),
        MenuAction::QuitHazelDeck => bus.emit(ShellEvent::ShutdownRequested),
        MenuAction::NativeTrayMenu { app_name, tooltip } => {
            std::thread::spawn(move || {
                let _ = crate::platform::tray::show_native_tray_context_menu(&app_name, &tooltip);
            });
        }
        MenuAction::QuitTrayApp { app_key } => {
            crate::platform::tray::quit_tray_app(&app_key);
        }
        MenuAction::SystemAction(kind) => execute_system_action(kind),
        MenuAction::RestartPc => {
            let _ = Command::new("shutdown.exe").args(["/r", "/t", "0"]).spawn();
        }
        MenuAction::ShutdownPc => {
            let _ = Command::new("shutdown.exe").args(["/s", "/t", "0"]).spawn();
        }
        MenuAction::EmptyRecycleBin => {
            empty_recycle_bin();
        }
        MenuAction::EmitUi(ui_action) => {
            bus.emit(ShellEvent::Ui(ui_action));
        }
    }
}

unsafe extern "system" fn dock_menu_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_TIMER if wparam.0 == MENU_ANIM_TIMER_ID => {
            let (keep, slide_pos) = MENU_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return (false, None);
                };
                let dt = st.anim_clock.tick_dt();
                let active = st.open_tween.step(dt);
                let t = st.open_tween.value().clamp(0.0, 1.0);
                let offset =
                    (st.slide_dir * (1.0 - t) * dip_to_px(10, st.dpi) as f32).round() as i32;
                (active, Some((st.target_left_px, st.target_top_px + offset)))
            });
            unsafe {
                if let Some((lx, ty)) = slide_pos {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND::default(),
                        lx,
                        ty,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
                if !keep {
                    let _ = KillTimer(hwnd, MENU_ANIM_TIMER_ID);
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                DockContextMenu::hide();
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                DockContextMenu::hide();
                return LRESULT(0);
            }
            if vk == VK_RETURN.0 {
                let chosen = MENU_STATE.with(|cell| {
                    let borrow = cell.borrow();
                    let st = borrow.as_ref()?;
                    let idx = st.hovered_idx?;
                    match st.rows.get(idx)? {
                        LayoutRow::Item { action, .. } => Some((action.clone(), st.bus.clone())),
                        _ => None,
                    }
                });
                DockContextMenu::hide();
                if let Some((act, bus)) = chosen {
                    execute_menu_action(act, &bus);
                }
                return LRESULT(0);
            }
            if vk == VK_DOWN.0 || vk == VK_UP.0 {
                MENU_STATE.with(|cell| {
                    if let Some(st) = cell.borrow_mut().as_mut() {
                        let item_indices: Vec<usize> = st
                            .rows
                            .iter()
                            .enumerate()
                            .filter_map(|(i, r)| matches!(r, LayoutRow::Item { .. }).then_some(i))
                            .collect();
                        if item_indices.is_empty() {
                            return;
                        }
                        let cur_pos = st
                            .hovered_idx
                            .and_then(|h| item_indices.iter().position(|&i| i == h));
                        let next_pos = match (cur_pos, vk == VK_DOWN.0) {
                            (None, true) => 0,
                            (None, false) => item_indices.len() - 1,
                            (Some(p), true) => (p + 1) % item_indices.len(),
                            (Some(p), false) => {
                                if p == 0 {
                                    item_indices.len() - 1
                                } else {
                                    p - 1
                                }
                            }
                        };
                        st.hovered_idx = Some(item_indices[next_pos]);
                        unsafe {
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let (need_track, repaint) = MENU_STATE.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return (false, false);
                };
                let need_track = !st.tracking_mouse;
                st.tracking_mouse = true;
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                let new_hover = st.rows.iter().position(|r| match r {
                    LayoutRow::Item { top, bottom, .. } => y_dip >= *top && y_dip <= *bottom,
                    _ => false,
                });
                let changed = new_hover != st.hovered_idx;
                st.hovered_idx = new_hover;
                (need_track, changed)
            });
            if need_track {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe {
                    let _ = TrackMouseEvent(&mut tme);
                }
            }
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            let repaint = MENU_STATE.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    st.tracking_mouse = false;
                    st.hovered_idx.take().is_some()
                } else {
                    false
                }
            });
            if repaint {
                unsafe {
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let y_px = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let action: Option<(MenuAction, EventBus)> = MENU_STATE.with(|cell| {
                let borrow = cell.borrow();
                let st = borrow.as_ref()?;
                let y_dip = y_px * 96.0 / (st.dpi.max(96) as f32);
                st.rows.iter().find_map(|r| match r {
                    LayoutRow::Item {
                        action,
                        top,
                        bottom,
                        ..
                    } if y_dip >= *top && y_dip <= *bottom => {
                        Some((action.clone(), st.bus.clone()))
                    }
                    _ => None,
                })
            });
            DockContextMenu::hide();

            if let Some((act, bus)) = action {
                execute_menu_action(act, &bus);
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
            }
            paint_dock_menu(hwnd);
            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn paint_dock_menu(hwnd: HWND) {
    MENU_STATE.with(|cell| {
        let mut borrow = cell.borrow_mut();
        let Some(st) = borrow.as_mut() else {
            return;
        };

        if st.target.is_none() {
            st.target = st
                .d2d
                .create_hwnd_target(hwnd, st.width_px, st.height_px, st.dpi)
                .ok();
        }
        let Some(rt) = st.target.as_ref() else {
            return;
        };

        let w = MENU_W_DIP as f32;
        let h = st.height_dip;
        let tokens = st.tokens;

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(tokens.backdrop_clear_color(st.backdrop))));
            paint_glass_frame(rt, w, h, 12.0, tokens);
            paint_ambient_glow(rt, w, h, 28.0, 22.0, tokens.accent, 0.16, tokens.is_dark);

            let border = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.divider), None)
                .ok();
            let text_primary = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_primary), None)
                .ok();
            let text_secondary = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.text_secondary), None)
                .ok();
            let hover_bg = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.hover_fill), None)
                .ok();
            let danger_hover = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.danger_soft), None)
                .ok();
            let danger_text = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.danger), None)
                .ok();
            let accent = rt
                .CreateSolidColorBrush(&to_d2d_color(tokens.accent), None)
                .ok();

            for (idx, row) in st.rows.iter().enumerate() {
                match row {
                    LayoutRow::Header { text, top, bottom } => {
                        if let Some(ts) = text_secondary.as_ref() {
                            let h_w: Vec<u16> = text.encode_utf16().collect();
                            let rect = D2D_RECT_F {
                                left: 14.0,
                                top: *top,
                                right: w - 12.0,
                                bottom: *bottom,
                            };
                            rt.DrawText(
                                &h_w,
                                &st.header_fmt,
                                &rect,
                                ts,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                    LayoutRow::Separator { y } => {
                        if let Some(bb) = border.as_ref() {
                            rt.DrawLine(
                                D2D_POINT_2F { x: 10.0, y: *y },
                                D2D_POINT_2F { x: w - 10.0, y: *y },
                                bb,
                                1.0,
                                None,
                            );
                        }
                    }
                    LayoutRow::Item {
                        label,
                        icon,
                        checked,
                        destructive,
                        top,
                        bottom,
                        ..
                    } => {
                        let hovered = st.hovered_idx == Some(idx);
                        if hovered {
                            let bg = if *destructive {
                                danger_hover.as_ref()
                            } else {
                                hover_bg.as_ref()
                            };
                            if let Some(hb) = bg {
                                let pill = D2D1_ROUNDED_RECT {
                                    rect: D2D_RECT_F {
                                        left: 6.0,
                                        top: *top + 1.5,
                                        right: w - 6.0,
                                        bottom: *bottom - 1.5,
                                    },
                                    radiusX: 7.0,
                                    radiusY: 7.0,
                                };
                                rt.FillRoundedRectangle(&pill, hb);
                            }
                            if !*destructive {
                                if let Some(ab) = accent.as_ref() {
                                    let bar = D2D1_ROUNDED_RECT {
                                        rect: D2D_RECT_F {
                                            left: 8.5,
                                            top: *top + 8.0,
                                            right: 11.0,
                                            bottom: *bottom - 8.0,
                                        },
                                        radiusX: 1.25,
                                        radiusY: 1.25,
                                    };
                                    rt.FillRoundedRectangle(&bar, ab);
                                }
                            }
                        }

                        let tb = if *destructive {
                            danger_text.as_ref().or(text_primary.as_ref())
                        } else {
                            text_primary.as_ref()
                        };

                        let mut text_left = 15.0;
                        if *checked {
                            if let Some(ab) = accent.as_ref() {
                                draw_fluent_glyph(
                                    rt,
                                    &st.icon_fmt,
                                    ab,
                                    '\u{E73E}',
                                    D2D_RECT_F {
                                        left: 12.0,
                                        top: *top,
                                        right: 32.0,
                                        bottom: *bottom,
                                    },
                                );
                            }
                            text_left = 34.0;
                        } else if let Some(glyph) = icon {
                            if let Some(ib) = if *destructive {
                                danger_text.as_ref()
                            } else {
                                text_secondary.as_ref()
                            } {
                                draw_fluent_glyph(
                                    rt,
                                    &st.icon_fmt,
                                    ib,
                                    *glyph,
                                    D2D_RECT_F {
                                        left: 12.0,
                                        top: *top,
                                        right: 32.0,
                                        bottom: *bottom,
                                    },
                                );
                            }
                            text_left = 34.0;
                        }

                        if let Some(tp) = tb {
                            let label_w: Vec<u16> = label.encode_utf16().collect();
                            let rect = D2D_RECT_F {
                                left: text_left,
                                top: *top,
                                right: w - 12.0,
                                bottom: *bottom,
                            };
                            rt.DrawText(
                                &label_w,
                                &st.item_fmt,
                                &rect,
                                tp,
                                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                                DWRITE_MEASURING_MODE_NATURAL,
                            );
                        }
                    }
                }
            }

            if let Err(err) = rt.EndDraw(None, None) {
                if err.code() == D2DERR_RECREATE_TARGET {
                    warn!("DockContextMenu D2D target lost; recreating immediately");
                    st.target = None;
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
        }
    });
}
