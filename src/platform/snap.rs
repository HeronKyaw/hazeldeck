use std::collections::HashMap;
use std::mem::size_of;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use tracing::debug;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, GetWindowLongW, GetWindowRect, GWL_STYLE, IsIconic,
    IsWindowVisible, IsZoomed, SW_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow,
    WS_THICKFRAME,
};

use crate::platform::dpi::dip_to_px;
use crate::platform::monitors::{MonitorInfo, MonitorRect};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapZone {
    LeftHalf,
    RightHalf,
    TopHalf,
    BottomHalf,
    TopLeftQuarter,
    TopRightQuarter,
    BottomLeftQuarter,
    BottomRightQuarter,
    LeftThird,
    CenterThird,
    RightThird,
    LeftTwoThirds,
    RightTwoThirds,
    Center,
    Maximize,
}

#[derive(Debug, Default)]
struct SnapTracker {
    /// Original pre-snap `RECT` per window HWND so `restore_foreground_window` can undo snapping.
    restore_rects: HashMap<isize, RECT>,
    /// Last applied `(zone, monitor_id, timestamp)` per HWND for repeated-press cycling & drag guard.
    last_snap: HashMap<isize, (SnapZone, String, Instant)>,
}

fn tracker() -> &'static Mutex<SnapTracker> {
    static TRACKER: OnceLock<Mutex<SnapTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(SnapTracker::default()))
}

/// Pure layout calculation for a snapped window within a monitor's work area.
pub fn compute_snap_rect(work: MonitorRect, zone: SnapZone, gap_px: i32) -> MonitorRect {
    let g = gap_px.max(0);
    let inner_l = work.left + g;
    let inner_t = work.top + g;
    let inner_r = (work.right - g).max(inner_l + 100);
    let inner_b = (work.bottom - g).max(inner_t + 100);
    let inner_w = inner_r - inner_l;
    let inner_h = inner_b - inner_t;
    let half_w = (inner_w - g) / 2;
    let half_h = (inner_h - g) / 2;
    let third_w = (inner_w - 2 * g) / 3;
    let two_thirds_w = inner_w - g - third_w;

    match zone {
        SnapZone::LeftHalf => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_l + half_w,
            bottom: inner_b,
        },
        SnapZone::RightHalf => MonitorRect {
            left: inner_r - half_w,
            top: inner_t,
            right: inner_r,
            bottom: inner_b,
        },
        SnapZone::TopHalf => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_r,
            bottom: inner_t + half_h,
        },
        SnapZone::BottomHalf => MonitorRect {
            left: inner_l,
            top: inner_b - half_h,
            right: inner_r,
            bottom: inner_b,
        },
        SnapZone::TopLeftQuarter => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_l + half_w,
            bottom: inner_t + half_h,
        },
        SnapZone::TopRightQuarter => MonitorRect {
            left: inner_r - half_w,
            top: inner_t,
            right: inner_r,
            bottom: inner_t + half_h,
        },
        SnapZone::BottomLeftQuarter => MonitorRect {
            left: inner_l,
            top: inner_b - half_h,
            right: inner_l + half_w,
            bottom: inner_b,
        },
        SnapZone::BottomRightQuarter => MonitorRect {
            left: inner_r - half_w,
            top: inner_b - half_h,
            right: inner_r,
            bottom: inner_b,
        },
        SnapZone::LeftThird => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_l + third_w,
            bottom: inner_b,
        },
        SnapZone::CenterThird => {
            let l = inner_l + third_w + g;
            MonitorRect {
                left: l,
                top: inner_t,
                right: (l + third_w).min(inner_r),
                bottom: inner_b,
            }
        }
        SnapZone::RightThird => MonitorRect {
            left: inner_r - third_w,
            top: inner_t,
            right: inner_r,
            bottom: inner_b,
        },
        SnapZone::LeftTwoThirds => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_l + two_thirds_w,
            bottom: inner_b,
        },
        SnapZone::RightTwoThirds => MonitorRect {
            left: inner_r - two_thirds_w,
            top: inner_t,
            right: inner_r,
            bottom: inner_b,
        },
        SnapZone::Center => {
            let cw = ((inner_w as f32) * 0.72).round() as i32;
            let ch = ((inner_h as f32) * 0.78).round() as i32;
            let l = inner_l + (inner_w - cw) / 2;
            let t = inner_t + (inner_h - ch) / 2;
            MonitorRect {
                left: l,
                top: t,
                right: l + cw,
                bottom: t + ch,
            }
        }
        SnapZone::Maximize => MonitorRect {
            left: inner_l,
            top: inner_t,
            right: inner_r,
            bottom: inner_b,
        },
    }
}

