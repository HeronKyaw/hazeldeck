use std::cell::RefCell;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use tracing::{info, warn};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY, VK_CONTROL, VK_ESCAPE, VK_LEFT, VK_LMENU, VK_LWIN,
    VK_MENU, VK_OEM_3, VK_RIGHT, VK_RMENU, VK_RWIN, VK_SHIFT, VK_TAB, VK_VOLUME_DOWN,
    VK_VOLUME_MUTE, VK_VOLUME_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetForegroundWindow, HHOOK, KBDLLHOOKSTRUCT, LLKHF_ALTDOWN, LLKHF_INJECTED,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN,
    WM_SYSKEYUP,
};

use crate::ipc::{EventBus, ShellEvent, SwitcherEvent, UiAction};

/// Sentinel `dwExtraInfo` tag on HazelDeck's own `SendInput` events so we can distinguish
/// them from foreign injected keys (e.g. Explorer replacements like RustyFiles suppressing
/// the Start Menu after intercepting `Win+E`).
const HAZELDECK_INJECTED_TAG: usize = 0x485A_444B;

static SWITCHER_ENABLED: AtomicBool = AtomicBool::new(true);
static SWITCHER_ACTIVE: AtomicBool = AtomicBool::new(false);
static INTERCEPT_VOLUME_KEYS: AtomicBool = AtomicBool::new(true);
static VOLUME_STEP_PERCENT: AtomicU32 = AtomicU32::new(2);
static REPLACE_WIN_KEY: AtomicBool = AtomicBool::new(true);
static WIN_KEY_DOWN: AtomicBool = AtomicBool::new(false);
static WIN_COMBO_USED: AtomicBool = AtomicBool::new(false);
static WIN_DOWN_FG_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static KBD_BUS: RefCell<Option<EventBus>> = const { RefCell::new(None) };
}

/// Ultra-fast low-level keyboard hook for intercepting solo `Win` (Spotlight Search),
/// `Alt+Tab` / `Alt+\`` (Switcher), and hardware volume keys without allocations.
pub struct KeyboardHook {
    hook: HHOOK,
}

impl KeyboardHook {
    pub fn install(
        bus: EventBus,
        switcher_enabled: bool,
        hud_enabled: bool,
        volume_step_percent: u8,
        replace_win_key: bool,
    ) -> Option<Self> {
        SWITCHER_ENABLED.store(switcher_enabled, Ordering::Release);
        SWITCHER_ACTIVE.store(false, Ordering::Release);
        INTERCEPT_VOLUME_KEYS.store(hud_enabled, Ordering::Release);
        VOLUME_STEP_PERCENT.store(volume_step_percent.max(1) as u32, Ordering::Release);
        REPLACE_WIN_KEY.store(replace_win_key, Ordering::Release);
        WIN_KEY_DOWN.store(false, Ordering::Release);
        WIN_COMBO_USED.store(false, Ordering::Release);
        WIN_DOWN_FG_HWND.store(0, Ordering::Release);

        KBD_BUS.with(|cell| {
            *cell.borrow_mut() = Some(bus);
        });

        match unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(low_level_kbd_proc), None, 0) } {
            Ok(hook) => {
                info!(
                    switcher_enabled,
                    intercept_volume_keys = hud_enabled,
                    replace_win_key,
                    "installed WH_KEYBOARD_LL hook"
                );
                Some(Self { hook })
            }
            Err(err) => {
                warn!(error = %err, "SetWindowsHookExW(WH_KEYBOARD_LL) failed; keyboard hook disabled");
                None
            }
        }
    }

    pub fn update_settings(
        &self,
        switcher_enabled: bool,
        hud_enabled: bool,
        volume_step_percent: u8,
        replace_win_key: bool,
    ) {
        SWITCHER_ENABLED.store(switcher_enabled, Ordering::Release);
        INTERCEPT_VOLUME_KEYS.store(hud_enabled, Ordering::Release);
        VOLUME_STEP_PERCENT.store(volume_step_percent.max(1) as u32, Ordering::Release);
        REPLACE_WIN_KEY.store(replace_win_key, Ordering::Release);
        if !switcher_enabled {
            SWITCHER_ACTIVE.store(false, Ordering::Release);
        }
        if !replace_win_key {
            WIN_KEY_DOWN.store(false, Ordering::Release);
            WIN_COMBO_USED.store(false, Ordering::Release);
            WIN_DOWN_FG_HWND.store(0, Ordering::Release);
        }
    }
}

