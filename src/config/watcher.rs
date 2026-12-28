use std::ffi::OsStr;
use std::fs;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use tracing::{debug, warn};
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::ipc::{EventBus, ShellEvent};

use super::loader::load_from_path;

/// Lightweight Win32 directory-change watcher for hot-reloading `config.toml`.
pub struct ConfigWatcher {
    stop_event: usize,
    thread: Option<JoinHandle<()>>,
}

impl ConfigWatcher {
    pub fn start(config_path: PathBuf, bus: EventBus) -> windows::core::Result<Self> {
        let stop_event = unsafe { CreateEventW(None, true, false, PCWSTR::null())? };
        let stop_raw = stop_event.0 as usize;

        let handle = thread::Builder::new()
            .name("hazeldeck-cfg-watch".to_string())
            .spawn(move || {
                watch_loop(config_path, bus, HANDLE(stop_raw as *mut _));
            })
            .expect("failed to spawn config watcher thread");

        Ok(Self {
            stop_event: stop_raw,
            thread: Some(handle),
        })
    }
}

impl Drop for ConfigWatcher {
    fn drop(&mut self) {
        let stop = HANDLE(self.stop_event as *mut _);
        unsafe {
            let _ = SetEvent(stop);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        unsafe {
            let _ = CloseHandle(stop);
        }
    }
}

fn watch_loop(config_path: PathBuf, bus: EventBus, stop_event: HANDLE) {
    let Some(dir) = config_path.parent() else {
        return;
    };

    let dir_w: Vec<u16> = OsStr::new(dir)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let change_handle = unsafe {
        match FindFirstChangeNotificationW(
            PCWSTR(dir_w.as_ptr()),
            false,
            FILE_NOTIFY_CHANGE_LAST_WRITE
                | FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_SIZE,
        ) {
            Ok(h) => h,
            Err(e) => {
                warn!(error = %e, "FindFirstChangeNotificationW failed; config hot-reload disabled");
                return;
            }
        }
    };

    let mut last_modified = file_mtime(&config_path);
    let handles = [stop_event, change_handle];

    loop {
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            break;
        }
        if wait.0 == WAIT_OBJECT_0.0 + 1 {
            // Debounce rapid editor save/rename bursts.
            thread::sleep(Duration::from_millis(150));

            let current_mtime = file_mtime(&config_path);
            if current_mtime.is_some() && current_mtime != last_modified {
                last_modified = current_mtime;
                match load_from_path(&config_path) {
                    Ok(cfg) => {
                        debug!("reloaded config.toml");
                        bus.emit(ShellEvent::ConfigReloaded(Box::new(cfg)));
                    }
                    Err(err) => {
                        warn!(error = %err, "ignoring invalid config.toml edit; keeping last valid config");
                    }
                }
            }

            if unsafe { FindNextChangeNotification(change_handle) }.is_err() {
                break;
            }
        } else {
            break;
        }
    }

    unsafe {
        let _ = FindCloseChangeNotification(change_handle);
    }
}

fn file_mtime(path: &PathBuf) -> Option<SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}
