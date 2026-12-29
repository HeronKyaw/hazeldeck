use thiserror::Error;
use tracing::{info, warn};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_OEM_3, VK_SPACE, VK_TAB,
};

use crate::ipc::HotkeyId;

#[derive(Debug, Error)]
pub enum HotkeyError {
    #[error("empty hotkey specification")]
    Empty,
    #[error("unknown hotkey token '{0}'")]
    UnknownToken(String),
    #[error("missing virtual key in hotkey specification '{0}'")]
    MissingKey(String),
    #[error("RegisterHotKey failed for '{spec}': {source}")]
    Win32 {
        spec: String,
        #[source]
        source: windows::core::Error,
    },
}

pub struct HotkeyManager {
    registered: Vec<HotkeyId>,
}

impl HotkeyManager {
    pub fn new() -> Self {
        Self {
            registered: Vec::new(),
        }
    }

    pub fn register(
        &mut self,
        hwnd: HWND,
        id: HotkeyId,
        spec: &str,
    ) -> Result<(), HotkeyError> {
        let (mods, vk) = parse_hotkey(spec)?;
        unsafe {
            RegisterHotKey(hwnd, id as i32, mods | MOD_NOREPEAT, vk).map_err(|source| {
                HotkeyError::Win32 {
                    spec: spec.to_string(),
                    source,
                }
            })?;
        }
        self.registered.push(id);
        info!(hotkey = spec, id = ?id, "registered global hotkey");
        Ok(())
    }

    pub fn unregister_all(&mut self, hwnd: HWND) {
        for id in self.registered.drain(..) {
            unsafe {
                if let Err(err) = UnregisterHotKey(hwnd, id as i32) {
                    warn!(error = %err, id = ?id, "UnregisterHotKey failed");
                }
            }
        }
    }
}

pub fn parse_hotkey(spec: &str) -> Result<(HOT_KEY_MODIFIERS, u32), HotkeyError> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(HotkeyError::Empty);
    }

    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut vk: Option<u32> = None;

    for raw_part in trimmed.split('+') {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" | "super" | "meta" => mods |= MOD_WIN,
            "space" => vk = Some(VK_SPACE.0 as u32),
            "tab" => vk = Some(VK_TAB.0 as u32),
            "grave" | "`" | "tilde" => vk = Some(VK_OEM_3.0 as u32),
            "printscreen" | "prtsc" | "prtscr" | "snapshot" => vk = Some(0x2C),
            "esc" | "escape" => vk = Some(0x1B),
            "enter" | "return" => vk = Some(0x0D),
            "backspace" | "back" => vk = Some(0x08),
            "delete" | "del" => vk = Some(0x2E),
            "insert" | "ins" => vk = Some(0x2D),
            "home" => vk = Some(0x24),
            "end" => vk = Some(0x23),
            "pageup" | "pgup" => vk = Some(0x21),
            "pagedown" | "pgdn" => vk = Some(0x22),
            "left" => vk = Some(0x25),
            "up" => vk = Some(0x26),
            "right" => vk = Some(0x27),
            "down" => vk = Some(0x28),
            "minus" | "-" => vk = Some(0xBD),
            "equal" | "equals" | "=" => vk = Some(0xBB),
            "bracketleft" | "[" => vk = Some(0xDB),
            "bracketright" | "]" => vk = Some(0xDD),
            other => {
                if other.len() == 1 {
                    let b = other.as_bytes()[0].to_ascii_uppercase();
                    if b.is_ascii_alphanumeric() {
                        vk = Some(b as u32);
                        continue;
                    }
                }
                if let Some(fnum) = other.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()) {
                    if (1..=12).contains(&fnum) {
                        vk = Some(0x70 + (fnum - 1)); // VK_F1..VK_F12
                        continue;
                    }
                }
                return Err(HotkeyError::UnknownToken(part.to_string()));
            }
        }
    }

    let key = vk.ok_or_else(|| HotkeyError::MissingKey(spec.to_string()))?;
    Ok((mods, key))
}

