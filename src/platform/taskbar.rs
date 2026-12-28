use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use tracing::info;
use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Shell::{
    ABM_GETSTATE, ABM_SETSTATE, ABS_AUTOHIDE, APPBARDATA, SHAppBarMessage,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, GetWindowThreadProcessId, SW_HIDE, SW_SHOW, ShowWindow,
};
use windows::core::w;

use crate::config::{TaskbarConfig, TaskbarMode};

/// Tracks whether HazelDeck currently intends for the stock Windows taskbar to stay hidden.
/// Checked by `win_events` (`EVENT_OBJECT_SHOW`) so Explorer cannot randomly pop `Shell_TrayWnd`
/// back onto the screen while hidden.
static TASKBAR_HIDDEN: AtomicBool = AtomicBool::new(false);
static INITIAL_STATE_SAVED: AtomicBool = AtomicBool::new(false);
static INITIAL_TASKBAR_STATE: AtomicUsize = AtomicUsize::new(0);
static AUTOHIDE_MODIFIED: AtomicBool = AtomicBool::new(false);

pub fn is_taskbar_hidden() -> bool {
    TASKBAR_HIDDEN.load(Ordering::Acquire)
}

/// Called by `WinEventTracker` on `EVENT_OBJECT_SHOW` if Explorer tries to re-show
/// `Shell_TrayWnd` or `Shell_SecondaryTrayWnd` while HazelDeck has them hidden.
pub fn rehide_if_needed(hwnd: HWND) {
    if is_taskbar_hidden() && !hwnd.0.is_null() {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// Manages the stock Windows taskbar while strictly honoring the DEV GATE safety latch.
/// Permanent hide only engages when BOTH `mode == HiddenWithAppbar` AND `allow_permanent_hide == true`.
///
/// Key Windows 11 detail (learned from Seelen UI / WacOS / YASB / TaskbarHider):
/// Merely calling `ShowWindow(Shell_TrayWnd, SW_HIDE)` leaves Windows reserving the 48px
/// bottom work-area strip for the invisible taskbar, causing double-stacked bottom space
/// reservations when HazelDeck's Dock registers its own AppBar. Setting `ABM_SETSTATE` to
/// `ABS_AUTOHIDE` first releases the stock taskbar's permanent work-area claim, and we
/// restore the exact original `ABM_SETSTATE` on exit, recovery (`Ctrl+Alt+Shift+R`), or panic.
pub struct TaskbarGuard {
    restore_on_exit: bool,
    is_hidden: bool,
    initial_autohide_state: usize,
}

impl TaskbarGuard {
    pub fn init(cfg: &TaskbarConfig) -> Self {
        let initial_state = query_taskbar_state();
        if !INITIAL_STATE_SAVED.swap(true, Ordering::AcqRel) {
            INITIAL_TASKBAR_STATE.store(initial_state, Ordering::Release);
        }
        let mut guard = Self {
            restore_on_exit: cfg.restore_on_exit,
            is_hidden: false,
            initial_autohide_state: initial_state,
        };
        guard.apply_mode(cfg);
        guard
    }

    pub fn update_config(&mut self, cfg: &TaskbarConfig) {
        self.restore_on_exit = cfg.restore_on_exit;
        self.apply_mode(cfg);
    }

    /// Re-applies taskbar hide on monitor topology changes (e.g. newly attached secondary displays).
    pub fn on_monitors_changed(&self) {
        if self.is_hidden {
            hide_stock_taskbars();
        }
    }

    fn apply_mode(&mut self, cfg: &TaskbarConfig) {
        let effective = cfg.effective_mode();
        match effective {
            TaskbarMode::AutoHideDevGate => {
                if self.is_hidden {
                    emergency_restore_taskbar();
                    self.is_hidden = false;
                }
                info!(
                    configured = ?cfg.mode,
                    effective = ?effective,
                    initial_state = self.initial_autohide_state,
                    "taskbar guard active in DEV GATE mode (stock taskbar kept visible)"
                );
            }
            TaskbarMode::Untouched => {
                if self.is_hidden {
                    emergency_restore_taskbar();
                    self.is_hidden = false;
                }
                info!("taskbar guard in untouched mode");
            }
            TaskbarMode::HiddenWithAppbar => {
                // Release the stock taskbar's static work-area reservation first by enabling
                // ABS_AUTOHIDE if it wasn't already enabled, then hide the taskbar windows.
                let cur_state = query_taskbar_state();
                if (cur_state & (ABS_AUTOHIDE as usize)) == 0 {
                    set_taskbar_state(cur_state | (ABS_AUTOHIDE as usize));
                    AUTOHIDE_MODIFIED.store(true, Ordering::Release);
                }
                TASKBAR_HIDDEN.store(true, Ordering::Release);
                hide_stock_taskbars();
                self.is_hidden = true;
                info!(
                    restore_on_exit = self.restore_on_exit,
                    "Phase 4 taskbar cutover active: stock Windows taskbars hidden + work-area released (Ctrl+Alt+Shift+R to restore)"
                );
            }
        }
    }

    pub fn restore_now(&mut self) {
        emergency_restore_taskbar();
        self.is_hidden = false;
        info!(
            initial_state = self.initial_autohide_state,
            "restored stock Windows taskbar surfaces"
        );
    }
}

impl Drop for TaskbarGuard {
    fn drop(&mut self) {
        if self.restore_on_exit {
            emergency_restore_taskbar();
            self.is_hidden = false;
        }
    }
}

fn query_taskbar_state() -> usize {
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) }
}

