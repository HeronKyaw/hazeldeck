use std::mem::size_of;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
use windows::Win32::UI::Shell::{QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetForegroundWindow, GetWindowLongW, GetWindowRect, IsIconic, IsWindowVisible,
    IsZoomed, WS_CAPTION, WS_THICKFRAME,
};

use super::monitors::MonitorInfo;
use super::win_events::get_window_class;

/// Evaluates on-demand whether the given monitor currently hosts a fullscreen application
/// (exclusive or borderless fullscreen). Strictly per-monitor: never falsely triggers on
/// normal maximized windows.
pub fn is_monitor_fullscreen_now(mon: &MonitorInfo) -> bool {
    let fg = unsafe { GetForegroundWindow() };
    let d3d_exclusive = unsafe {
        SHQueryUserNotificationState()
            .map(|s| s == QUNS_RUNNING_D3D_FULL_SCREEN)
            .unwrap_or(false)
    };

    if fg.0.is_null() {
        return d3d_exclusive && mon.is_primary;
    }

    unsafe {
        if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
    }

    let class = get_window_class(fg);
    if matches!(
        class.as_str(),
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "HazelDeck_Coordinator"
            | "HazelDeck_HUD"
            | "HazelDeck_TopBar"
            | "HazelDeck_Dock"
            | "HazelDeck_DockBg"
            | "HazelDeck_Preview"
            | "HazelDeck_Search"
            | "HazelDeck_Launcher"
            | "HazelDeck_Settings"
            | "HazelDeck_Switcher"
            | "HazelDeck_Menu"
    ) {
        return false;
    }

    let hmon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
    if hmon.0 as isize != mon.hmonitor {
        return false;
    }

    // Exclusive DirectX/Vulkan fullscreen games report QUNS_RUNNING_D3D_FULL_SCREEN
    // even when window rects lag during mode switches.
    if d3d_exclusive {
        return true;
    }

    // Prefer DWM extended frame bounds so invisible resize shadows don't skew bounds.
    let mut rect = RECT::default();
    let got_rect = unsafe {
        DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut rect as *mut RECT as *mut _,
            size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(fg, &mut rect).is_ok()
    };
    if !got_rect {
        return false;
    }

    let covers_monitor = rect.left <= mon.bounds.left + 1
        && rect.top <= mon.bounds.top + 1
        && rect.right >= mon.bounds.right - 1
        && rect.bottom >= mon.bounds.bottom - 1;

    if !covers_monitor {
        return false;
    }

    // If the monitor has a reserved work-area inset (Top Bar AppBar or Taskbar),
    // any window covering the full monitor bounds beyond work_area is definitely fullscreen
    // (including Chromium HTML5/F11 fullscreen, which may keep WS_CAPTION/WS_THICKFRAME).
    let work_area_inset = mon.work_area.top > mon.bounds.top
        || mon.work_area.bottom < mon.bounds.bottom
        || mon.work_area.left > mon.bounds.left
        || mon.work_area.right < mon.bounds.right;

    if work_area_inset {
        return true;
    }

    let style = unsafe { GetWindowLongW(fg, GWL_STYLE) as u32 };
    let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
    let has_thickframe = (style & WS_THICKFRAME.0) == WS_THICKFRAME.0;
    let is_maximized = unsafe { IsZoomed(fg).as_bool() };

    if is_maximized && has_caption && has_thickframe {
        return false;
    }

    !has_caption || !has_thickframe
}
