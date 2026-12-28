use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::config::TilingWmBackend;
use crate::ipc::{EventBus, ShellEvent, TilingWorkspaceItem, TilingWorkspaceSnapshot};

/// Optional background bridge for GlazeWM and Komorebi workspaces.
/// Does zero work when `enabled == false` or `backend == Disabled`.
pub struct TilingWmService {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    backend: TilingWmBackend,
}

impl TilingWmService {
    pub fn start(bus: EventBus, enabled: bool, backend: TilingWmBackend) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        if !enabled || backend == TilingWmBackend::Disabled {
            return Self {
                stop,
                thread: None,
                backend,
            };
        }

        let stop_flag = stop.clone();
        let handle = thread::Builder::new()
            .name("hazeldeck-tiling-wm".to_string())
            .spawn(move || tiling_wm_loop(bus, stop_flag, backend))
            .ok();

        Self {
            stop,
            thread: handle,
            backend,
        }
    }

    pub fn focus_workspace(&self, wm_name: &str, workspace_id: &str) {
        let ws = workspace_id.to_string();
        let is_glaze = wm_name.eq_ignore_ascii_case("GlazeWM")
            || self.backend == TilingWmBackend::GlazeWm;
        let is_komorebi = wm_name.eq_ignore_ascii_case("Komorebi")
            || self.backend == TilingWmBackend::Komorebi;

        let _ = thread::Builder::new()
            .name("hazeldeck-tiling-focus".to_string())
            .spawn(move || {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                if is_glaze {
                    let _ = Command::new("glazewm")
                        .args(["command", "focus", "--workspace", &ws])
                        .creation_flags(CREATE_NO_WINDOW)
                        .status();
                } else if is_komorebi {
                    let _ = Command::new("komorebic")
                        .args(["focus-workspace", &ws])
                        .creation_flags(CREATE_NO_WINDOW)
                        .status();
                }
            });
    }
}

impl Drop for TilingWmService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn tiling_wm_loop(bus: EventBus, stop: Arc<AtomicBool>, backend: TilingWmBackend) {
    let mut last_snap = TilingWorkspaceSnapshot::default();
    while !stop.load(Ordering::Acquire) {
        let snap = match backend {
            TilingWmBackend::GlazeWm => query_glazewm().unwrap_or_default(),
            TilingWmBackend::Komorebi => query_komorebi().unwrap_or_default(),
            TilingWmBackend::Auto => query_glazewm()
                .or_else(query_komorebi)
                .unwrap_or_default(),
            TilingWmBackend::Disabled => break,
        };
        if snap != last_snap {
            last_snap = snap.clone();
            bus.emit(ShellEvent::TilingWorkspacesChanged(snap));
        }
        // Sleep in small increments so shutdown is responsive.
        for _ in 0..10 {
            if stop.load(Ordering::Acquire) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
}

fn query_glazewm() -> Option<TilingWorkspaceSnapshot> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let out = Command::new("glazewm")
        .args(["query", "workspaces"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let workspaces = parse_glazewm_workspaces_json(&text);
    if workspaces.is_empty() {
        return None;
    }
    Some(TilingWorkspaceSnapshot {
        wm_name: "GlazeWM".to_string(),
        workspaces,
        active: true,
    })
}

fn query_komorebi() -> Option<TilingWorkspaceSnapshot> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let out = Command::new("komorebic")
        .args(["state"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let workspaces = parse_komorebi_state_json(&text);
    if workspaces.is_empty() {
        return None;
    }
    Some(TilingWorkspaceSnapshot {
        wm_name: "Komorebi".to_string(),
        workspaces,
        active: true,
    })
}

/// Zero-dependency parser for GlazeWM `query workspaces` JSON output.
pub fn parse_glazewm_workspaces_json(json: &str) -> Vec<TilingWorkspaceItem> {
    let mut out = Vec::new();
    let mut rest = json;
    while let Some(pos) = rest.find("\"name\"") {
        let slice = &rest[pos..];
        let name = extract_json_str(slice, "\"name\"").unwrap_or_default();
        let window_end = slice.len().min(360);
        let chunk = &slice[..window_end];
        let is_focused = chunk.contains("\"hasFocus\":true") || chunk.contains("\"hasFocus\": true");
        let is_displayed =
            chunk.contains("\"isDisplayed\":true") || chunk.contains("\"isDisplayed\": true");
        if !name.is_empty() && !out.iter().any(|w: &TilingWorkspaceItem| w.id == name) {
            out.push(TilingWorkspaceItem {
                id: name.clone(),
                label: name,
                is_focused,
                has_windows: is_displayed || is_focused,
            });
        }
        rest = &slice[6..];
    }
    out
}

/// Zero-dependency parser for Komorebi `state` JSON workspace list.
pub fn parse_komorebi_state_json(json: &str) -> Vec<TilingWorkspaceItem> {
    let mut out = Vec::new();
    let focused_idx = extract_json_usize(json, "\"focused\"").unwrap_or(0);
    if let Some(ws_pos) = json.find("\"workspaces\"") {
        let slice = &json[ws_pos..];
        let mut idx = 0usize;
        let mut cursor = slice;
        while let Some(pos) = cursor.find("\"name\"") {
            let sub = &cursor[pos..];
            let label = extract_json_str(sub, "\"name\"")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("{}", idx + 1));
            out.push(TilingWorkspaceItem {
                id: idx.to_string(),
                label,
                is_focused: idx == focused_idx,
                has_windows: true,
            });
            idx += 1;
            if idx >= 12 {
                break;
            }
            cursor = &sub[6..];
        }
    }
    out
}

fn extract_json_str(s: &str, key: &str) -> Option<String> {
    let pos = s.find(key)?;
    let after = &s[pos + key.len()..];
    let colon = after.find(':')?;
    let val_start = after[colon + 1..].trim_start();
    if !val_start.starts_with('"') {
        return None;
    }
    let inner = &val_start[1..];
    let end = inner.find('"')?;
    Some(inner[..end].to_string())
}

fn extract_json_usize(s: &str, key: &str) -> Option<usize> {
    let pos = s.find(key)?;
    let after = &s[pos + key.len()..];
    let colon = after.find(':')?;
    let digits: String = after[colon + 1..]
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_glazewm_workspaces_json() {
        let sample = r#"{"data":{"workspaces":[{"name":"1","hasFocus":true,"isDisplayed":true},{"name":"2","hasFocus":false,"isDisplayed":false}]}}"#;
        let ws = parse_glazewm_workspaces_json(sample);
        assert_eq!(ws.len(), 2);
        assert_eq!(ws[0].label, "1");
        assert!(ws[0].is_focused);
        assert_eq!(ws[1].label, "2");
        assert!(!ws[1].is_focused);
    }
}