/// Cycles `LeftHalf -> LeftTwoThirds -> LeftThird -> LeftHalf` (and symmetrically for Right,
/// and `Center -> CenterThird -> Center`) when the same directional snap is pressed repeatedly.
pub fn next_cycle_zone(requested: SnapZone, prev: Option<SnapZone>) -> SnapZone {
    match (requested, prev) {
        (SnapZone::LeftHalf, Some(SnapZone::LeftHalf)) => SnapZone::LeftTwoThirds,
        (SnapZone::LeftHalf, Some(SnapZone::LeftTwoThirds)) => SnapZone::LeftThird,
        (SnapZone::LeftHalf, Some(SnapZone::LeftThird)) => SnapZone::LeftHalf,
        (SnapZone::RightHalf, Some(SnapZone::RightHalf)) => SnapZone::RightTwoThirds,
        (SnapZone::RightHalf, Some(SnapZone::RightTwoThirds)) => SnapZone::RightThird,
        (SnapZone::RightHalf, Some(SnapZone::RightThird)) => SnapZone::RightHalf,
        (SnapZone::Center, Some(SnapZone::Center)) => SnapZone::CenterThird,
        (SnapZone::Center, Some(SnapZone::CenterThird)) => SnapZone::Center,
        _ => requested,
    }
}

/// Detects whether a drag release at `(cursor_x, cursor_y)` falls into an edge or corner snap zone.
pub fn detect_drag_snap_zone(
    cursor_x: i32,
    cursor_y: i32,
    mon: &MonitorInfo,
) -> Option<SnapZone> {
    let b = mon.bounds;
    if cursor_x < b.left || cursor_x >= b.right || cursor_y < b.top || cursor_y >= b.bottom {
        return None;
    }
    let edge_px = dip_to_px(10, mon.dpi).max(6);
    let corner_px = dip_to_px(96, mon.dpi).max(64);

    let at_left = (cursor_x - b.left) <= edge_px;
    let at_right = (b.right - 1 - cursor_x) <= edge_px;
    let at_top = (cursor_y - b.top) <= edge_px;
    let at_bottom = (b.bottom - 1 - cursor_y) <= edge_px;

    let near_top = (cursor_y - b.top) <= corner_px;
    let near_bottom = (b.bottom - 1 - cursor_y) <= corner_px;
    let near_left = (cursor_x - b.left) <= corner_px;
    let near_right = (b.right - 1 - cursor_x) <= corner_px;

    if (at_left && near_top) || (at_top && near_left) {
        Some(SnapZone::TopLeftQuarter)
    } else if (at_right && near_top) || (at_top && near_right) {
        Some(SnapZone::TopRightQuarter)
    } else if (at_left && near_bottom) || (at_bottom && near_left) {
        Some(SnapZone::BottomLeftQuarter)
    } else if (at_right && near_bottom) || (at_bottom && near_right) {
        Some(SnapZone::BottomRightQuarter)
    } else if at_left {
        Some(SnapZone::LeftHalf)
    } else if at_right {
        Some(SnapZone::RightHalf)
    } else if at_top {
        Some(SnapZone::Maximize)
    } else {
        None
    }
}