/// Finds Explorer's real `Shell_TrayWnd`, skipping HazelDeck's own `Shell_TrayWnd` tray proxy.
pub fn find_explorer_tray_wnd() -> Option<HWND> {
    let my_pid = unsafe { GetCurrentProcessId() };
    let mut prev = HWND::default();
    unsafe {
        while let Ok(h) = FindWindowExW(HWND::default(), prev, w!("Shell_TrayWnd"), None) {
            if h.0.is_null() {
                break;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != 0 && pid != my_pid {
                return Some(h);
            }
            prev = h;
        }
    }
    None
}

fn set_taskbar_state(state: usize) {
    let tray = find_explorer_tray_wnd().unwrap_or_default();
    let mut abd = APPBARDATA {
        cbSize: size_of::<APPBARDATA>() as u32,
        hWnd: tray,
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    unsafe {
        let _ = SHAppBarMessage(ABM_SETSTATE, &mut abd);
    }
}

fn hide_stock_taskbars() {
    unsafe {
        if let Some(tray) = find_explorer_tray_wnd() {
            let _ = ShowWindow(tray, SW_HIDE);
        }

        let mut prev = HWND::default();
        while let Ok(sec) = FindWindowExW(
            HWND::default(),
            prev,
            w!("Shell_SecondaryTrayWnd"),
            None,
        ) {
            if sec.0.is_null() {
                break;
            }
            let _ = ShowWindow(sec, SW_HIDE);
            prev = sec;
        }
    }
}

/// Panic-safe, idempotent taskbar restoration called by `Ctrl+Alt+Shift+R`,
/// normal shutdown, and `std::panic::set_hook`.
pub fn emergency_restore_taskbar() {
    TASKBAR_HIDDEN.store(false, Ordering::Release);

    if AUTOHIDE_MODIFIED.swap(false, Ordering::AcqRel) && INITIAL_STATE_SAVED.load(Ordering::Acquire)
    {
        set_taskbar_state(INITIAL_TASKBAR_STATE.load(Ordering::Acquire));
    }

    unsafe {
        if let Some(tray) = find_explorer_tray_wnd() {
            let _ = ShowWindow(tray, SW_SHOW);
        }

        // Restore all secondary monitor taskbars as well.
        let mut prev = HWND::default();
        while let Ok(sec) = FindWindowExW(
            HWND::default(),
            prev,
            w!("Shell_SecondaryTrayWnd"),
            None,
        ) {
            if sec.0.is_null() {
                break;
            }
            let _ = ShowWindow(sec, SW_SHOW);
            prev = sec;
        }
    }
}
