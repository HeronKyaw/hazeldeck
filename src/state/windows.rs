use std::collections::HashMap;
use std::path::Path;

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::IsIconic;

use crate::platform::win_events::{get_window_pid, get_window_title, query_process_image_path};

#[derive(Debug, Clone)]
pub struct WindowEntry {
    pub hwnd: isize,
    #[allow(dead_code)]
    pub pid: u32,
    pub app_key: String,
    pub exe_path: String,
    pub title: String,
    pub minimized: bool,
}

/// Tracks live top-level windows and caches PID -> executable path lookups.
pub struct WindowRegistry {
    entries: HashMap<isize, WindowEntry>,
    pid_cache: HashMap<u32, (String, String)>,
}

impl WindowRegistry {
    pub fn new() -> Self {
        Self {
            entries: HashMap::new(),
            pid_cache: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&isize, &WindowEntry)> {
        self.entries.iter()
    }

    pub fn get_mut(&mut self, hwnd: isize) -> Option<&mut WindowEntry> {
        self.entries.get_mut(&hwnd)
    }

    pub fn get_title(&self, hwnd: isize) -> Option<String> {
        self.entries.get(&hwnd).map(|e| e.title.clone())
    }

    pub fn get_exe_path(&self, hwnd: isize) -> Option<String> {
        self.entries.get(&hwnd).map(|e| e.exe_path.clone())
    }

    pub fn upsert(&mut self, raw_hwnd: isize) -> Option<WindowEntry> {
        let hwnd = HWND(raw_hwnd as *mut _);
        let pid = get_window_pid(hwnd);
        if pid == 0 {
            return None;
        }

        let (exe_path, app_key) = if let Some(cached) = self.pid_cache.get(&pid) {
            cached.clone()
        } else {
            let exe = query_process_image_path(pid).unwrap_or_default();
            let key = derive_app_key(&exe, pid);
            if self.pid_cache.len() > 512 {
                self.pid_cache.clear();
            }
            self.pid_cache.insert(pid, (exe.clone(), key.clone()));
            (exe, key)
        };

        let title = get_window_title(hwnd);
        let minimized = unsafe { IsIconic(hwnd).as_bool() };

        let entry = WindowEntry {
            hwnd: raw_hwnd,
            pid,
            app_key,
            exe_path,
            title,
            minimized,
        };
        self.entries.insert(raw_hwnd, entry.clone());
        Some(entry)
    }

    pub fn remove(&mut self, raw_hwnd: isize) -> Option<WindowEntry> {
        self.entries.remove(&raw_hwnd)
    }
}

fn derive_app_key(exe_path: &str, pid: u32) -> String {
    if exe_path.is_empty() {
        return format!("pid:{pid}");
    }
    Path::new(exe_path)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| exe_path.to_ascii_lowercase())
}