/// Snaps the current foreground window to `zone` on its monitor, compensating for Windows 11's
/// invisible DWM resize borders so snapped windows align crisply. Repeated Left/Right/Center
/// presses cycle through thirds automatically.
pub fn snap_foreground_window(zone: SnapZone, monitors: &[MonitorInfo], gap_dip: i32) {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return;
    }

    let key = hwnd.0 as isize;
    let effective_zone = if let Ok(guard) = tracker().lock() {
        let prev = guard
            .last_snap
            .get(&key)
            .filter(|(_, _, ts)| ts.elapsed() < Duration::from_secs(4))
            .map(|(z, _, _)| *z);
        next_cycle_zone(zone, prev)
    } else {
        zone
    };

    let Some(mon) = monitor_for_window(hwnd, monitors) else {
        return;
    };
    snap_hwnd_to_monitor(hwnd, effective_zone, mon, gap_dip);
}

/// Restores the current foreground window back to its pre-snap position and size.
pub fn restore_foreground_window() {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return;
    }
    let key = hwnd.0 as isize;
    let saved = if let Ok(mut guard) = tracker().lock() {
        guard.last_snap.remove(&key);
        guard.restore_rects.remove(&key)
    } else {
        None
    };

    let Some(rect) = saved else {
        return;
    };

    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            rect.left,
            rect.top,
            (rect.right - rect.left).max(200),
            (rect.bottom - rect.top).max(160),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    debug!(hwnd = key, "restored foreground window to pre-snap rect");
}

/// Moves the current foreground window to the next (`delta > 0`) or previous (`delta < 0`)
/// monitor sorted spatially left-to-right. If the window was snapped, it re-applies the same
/// snap zone on the target monitor; otherwise it preserves relative position & size.
pub fn throw_foreground_window(delta: i32, monitors: &[MonitorInfo], gap_dip: i32) {
    if monitors.len() < 2 {
        return;
    }
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return;
    }

    let mut ordered: Vec<&MonitorInfo> = monitors.iter().collect();
    ordered.sort_by_key(|m| (m.bounds.left, m.bounds.top));

    let Some(cur_mon) = monitor_for_window(hwnd, monitors) else {
        return;
    };
    let Some(cur_idx) = ordered.iter().position(|m| m.id == cur_mon.id) else {
        return;
    };
    let len = ordered.len() as i32;
    let target_idx = (cur_idx as i32 + delta).rem_euclid(len) as usize;
    let target_mon = ordered[target_idx];

    let key = hwnd.0 as isize;
    let existing_zone = tracker()
        .lock()
        .ok()
        .and_then(|g| g.last_snap.get(&key).map(|(z, _, _)| *z));

    if let Some(zone) = existing_zone {
        snap_hwnd_to_monitor(hwnd, zone, target_mon, gap_dip);
        return;
    }

    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
        return;
    }

    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }

    let w = (rect.right - rect.left).max(200);
    let h = (rect.bottom - rect.top).max(160);
    let src_w = (cur_mon.work_area.right - cur_mon.work_area.left).max(1);
    let src_h = (cur_mon.work_area.bottom - cur_mon.work_area.top).max(1);
    let rel_x = (rect.left - cur_mon.work_area.left) as f32 / src_w as f32;
    let rel_y = (rect.top - cur_mon.work_area.top) as f32 / src_h as f32;

    let dst = target_mon.work_area;
    let dst_w = (dst.right - dst.left).max(200);
    let dst_h = (dst.bottom - dst.top).max(160);
    let new_w = w.min(dst_w);
    let new_h = h.min(dst_h);
    let new_x = (dst.left + (rel_x * dst_w as f32).round() as i32)
        .clamp(dst.left, (dst.right - new_w).max(dst.left));
    let new_y = (dst.top + (rel_y * dst_h as f32).round() as i32)
        .clamp(dst.top, (dst.bottom - new_h).max(dst.top));

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            new_x,
            new_y,
            new_w,
            new_h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    debug!(
        hwnd = key,
        target = %target_mon.id,
        new_x,
        new_y,
        "threw foreground window across monitors"
    );
}