/// Formats a virtual key + modifier state into a canonical HazelDeck hotkey string
/// (e.g. `"Ctrl+Alt+Shift+Left"`). Returns `None` for standalone modifier keys or unsupported VKs.
pub fn format_hotkey_from_vk(ctrl: bool, alt: bool, shift: bool, win: bool, vk: u32) -> Option<String> {
    // Ignore bare modifier presses.
    if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5) {
        return None;
    }
    let key_name = match vk {
        0x20 => "Space".to_string(),
        0x09 => "Tab".to_string(),
        0xC0 => "Grave".to_string(),
        0x2C => "PrintScreen".to_string(),
        0x1B => "Escape".to_string(),
        0x0D => "Enter".to_string(),
        0x08 => "Backspace".to_string(),
        0x2E => "Delete".to_string(),
        0x2D => "Insert".to_string(),
        0x24 => "Home".to_string(),
        0x23 => "End".to_string(),
        0x21 => "PageUp".to_string(),
        0x22 => "PageDown".to_string(),
        0x25 => "Left".to_string(),
        0x26 => "Up".to_string(),
        0x27 => "Right".to_string(),
        0x28 => "Down".to_string(),
        0xBD => "Minus".to_string(),
        0xBB => "Equal".to_string(),
        0xDB => "BracketLeft".to_string(),
        0xDD => "BracketRight".to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x70 + 1),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        _ => return None,
    };

    // Require at least one modifier unless it's a function key or PrintScreen.
    let has_mod = ctrl || alt || shift || win;
    if !has_mod && !matches!(vk, 0x70..=0x7B | 0x2C) {
        return None;
    }

    let mut parts = Vec::with_capacity(5);
    if ctrl {
        parts.push("Ctrl");
    }
    if alt {
        parts.push("Alt");
    }
    if shift {
        parts.push("Shift");
    }
    if win {
        parts.push("Win");
    }
    let mut out = parts.join("+");
    if !out.is_empty() {
        out.push('+');
    }
    out.push_str(&key_name);
    Some(out)
}

/// Checks a candidate hotkey string for syntax errors or conflicts against all other configured
/// HazelDeck hotkeys. Returns `Some(warning_message)` if invalid or conflicting.
pub fn check_hotkey_conflict(
    field_key: &str,
    spec: &str,
    all_bindings: &[(&str, &str, &str)],
) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let Ok((mods, vk)) = parse_hotkey(trimmed) else {
        return Some(format!("Invalid hotkey syntax: '{trimmed}'"));
    };
    for &(other_key, other_label, other_spec) in all_bindings {
        if other_key == field_key || other_spec.trim().is_empty() {
            continue;
        }
        if let Ok((o_mods, o_vk)) = parse_hotkey(other_spec) {
            if o_mods == mods && o_vk == vk {
                return Some(format!("Conflicts with {other_label}"));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recovery_and_shell_hotkeys() {
        let (mods, vk) = parse_hotkey("Ctrl+Alt+Shift+R").unwrap();
        assert_eq!(mods, MOD_CONTROL | MOD_ALT | MOD_SHIFT);
        assert_eq!(vk, b'R' as u32);

        let (mods, vk) = parse_hotkey("Alt+Space").unwrap();
        assert_eq!(mods, MOD_ALT);
        assert_eq!(vk, VK_SPACE.0 as u32);

        let (mods, vk) = parse_hotkey("Alt+Grave").unwrap();
        assert_eq!(mods, MOD_ALT);
        assert_eq!(vk, VK_OEM_3.0 as u32);
    }

    #[test]
    fn rejects_invalid_hotkey_specs() {
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("Ctrl+Alt").is_err());
        assert!(parse_hotkey("Ctrl+InvalidKey").is_err());
    }

    #[test]
    fn formats_hotkeys_and_detects_conflicts() {
        assert_eq!(
            format_hotkey_from_vk(true, true, false, false, 0x25).as_deref(),
            Some("Ctrl+Alt+Left")
        );
        assert_eq!(
            format_hotkey_from_vk(false, true, false, false, 0x20).as_deref(),
            Some("Alt+Space")
        );
        // Bare modifiers or unmodified letters are rejected
        assert_eq!(format_hotkey_from_vk(true, false, false, false, 0x11), None);
        assert_eq!(format_hotkey_from_vk(false, false, false, false, b'A' as u32), None);
        // Unmodified F-keys are allowed
        assert_eq!(
            format_hotkey_from_vk(false, false, false, false, 0x78).as_deref(),
            Some("F9")
        );

        let bindings = [
            ("hotkeys.search", "Spotlight Search", "Alt+Space"),
            ("hotkeys.snap_left", "Snap Left", "Ctrl+Alt+Left"),
        ];
        assert!(check_hotkey_conflict("hotkeys.snap_right", "Ctrl+Alt+Left", &bindings).is_some());
        assert!(check_hotkey_conflict("hotkeys.snap_left", "Ctrl+Alt+Left", &bindings).is_none());
        assert!(check_hotkey_conflict("hotkeys.snap_right", "Ctrl+Alt+Right", &bindings).is_none());
    }
}