impl Drop for KeyboardHook {
    fn drop(&mut self) {
        SWITCHER_ACTIVE.store(false, Ordering::Release);
        WIN_KEY_DOWN.store(false, Ordering::Release);
        WIN_COMBO_USED.store(false, Ordering::Release);
        unsafe {
            let _ = UnhookWindowsHookEx(self.hook);
        }
        KBD_BUS.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
    }
}

pub fn reset_switcher_active() {
    SWITCHER_ACTIVE.store(false, Ordering::Release);
}

/// Clears transient hook state after UAC prompts, Lock Screen, Sleep/Resume, or RDP reconnects
/// so modifier/switcher state can never remain stuck.
pub fn reset_transient_keys() {
    SWITCHER_ACTIVE.store(false, Ordering::Release);
    WIN_KEY_DOWN.store(false, Ordering::Release);
    WIN_COMBO_USED.store(false, Ordering::Release);
    WIN_DOWN_FG_HWND.store(0, Ordering::Release);
}

#[inline]
fn is_key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

/// Injects an unassigned dummy VK (0xFF) so Windows suppresses the stock Start Menu
/// when the Win key is released, while still letting the Win modifier release cleanly.
fn suppress_stock_start_menu() {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xFF),
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: HAZELDECK_INJECTED_TAG,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(0xFF),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: HAZELDECK_INJECTED_TAG,
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

/// Pure state-transition helper for solo Windows-key tap detection (testable without Win32 hooks).
#[inline]
fn process_win_key_transition(
    vk: u16,
    is_keydown: bool,
    is_keyup: bool,
    win_down: &mut bool,
    combo_used: &mut bool,
) -> bool {
    let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
    if is_win {
        if is_keydown {
            if !*win_down {
                *win_down = true;
                *combo_used = false;
            }
            false
        } else if is_keyup {
            let was_solo = *win_down && !*combo_used;
            *win_down = false;
            *combo_used = false;
            was_solo
        } else {
            false
        }
    } else {
        // Treat either keydown OR keyup of a non-Win key while Win is held as a Win+<key> combo.
        // Third-party hooks installed ahead of HazelDeck (e.g. RustyFiles intercepting Win+E) may
        // swallow the keydown while allowing keyup through.
        if *win_down && (is_keydown || is_keyup) {
            *combo_used = true;
        }
        false
    }
}