/// Called on `WindowEvent::MovedOrResized` (which fires on `EVENT_SYSTEM_MOVESIZEEND`).
/// If the user released a dragged resizable window at a monitor edge or corner, snaps it cleanly.
pub fn maybe_snap_after_drag(hwnd_raw: isize, monitors: &[MonitorInfo], gap_dip: i32) {
    let hwnd = HWND(hwnd_raw as *mut _);
    if hwnd.0.is_null() {
        return;
    }

    // Ignore our own recent programmatic snaps (within 350ms).
    if let Ok(guard) = tracker().lock() {
        if let Some((_, _, ts)) = guard.last_snap.get(&hwnd_raw) {
            if ts.elapsed() < Duration::from_millis(350) {
                return;
            }
        }
    }

    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return;
        }
        // Only snap resizable top-level windows.
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & WS_THICKFRAME.0) == 0 {
            return;
        }
    }

    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_err() {
        return;
    }
    let Some(mon) = monitors.iter().find(|m| {
        pt.x >= m.bounds.left
            && pt.x < m.bounds.right
            && pt.y >= m.bounds.top
            && pt.y < m.bounds.bottom
    }) else {
        return;
    };

    if let Some(zone) = detect_drag_snap_zone(pt.x, pt.y, mon) {
        snap_hwnd_to_monitor(hwnd, zone, mon, gap_dip);
    }
}

fn monitor_for_window<'a>(hwnd: HWND, monitors: &'a [MonitorInfo]) -> Option<&'a MonitorInfo> {
    let mut cur_rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut cur_rect) }.is_err() {
        return None;
    }
    let cx = (cur_rect.left + cur_rect.right) / 2;
    let cy = (cur_rect.top + cur_rect.bottom) / 2;
    monitors
        .iter()
        .find(|m| {
            cx >= m.bounds.left
                && cx < m.bounds.right
                && cy >= m.bounds.top
                && cy < m.bounds.bottom
        })
        .or_else(|| monitors.iter().find(|m| m.is_primary))
        .or_else(|| monitors.first())
}

fn snap_hwnd_to_monitor(hwnd: HWND, zone: SnapZone, mon: &MonitorInfo, gap_dip: i32) {
    let key = hwnd.0 as isize;
    let mut pre_rect = RECT::default();
    let has_pre = unsafe { GetWindowRect(hwnd, &mut pre_rect) }.is_ok();

    if let Ok(mut guard) = tracker().lock() {
        if has_pre && !guard.restore_rects.contains_key(&key) {
            if guard.restore_rects.len() > 128 {
                guard.restore_rects.clear();
            }
            guard.restore_rects.insert(key, pre_rect);
        }
        guard
            .last_snap
            .insert(key, (zone, mon.id.clone(), Instant::now()));
    }

    unsafe {
        if IsZoomed(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
    }

    // Measure invisible DWM shadow/border inset so visual edges align flush.
    let mut win_rect = RECT::default();
    let mut dwm_rect = RECT::default();
    let (pad_l, pad_t, pad_r, pad_b) = unsafe {
        if GetWindowRect(hwnd, &mut win_rect).is_ok()
            && DwmGetWindowAttribute(
                hwnd,
                DWMWA_EXTENDED_FRAME_BOUNDS,
                (&mut dwm_rect as *mut RECT).cast(),
                size_of::<RECT>() as u32,
            )
            .is_ok()
        {
            (
                (dwm_rect.left - win_rect.left).clamp(0, 24),
                (dwm_rect.top - win_rect.top).clamp(0, 24),
                (win_rect.right - dwm_rect.right).clamp(0, 24),
                (win_rect.bottom - dwm_rect.bottom).clamp(0, 24),
            )
        } else {
            (0, 0, 0, 0)
        }
    };

    let gap_px = dip_to_px(gap_dip.max(0), mon.dpi);
    let target = compute_snap_rect(mon.work_area, zone, gap_px);
    let x = target.left - pad_l;
    let y = target.top - pad_t;
    let w = (target.right - target.left) + pad_l + pad_r;
    let h = (target.bottom - target.top) + pad_t + pad_b;

    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND::default(),
            x,
            y,
            w.max(200),
            h.max(160),
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    debug!(?zone, x, y, w, h, "snapped window");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_mon() -> MonitorInfo {
        MonitorInfo {
            id: "mon-1".to_string(),
            gdi_name: "\\\\.\\DISPLAY1".to_string(),
            hmonitor: 1,
            bounds: MonitorRect {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            work_area: MonitorRect {
                left: 0,
                top: 32,
                right: 1920,
                bottom: 1020,
            },
            dpi: 96,
            is_primary: true,
        }
    }

    #[test]
    fn snap_rects_tile_work_area_cleanly_with_gap() {
        let work = test_mon().work_area;
        let left = compute_snap_rect(work, SnapZone::LeftHalf, 8);
        let right = compute_snap_rect(work, SnapZone::RightHalf, 8);
        assert_eq!(left.left, 8);
        assert_eq!(right.right, 1912);
        assert!(right.left - left.right >= 8);
        assert_eq!(left.top, 40);
        assert_eq!(left.bottom, 1012);

        let center = compute_snap_rect(work, SnapZone::Center, 8);
        assert!(center.left > work.left && center.right < work.right);
        assert!(center.top > work.top && center.bottom < work.bottom);
    }

    #[test]
    fn snap_quarters_and_thirds_do_not_overlap() {
        let work = test_mon().work_area;
        let tl = compute_snap_rect(work, SnapZone::TopLeftQuarter, 8);
        let tr = compute_snap_rect(work, SnapZone::TopRightQuarter, 8);
        let bl = compute_snap_rect(work, SnapZone::BottomLeftQuarter, 8);
        let br = compute_snap_rect(work, SnapZone::BottomRightQuarter, 8);

        assert!(tr.left >= tl.right + 8);
        assert!(bl.top >= tl.bottom + 8);
        assert!(br.left >= bl.right + 8);
        assert!(br.top >= tr.bottom + 8);

        let l3 = compute_snap_rect(work, SnapZone::LeftThird, 8);
        let c3 = compute_snap_rect(work, SnapZone::CenterThird, 8);
        let r3 = compute_snap_rect(work, SnapZone::RightThird, 8);
        assert!(c3.left >= l3.right + 8);
        assert!(r3.left >= c3.right + 8);

        let l23 = compute_snap_rect(work, SnapZone::LeftTwoThirds, 8);
        assert!(r3.left >= l23.right + 8);
    }

    #[test]
    fn repeated_left_right_snap_cycles_thirds() {
        assert_eq!(
            next_cycle_zone(SnapZone::LeftHalf, None),
            SnapZone::LeftHalf
        );
        assert_eq!(
            next_cycle_zone(SnapZone::LeftHalf, Some(SnapZone::LeftHalf)),
            SnapZone::LeftTwoThirds
        );
        assert_eq!(
            next_cycle_zone(SnapZone::LeftHalf, Some(SnapZone::LeftTwoThirds)),
            SnapZone::LeftThird
        );
        assert_eq!(
            next_cycle_zone(SnapZone::LeftHalf, Some(SnapZone::LeftThird)),
            SnapZone::LeftHalf
        );
    }

    #[test]
    fn drag_zone_detection_identifies_edges_and_corners() {
        let mon = test_mon();
        assert_eq!(detect_drag_snap_zone(2, 500, &mon), Some(SnapZone::LeftHalf));
        assert_eq!(detect_drag_snap_zone(1918, 500, &mon), Some(SnapZone::RightHalf));
        assert_eq!(detect_drag_snap_zone(960, 2, &mon), Some(SnapZone::Maximize));
        assert_eq!(detect_drag_snap_zone(4, 20, &mon), Some(SnapZone::TopLeftQuarter));
        assert_eq!(detect_drag_snap_zone(1916, 1070, &mon), Some(SnapZone::BottomRightQuarter));
        assert_eq!(detect_drag_snap_zone(960, 540, &mon), None);
    }
}