unsafe extern "system" fn low_level_kbd_proc(
    n_code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if n_code < 0 {
        return unsafe { CallNextHookEx(None, n_code, wparam, lparam) };
    }

    let msg = wparam.0 as u32;
    let is_keydown = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
    let is_keyup = msg == WM_KEYUP || msg == WM_SYSKEYUP;
    let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let vk = kb.vkCode as u16;
    let is_injected = (kb.flags.0 & LLKHF_INJECTED.0) != 0;

    // 0. Replace solo Windows key tap with HazelDeck Spotlight Search while keeping all Win+<key> combos,
    //    and intercept Win+P to show HazelDeck's Display Projection overlay instead of DisplaySwitch.
    if is_injected {
        // If another keyboard hook / hotkey utility (e.g. RustyFiles replacing Explorer's Win+E)
        // swallowed the combo key and injected a dummy key (such as 0xFF/Ctrl/Shift) to suppress
        // the stock Start Menu while Win is held, mark the Win chord as consumed so releasing Win
        // does not spuriously open HazelDeck Spotlight Search.
        let is_win = vk == VK_LWIN.0 || vk == VK_RWIN.0;
        if kb.dwExtraInfo != HAZELDECK_INJECTED_TAG
            && !is_win
            && WIN_KEY_DOWN.load(Ordering::Acquire)
            && (is_keydown || is_keyup)
        {
            WIN_COMBO_USED.store(true, Ordering::Release);
        }
    } else {
        let mut win_down = WIN_KEY_DOWN.load(Ordering::Acquire);
        let mut combo_used = WIN_COMBO_USED.load(Ordering::Acquire);
        let was_win_down = win_down;

        if win_down && is_keydown && vk == b'P' as u16 {
            WIN_COMBO_USED.store(true, Ordering::Release);
            suppress_stock_start_menu();
            KBD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Ui(UiAction::ToggleProjection));
                }
            });
            return LRESULT(1);
        }

        if win_down && is_keydown && vk == b'N' as u16 {
            WIN_COMBO_USED.store(true, Ordering::Release);
            suppress_stock_start_menu();
            KBD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Ui(UiAction::ToggleNotificationsHotkey));
                }
            });
            return LRESULT(1);
        }

        // macOS-style Screenshot & Screen Recording shortcuts: Win+Shift+3 / 4 / 5
        if win_down
            && is_keydown
            && is_key_down(VK_SHIFT.0)
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_MENU.0)
            && matches!(vk, 0x33 | 0x34 | 0x35)
        {
            WIN_COMBO_USED.store(true, Ordering::Release);
            suppress_stock_start_menu();
            let action = match vk {
                0x33 => UiAction::TakeScreenshotFull,
                0x34 => UiAction::TakeScreenshotRegion,
                _ => UiAction::ToggleScreenshotToolbar,
            };
            KBD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Ui(action));
                }
            });
            return LRESULT(1);
        }

        // Redirect bare Win+S (Windows Search) and Win+C (Windows Copilot/Search) to
        // HazelDeck Spotlight Search while preserving Win+Shift+S (Snipping Tool) and Win+Ctrl+C.
        if win_down
            && is_keydown
            && (vk == b'S' as u16 || vk == b'C' as u16)
            && !is_key_down(VK_SHIFT.0)
            && !is_key_down(VK_CONTROL.0)
            && !is_key_down(VK_MENU.0)
        {
            WIN_COMBO_USED.store(true, Ordering::Release);
            suppress_stock_start_menu();
            KBD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Ui(UiAction::OpenSearch));
                }
            });
            return LRESULT(1);
        }

        if REPLACE_WIN_KEY.load(Ordering::Acquire) {
            let mut trigger_launcher = process_win_key_transition(
                vk,
                is_keydown,
                is_keyup,
                &mut win_down,
                &mut combo_used,
            );
            if !was_win_down && win_down {
                let fg = unsafe { GetForegroundWindow().0 as isize };
                WIN_DOWN_FG_HWND.store(fg, Ordering::Release);
            } else if trigger_launcher {
                let down_fg = WIN_DOWN_FG_HWND.swap(0, Ordering::AcqRel);
                let cur_fg = unsafe { GetForegroundWindow().0 as isize };
                if down_fg != 0 && cur_fg != 0 && cur_fg != down_fg {
                    // Another app (e.g. RustyFiles launched via Win+E) took foreground focus
                    // while Win was held down — do not treat Win release as a solo tap.
                    trigger_launcher = false;
                }
            } else if was_win_down && !win_down {
                WIN_DOWN_FG_HWND.store(0, Ordering::Release);
            }
            WIN_KEY_DOWN.store(win_down, Ordering::Release);
            WIN_COMBO_USED.store(combo_used, Ordering::Release);

            if trigger_launcher {
                suppress_stock_start_menu();
                KBD_BUS.with(|cell| {
                    if let Some(bus) = cell.borrow().as_ref() {
                        bus.emit(ShellEvent::Ui(UiAction::ToggleSearch));
                    }
                });
                // Let the Win keyup pass through after the dummy key so Windows modifier state stays clean.
                return unsafe { CallNextHookEx(None, n_code, wparam, lparam) };
            }
        } else {
            // Still track win_down so Win+P works even if solo Win key replacement is disabled.
            let _ = process_win_key_transition(
                vk,
                is_keydown,
                is_keyup,
                &mut win_down,
                &mut combo_used,
            );
            if !was_win_down && win_down {
                let fg = unsafe { GetForegroundWindow().0 as isize };
                WIN_DOWN_FG_HWND.store(fg, Ordering::Release);
            } else if was_win_down && !win_down {
                WIN_DOWN_FG_HWND.store(0, Ordering::Release);
            }
            WIN_KEY_DOWN.store(win_down, Ordering::Release);
            WIN_COMBO_USED.store(combo_used, Ordering::Release);
        }
    }

    // 1. Intercept hardware volume keys so HazelDeck handles volume directly
    //    without triggering the duplicate stock Windows Volume OSD flyout.
    if INTERCEPT_VOLUME_KEYS.load(Ordering::Acquire)
        && (vk == VK_VOLUME_UP.0 || vk == VK_VOLUME_DOWN.0 || vk == VK_VOLUME_MUTE.0)
    {
        if is_keydown {
            let step = (VOLUME_STEP_PERCENT.load(Ordering::Acquire) as f32) / 100.0;
            let action = if vk == VK_VOLUME_MUTE.0 {
                UiAction::ToggleMute
            } else if vk == VK_VOLUME_UP.0 {
                UiAction::AdjustVolume(step)
            } else {
                UiAction::AdjustVolume(-step)
            };
            KBD_BUS.with(|cell| {
                if let Some(bus) = cell.borrow().as_ref() {
                    bus.emit(ShellEvent::Ui(action));
                }
            });
        }
        return LRESULT(1);
    }

    if !SWITCHER_ENABLED.load(Ordering::Acquire) {
        return unsafe { CallNextHookEx(None, n_code, wparam, lparam) };
    }

    let alt_down = (kb.flags.0 & LLKHF_ALTDOWN.0) != 0;

    // 2. Alt+Tab (not Ctrl+Alt+Tab) -> open/step MRU switcher
    if is_keydown && alt_down && vk == VK_TAB.0 && !is_key_down(VK_CONTROL.0) {
        let reverse = is_key_down(VK_SHIFT.0);
        SWITCHER_ACTIVE.store(true, Ordering::Release);
        emit_switcher(SwitcherEvent::Step { reverse });
        return LRESULT(1);
    }

    // 3. Alt+` (Grave) -> cycle windows within the active app group
    if is_keydown && alt_down && vk == VK_OEM_3.0 && !is_key_down(VK_CONTROL.0) {
        let reverse = is_key_down(VK_SHIFT.0);
        emit_switcher(SwitcherEvent::CycleSameApp { reverse });
        return LRESULT(1);
    }

    // 4. While switcher overlay is active: handle Alt release, Esc cancel, Left/Right navigation
    if SWITCHER_ACTIVE.load(Ordering::Acquire) {
        if is_keyup && (vk == VK_LMENU.0 || vk == VK_RMENU.0 || vk == VK_MENU.0) {
            SWITCHER_ACTIVE.store(false, Ordering::Release);
            emit_switcher(SwitcherEvent::Commit);
            // Let Alt keyup pass through so Windows modifier state stays consistent.
            return unsafe { CallNextHookEx(None, n_code, wparam, lparam) };
        }
        if is_keydown && vk == VK_ESCAPE.0 {
            SWITCHER_ACTIVE.store(false, Ordering::Release);
            emit_switcher(SwitcherEvent::Cancel);
            return LRESULT(1);
        }
        if is_keydown && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
            emit_switcher(SwitcherEvent::Step {
                reverse: vk == VK_LEFT.0,
            });
            return LRESULT(1);
        }
    }

    unsafe { CallNextHookEx(None, n_code, wparam, lparam) }
}

#[inline]
fn emit_switcher(ev: SwitcherEvent) {
    KBD_BUS.with(|cell| {
        if let Some(bus) = cell.borrow().as_ref() {
            bus.emit(ShellEvent::Switcher(ev));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_win_tap_triggers_search_but_win_combo_does_not() {
        let mut down = false;
        let mut combo = false;

        // Solo Win tap (including key-repeat keydowns while held)
        assert!(!process_win_key_transition(VK_LWIN.0, true, false, &mut down, &mut combo));
        assert!(!process_win_key_transition(VK_LWIN.0, true, false, &mut down, &mut combo));
        assert!(process_win_key_transition(VK_LWIN.0, false, true, &mut down, &mut combo));

        // Win + D combo should NOT trigger launcher
        assert!(!process_win_key_transition(VK_LWIN.0, true, false, &mut down, &mut combo));
        assert!(!process_win_key_transition(b'D' as u16, true, false, &mut down, &mut combo));
        assert!(!process_win_key_transition(b'D' as u16, false, true, &mut down, &mut combo));
        assert!(!process_win_key_transition(VK_LWIN.0, false, true, &mut down, &mut combo));

        // Right Win solo tap also triggers launcher
        assert!(!process_win_key_transition(VK_RWIN.0, true, false, &mut down, &mut combo));
        assert!(process_win_key_transition(VK_RWIN.0, false, true, &mut down, &mut combo));

        // Swallowed keydown (e.g. RustyFiles hook swallows 'E' keydown on Win+E, only 'E' keyup arrives)
        assert!(!process_win_key_transition(VK_LWIN.0, true, false, &mut down, &mut combo));
        assert!(!process_win_key_transition(b'E' as u16, false, true, &mut down, &mut combo));
        assert!(!process_win_key_transition(VK_LWIN.0, false, true, &mut down, &mut combo));
    }
}
