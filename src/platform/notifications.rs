use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_int, c_void};
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crossbeam_channel::{Receiver, Sender, bounded};
use tracing::{debug, info, warn};
use windows::Win32::Foundation::{
    CloseHandle, FreeLibrary, HANDLE, HMODULE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
};
use windows::Win32::System::Com::{
    CLSIDFromString, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance,
    CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, REG_DWORD,
    REG_OPTION_NON_VOLATILE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegGetValueW, RegSetValueExW,
};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_LWIN,
};
use windows::Win32::UI::Notifications::INotificationActivationCallback;
use windows::Win32::UI::Shell::PropertiesSystem::{
    GPS_DEFAULT, IPropertyStore, PROPERTYKEY, SHGetPropertyStoreFromParsingName,
};
use windows::Win32::UI::Shell::{
    AO_NONE, ApplicationActivationManager, IApplicationActivationManager, QUNS_BUSY,
    QUNS_PRESENTATION_MODE, SHQueryUserNotificationState, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, HWND_BROADCAST, SW_SHOWNORMAL, SendNotifyMessageW,
    WM_SETTINGCHANGE,
};
use windows::core::{GUID, PCWSTR, s, w};

use crate::ipc::{EventBus, NotificationItem, NotificationSnapshot, ShellEvent};

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const FILETIME_EPOCH_DIFF_100NS: u64 = 116_444_736_000_000_000;

pub enum NotificationCmd {
    RefreshNow,
    Dismiss(i64),
    ClearAll,
    ToggleDnd,
    OpenWindowsCenter,
    Shutdown,
}

/// Zero-polling, event-driven Windows Notification watcher backed by
/// `FindFirstChangeNotificationW` + built-in `winsqlite3.dll` (read-only).
pub struct NotificationService {
    tx: Option<Sender<NotificationCmd>>,
    wake_event: isize,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl NotificationService {
    pub fn start(bus: EventBus) -> Self {
        let (tx, rx) = bounded::<NotificationCmd>(32);
        let stop = Arc::new(AtomicBool::new(false));
        let wake_handle = unsafe { CreateEventW(None, true, false, None).unwrap_or_default() };
        let wake_raw = wake_handle.0 as isize;

        let stop_clone = stop.clone();
        let handle = thread::Builder::new()
            .name("hazeldeck-notifications".to_string())
            .spawn(move || notification_worker_loop(bus, rx, wake_raw, stop_clone))
            .expect("failed to spawn notifications worker");

        Self {
            tx: Some(tx),
            wake_event: wake_raw,
            stop,
            thread: Some(handle),
        }
    }

    pub fn send(&self, cmd: NotificationCmd) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(cmd);
            if self.wake_event != 0 {
                unsafe {
                    let _ = SetEvent(HANDLE(self.wake_event as *mut _));
                }
            }
        }
    }
}

impl Drop for NotificationService {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(NotificationCmd::Shutdown);
        }
        if self.wake_event != 0 {
            unsafe {
                let _ = SetEvent(HANDLE(self.wake_event as *mut _));
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        if self.wake_event != 0 {
            unsafe {
                let _ = CloseHandle(HANDLE(self.wake_event as *mut _));
            }
            self.wake_event = 0;
        }
    }
}

fn wpn_dir_and_db() -> Option<(PathBuf, PathBuf)> {
    let local_app_data = std::env::var_os("LOCALAPPDATA")?;
    let dir = PathBuf::from(local_app_data)
        .join("Microsoft")
        .join("Windows")
        .join("Notifications");
    let db = dir.join("wpndatabase.db");
    Some((dir, db))
}

fn notification_worker_loop(
    bus: EventBus,
    rx: Receiver<NotificationCmd>,
    wake_raw: isize,
    stop: Arc<AtomicBool>,
) {
    let sqlite = WinSqlite::load();
    if sqlite.is_none() {
        warn!("winsqlite3.dll unavailable; notification list will stay empty");
    }

    let paths = wpn_dir_and_db();
    let change_handle: HANDLE = paths
        .as_ref()
        .and_then(|(dir, _)| {
            if !dir.exists() {
                return None;
            }
            let wide: Vec<u16> = dir
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                FindFirstChangeNotificationW(
                    PCWSTR(wide.as_ptr()),
                    false,
                    FILE_NOTIFY_CHANGE_LAST_WRITE
                        | FILE_NOTIFY_CHANGE_SIZE
                        | FILE_NOTIFY_CHANGE_FILE_NAME,
                )
                .ok()
            }
        })
        .unwrap_or(INVALID_HANDLE_VALUE);

    let mut dismissed: HashSet<i64> = HashSet::new();
    let mut history_cache: HashMap<i64, NotificationItem> = HashMap::new();
    let mut do_not_disturb = query_windows_dnd();
    let mut last_snapshot = NotificationSnapshot::default();

    let emit_refresh = |sqlite: Option<&WinSqlite>,
                        db_path: Option<&Path>,
                        dismissed: &mut HashSet<i64>,
                        history_cache: &mut HashMap<i64, NotificationItem>,
                        dnd: bool,
                        last_snapshot: &mut NotificationSnapshot,
                        force: bool| {
        let db_items = match (sqlite, db_path) {
            (Some(sql), Some(p)) if p.exists() => sql.query_toasts(p),
            _ => Vec::new(),
        };

        // Merge newly observed toasts into the in-session history cache so notifications
        // remain reviewable in the Notification Center even after Windows expires transient rows.
        for item in db_items {
            if !dismissed.contains(&item.id) {
                history_cache.insert(item.id, item);
            }
        }
        history_cache.retain(|id, _| !dismissed.contains(id));

        let now_ft = current_filetime();
        let mut items: Vec<NotificationItem> = history_cache
            .values()
            .cloned()
            .map(|mut it| {
                it.time_label = format_relative_filetime(it.arrival_filetime, now_ft);
                it
            })
            .collect();
        items.sort_by(|a, b| b.arrival_filetime.cmp(&a.arrival_filetime).then_with(|| b.id.cmp(&a.id)));
        if items.len() > 60 {
            let keep_ids: HashSet<i64> = items.iter().take(60).map(|i| i.id).collect();
            history_cache.retain(|id, _| keep_ids.contains(id));
            items.truncate(60);
        }

        let snap = NotificationSnapshot {
            unread_count: items.len(),
            items,
            do_not_disturb: dnd,
            available: sqlite.is_some(),
        };
        if force || snap != *last_snapshot {
            *last_snapshot = snap.clone();
            bus.emit(ShellEvent::NotificationsChanged(snap));
        }
    };

    let db_path_ref = paths.as_ref().map(|(_, db)| db.as_path());
    emit_refresh(
        sqlite.as_ref(),
        db_path_ref,
        &mut dismissed,
        &mut history_cache,
        do_not_disturb,
        &mut last_snapshot,
        true,
    );

    let wake_handle = HANDLE(wake_raw as *mut _);
    let mut handles = Vec::with_capacity(2);
    if !wake_handle.is_invalid() {
        handles.push(wake_handle);
    }
    let has_fs_watch = !change_handle.is_invalid();
    if has_fs_watch {
        handles.push(change_handle);
    }

    while !stop.load(Ordering::Relaxed) {
        if handles.is_empty() {
            match rx.recv() {
                Ok(NotificationCmd::Shutdown) | Err(_) => break,
                Ok(cmd) => {
                    if handle_cmd(
                        cmd,
                        sqlite.as_ref(),
                        db_path_ref,
                        &mut dismissed,
                        &mut history_cache,
                        &mut do_not_disturb,
                        &mut last_snapshot,
                        &emit_refresh,
                    ) {
                        break;
                    }
                }
            }
            continue;
        }

        // NTFS defers FindFirstChangeNotificationW metadata updates on permanently-open SQLite WAL files,
        // so wake every 1500ms as a lightweight safety net in addition to instant WinEventHook triggers.
        let wait_res = unsafe { WaitForMultipleObjects(&handles, false, 1500) };
        if stop.load(Ordering::Relaxed) {
            break;
        }

        if wait_res == WAIT_TIMEOUT {
            do_not_disturb = query_windows_dnd();
            emit_refresh(
                sqlite.as_ref(),
                db_path_ref,
                &mut dismissed,
                &mut history_cache,
                do_not_disturb,
                &mut last_snapshot,
                false,
            );
            continue;
        }

        let idx = wait_res.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
        if !wake_handle.is_invalid() && idx == 0 {
            unsafe {
                let _ = ResetEvent(wake_handle);
            }
            let mut should_exit = false;
            while let Ok(cmd) = rx.try_recv() {
                if handle_cmd(
                    cmd,
                    sqlite.as_ref(),
                    db_path_ref,
                    &mut dismissed,
                    &mut history_cache,
                    &mut do_not_disturb,
                    &mut last_snapshot,
                    &emit_refresh,
                ) {
                    should_exit = true;
                    break;
                }
            }
            if should_exit {
                break;
            }
        } else if has_fs_watch && idx == handles.len() - 1 {
            // Brief debounce for burst WAL writes from WpnUserService
            thread::sleep(Duration::from_millis(80));
            emit_refresh(
                sqlite.as_ref(),
                db_path_ref,
                &mut dismissed,
                &mut history_cache,
                do_not_disturb,
                &mut last_snapshot,
                false,
            );
            if unsafe { FindNextChangeNotification(change_handle) }.is_err() {
                debug!("FindNextChangeNotification failed for WPN dir; disabling FS watch");
                handles.pop();
            }
        }
    }

    if has_fs_watch {
        unsafe {
            let _ = FindCloseChangeNotification(change_handle);
        }
    }
}

fn handle_cmd<F>(
    cmd: NotificationCmd,
    sqlite: Option<&WinSqlite>,
    db_path: Option<&Path>,
    dismissed: &mut HashSet<i64>,
    history_cache: &mut HashMap<i64, NotificationItem>,
    do_not_disturb: &mut bool,
    last_snapshot: &mut NotificationSnapshot,
    emit_refresh: &F,
) -> bool
where
    F: Fn(
        Option<&WinSqlite>,
        Option<&Path>,
        &mut HashSet<i64>,
        &mut HashMap<i64, NotificationItem>,
        bool,
        &mut NotificationSnapshot,
        bool,
    ),
{
    match cmd {
        NotificationCmd::Shutdown => return true,
        NotificationCmd::RefreshNow => {
            *do_not_disturb = query_windows_dnd();
            emit_refresh(
                sqlite,
                db_path,
                dismissed,
                history_cache,
                *do_not_disturb,
                last_snapshot,
                false,
            );
        }
        NotificationCmd::Dismiss(id) => {
            dismissed.insert(id);
            history_cache.remove(&id);
            emit_refresh(
                sqlite,
                db_path,
                dismissed,
                history_cache,
                *do_not_disturb,
                last_snapshot,
                false,
            );
        }
        NotificationCmd::ClearAll => {
            for item in &last_snapshot.items {
                dismissed.insert(item.id);
            }
            history_cache.clear();
            emit_refresh(
                sqlite,
                db_path,
                dismissed,
                history_cache,
                *do_not_disturb,
                last_snapshot,
                false,
            );
        }
        NotificationCmd::ToggleDnd => {
            *do_not_disturb = !*do_not_disturb;
            set_windows_dnd(*do_not_disturb);
            emit_refresh(
                sqlite,
                db_path,
                dismissed,
                history_cache,
                *do_not_disturb,
                last_snapshot,
                true,
            );
        }
        NotificationCmd::OpenWindowsCenter => {
            trigger_win_n_shortcut();
        }
    }
    false
}

/// Reads Windows Do Not Disturb / Focus Assist / Presentation state from HKCU + `SHQueryUserNotificationState`.
pub fn query_windows_dnd() -> bool {
    let mut val: u32 = 1;
    let mut size = size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings"),
            w!("NOC_GLOBAL_SETTING_TOASTS_ENABLED"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
        .is_ok()
    };
    if ok && val == 0 {
        return true;
    }
    // Also honor Windows Focus Assist / Presentation Mode via SHQueryUserNotificationState.
    if let Ok(quns) = unsafe { SHQueryUserNotificationState() } {
        if quns == QUNS_BUSY || quns == QUNS_PRESENTATION_MODE {
            return true;
        }
    }
    false
}

/// Writes Windows global toast mute setting (`NOC_GLOBAL_SETTING_TOASTS_ENABLED`)
/// and notifies Windows shell components of the change.
pub fn set_windows_dnd(dnd_on: bool) {
    let mut hkey = HKEY::default();
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings"),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if rc.is_ok() {
        let enabled_val: u32 = if dnd_on { 0 } else { 1 };
        let bytes = enabled_val.to_le_bytes();
        unsafe {
            let _ = RegSetValueExW(
                hkey,
                w!("NOC_GLOBAL_SETTING_TOASTS_ENABLED"),
                0,
                REG_DWORD,
                Some(&bytes),
            );
            let _ = RegCloseKey(hkey);
            let _ = SendNotifyMessageW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                windows::Win32::Foundation::WPARAM(0),
                windows::Win32::Foundation::LPARAM(0),
            );
        }
    }
}

/// Sends `Win+N` to open the native Windows 11 Notification Center.
pub fn trigger_win_n_shortcut() {
    let key_n = VIRTUAL_KEY(0x4E);
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key_n,
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: key_n,
                    dwFlags: KEYBD_EVENT_FLAGS(KEYEVENTF_KEYUP.0),
                    ..Default::default()
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_LWIN,
                    dwFlags: KEYBD_EVENT_FLAGS(KEYEVENTF_KEYUP.0),
                    ..Default::default()
                },
            },
        },
    ];
    unsafe {
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

type SqliteOpenV2 = unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int;
type SqliteClose = unsafe extern "C" fn(*mut c_void) -> c_int;
type SqliteBusyTimeout = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type SqlitePrepareV2 =
    unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int;
type SqliteStep = unsafe extern "C" fn(*mut c_void) -> c_int;
type SqliteColumnInt64 = unsafe extern "C" fn(*mut c_void, c_int) -> i64;
type SqliteColumnBlob = unsafe extern "C" fn(*mut c_void, c_int) -> *const u8;
type SqliteColumnBytes = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
type SqliteFinalize = unsafe extern "C" fn(*mut c_void) -> c_int;

struct WinSqlite {
    module: HMODULE,
    open_v2: SqliteOpenV2,
    close: SqliteClose,
    busy_timeout: SqliteBusyTimeout,
    prepare_v2: SqlitePrepareV2,
    step: SqliteStep,
    column_int64: SqliteColumnInt64,
    column_blob: SqliteColumnBlob,
    column_bytes: SqliteColumnBytes,
    finalize: SqliteFinalize,
}

impl WinSqlite {
    fn load() -> Option<Self> {
        unsafe {
            let module = LoadLibraryW(w!("winsqlite3.dll")).ok()?;
            let open_v2: SqliteOpenV2 = std::mem::transmute(GetProcAddress(module, s!("sqlite3_open_v2"))?);
            let close: SqliteClose = std::mem::transmute(GetProcAddress(module, s!("sqlite3_close"))?);
            let busy_timeout: SqliteBusyTimeout =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_busy_timeout"))?);
            let prepare_v2: SqlitePrepareV2 =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_prepare_v2"))?);
            let step: SqliteStep = std::mem::transmute(GetProcAddress(module, s!("sqlite3_step"))?);
            let column_int64: SqliteColumnInt64 =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_column_int64"))?);
            let column_blob: SqliteColumnBlob =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_column_blob"))?);
            let column_bytes: SqliteColumnBytes =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_column_bytes"))?);
            let finalize: SqliteFinalize =
                std::mem::transmute(GetProcAddress(module, s!("sqlite3_finalize"))?);

            Some(Self {
                module,
                open_v2,
                close,
                busy_timeout,
                prepare_v2,
                step,
                column_int64,
                column_blob,
                column_bytes,
                finalize,
            })
        }
    }

    fn query_toasts(&self, db_path: &Path) -> Vec<NotificationItem> {
        let Ok(path_c) = CString::new(db_path.to_string_lossy().as_bytes()) else {
            return Vec::new();
        };
        let mut db: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (self.open_v2)(path_c.as_ptr(), &mut db, SQLITE_OPEN_READONLY, std::ptr::null()) };
        if rc != SQLITE_OK || db.is_null() {
            if !db.is_null() {
                unsafe {
                    (self.close)(db);
                }
            }
            return Vec::new();
        }

        unsafe {
            (self.busy_timeout)(db, 150);
        }

        let sql = CString::new(
            "SELECT n.Id, COALESCE(h.PrimaryId, ''), n.Payload, n.ArrivalTime, COALESCE(n.ExpiryTime, 0) \
             FROM Notification n \
             LEFT JOIN NotificationHandler h ON n.HandlerId = h.RecordId \
             WHERE LOWER(COALESCE(n.Type, '')) = 'toast' \
             ORDER BY n.ArrivalTime DESC \
             LIMIT 40",
        )
        .unwrap();

        let mut stmt: *mut c_void = std::ptr::null_mut();
        let prep_rc = unsafe {
            (self.prepare_v2)(db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut())
        };

        let mut out = Vec::new();
        if prep_rc == SQLITE_OK && !stmt.is_null() {
            let now_ft = current_filetime();
            loop {
                let step_rc = unsafe { (self.step)(stmt) };
                if step_rc != SQLITE_ROW {
                    break;
                }
                let id = unsafe { (self.column_int64)(stmt, 0) };
                let primary_id = self.col_string(stmt, 1);
                let payload_xml = self.col_string(stmt, 2);
                let arrival_ft = unsafe { (self.column_int64)(stmt, 3) } as u64;
                let expiry_ft = unsafe { (self.column_int64)(stmt, 4) } as u64;

                if expiry_ft != 0 && now_ft > expiry_ft {
                    continue;
                }

                let (title, body) = parse_toast_xml(&payload_xml);
                if title.is_empty() && body.is_empty() {
                    continue;
                }
                let app_name = friendly_app_name(&primary_id);
                let time_label = format_relative_filetime(arrival_ft, now_ft);
                let (launch_args, activation_type) = extract_toast_launch_info(&payload_xml);

                out.push(NotificationItem {
                    id,
                    primary_id,
                    app_name,
                    title,
                    body,
                    time_label,
                    arrival_filetime: arrival_ft,
                    launch_args,
                    activation_type,
                });
            }
            unsafe {
                (self.finalize)(stmt);
            }
        }

        unsafe {
            (self.close)(db);
        }
        out
    }

    fn col_string(&self, stmt: *mut c_void, idx: c_int) -> String {
        unsafe {
            let len = (self.column_bytes)(stmt, idx);
            if len <= 0 {
                return String::new();
            }
            let ptr = (self.column_blob)(stmt, idx);
            if ptr.is_null() {
                return String::new();
            }
            let slice = std::slice::from_raw_parts(ptr, len as usize);
            String::from_utf8_lossy(slice).into_owned()
        }
    }
}

impl Drop for WinSqlite {
    fn drop(&mut self) {
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

pub fn current_filetime() -> u64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.saturating_mul(10_000_000)
        .saturating_add(FILETIME_EPOCH_DIFF_100NS)
}

/// Extracts `(launch_args, activation_type)` strictly from the opening `<toast ...>` tag.
pub fn extract_toast_launch_info(xml: &str) -> (Option<String>, Option<String>) {
    let Some(toast_idx) = xml.find("<toast") else {
        return (None, None);
    };
    let after_toast = &xml[toast_idx + 6..];
    let Some(gt_idx) = after_toast.find('>') else {
        return (None, None);
    };
    let tag = &after_toast[..gt_idx];

    let launch_args = extract_xml_attr(tag, "launch").filter(|s| !s.is_empty());
    let activation_type = extract_xml_attr(tag, "activationType").filter(|s| !s.is_empty());
    (launch_args, activation_type)
}

fn extract_xml_attr(tag: &str, attr_name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let needle = format!("{attr_name}=");
    let mut search_start = 0usize;
    while let Some(rel) = tag[search_start..].find(&needle) {
        let idx = search_start + rel;
        // Ensure attribute name is preceded by whitespace (not part of another attribute name)
        if idx == 0 || bytes[idx - 1].is_ascii_whitespace() {
            let after = &tag[idx + needle.len()..];
            let quote = after.chars().next()?;
            if quote == '"' || quote == '\'' {
                let inner = &after[1..];
                let end = inner.find(quote)?;
                let decoded = unescape_xml(&inner[..end]);
                return Some(decoded.trim().to_string());
            }
        }
        search_start = idx + needle.len();
    }
    None
}

/// Returns `true` if `launch` should be activated as a Windows protocol URI (`ShellExecuteW`).
pub fn is_protocol_uri(launch: &str, activation_type: Option<&str>) -> bool {
    let trimmed = launch.trim();
    if trimmed.is_empty() {
        return false;
    }
    if activation_type
        .map(|t| t.eq_ignore_ascii_case("protocol"))
        .unwrap_or(false)
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ms-settings:")
    {
        return true;
    }
    if let Some(colon) = trimmed.find("://") {
        if (2..=24).contains(&colon) {
            let scheme = &trimmed[..colon];
            let mut chars = scheme.chars();
            if let Some(first) = chars.next() {
                if first.is_ascii_alphabetic()
                    && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
                {
                    return true;
                }
            }
        }
    }
    false
}

/// Activates a Windows toast notification through the same native mechanisms as Windows
/// Action Center so apps (Telegram, WhatsApp, Discord, Slack, Teams, browsers, UWP/Store apps)
/// navigate straight into the specific conversation/channel/tab:
/// 1. Protocol URI (`activationType="protocol"` or URI scheme in `launch="..."`)
/// 2. Win32 COM `INotificationActivationCallback::Activate` (via `CustomActivator` / Start Menu `.lnk` `ToastActivatorCLSID`)
/// 3. UWP / MSIX `IApplicationActivationManager::ActivateApplication` (with `launch="..."` args)
///
/// Returns `true` if native activation succeeded; `false` if the caller should fall back to
/// focusing/launching the app window.
pub fn activate_toast_native(
    primary_id: &str,
    launch_args: Option<&str>,
    activation_type: Option<&str>,
) -> bool {
    let trimmed_pid = primary_id.trim();
    let args_str = launch_args.map(str::trim).unwrap_or("");

    unsafe {
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }

    // 1. Protocol URI activation (e.g. https://, tg://, slack://, discord://, mailto:)
    if !args_str.is_empty() && is_protocol_uri(args_str, activation_type) {
        let wide_uri = to_wide_z(args_str);
        let res = unsafe {
            ShellExecuteW(
                None,
                w!("open"),
                PCWSTR(wide_uri.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        if (res.0 as isize) > 32 {
            info!(uri = %args_str, "activated toast notification via protocol URI");
            return true;
        }
    }

    if trimmed_pid.is_empty() {
        return false;
    }

    let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let need_uninit = com_hr.is_ok();

    let mut activated = false;

    // 2. Win32 COM INotificationActivationCallback (Telegram Desktop, Chrome, Edge, Slack, Electron, etc.)
    if let Some(clsid) = find_toast_activator_clsid(trimmed_pid) {
        let aumid_w = to_wide_z(trimmed_pid);
        let args_w = to_wide_z(args_str);
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            match CoCreateInstance::<_, INotificationActivationCallback>(
                &clsid,
                None,
                CLSCTX_LOCAL_SERVER,
            ) {
                Ok(cb) => match cb.Activate(
                    PCWSTR(aumid_w.as_ptr()),
                    PCWSTR(args_w.as_ptr()),
                    &[],
                ) {
                    Ok(()) => {
                        info!(
                            primary_id = %trimmed_pid,
                            has_args = !args_str.is_empty(),
                            "activated toast via INotificationActivationCallback"
                        );
                        activated = true;
                    }
                    Err(err) => {
                        debug!(
                            primary_id = %trimmed_pid,
                            error = %err,
                            "INotificationActivationCallback::Activate failed"
                        );
                    }
                },
                Err(err) => {
                    debug!(
                        primary_id = %trimmed_pid,
                        error = %err,
                        "CoCreateInstance(INotificationActivationCallback) failed"
                    );
                }
            }
        }
    }

    // 3. UWP / MSIX / Store Packaged Apps via IApplicationActivationManager::ActivateApplication
    if !activated && trimmed_pid.contains('!') {
        let aumid_w = to_wide_z(trimmed_pid);
        let args_w = to_wide_z(args_str);
        unsafe {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            match CoCreateInstance::<_, IApplicationActivationManager>(
                &ApplicationActivationManager,
                None,
                CLSCTX_LOCAL_SERVER,
            ) {
                Ok(aam) => match aam.ActivateApplication(
                    PCWSTR(aumid_w.as_ptr()),
                    PCWSTR(args_w.as_ptr()),
                    AO_NONE,
                ) {
                    Ok(pid) => {
                        info!(
                            primary_id = %trimmed_pid,
                            pid,
                            has_args = !args_str.is_empty(),
                            "activated packaged app toast via IApplicationActivationManager"
                        );
                        activated = true;
                    }
                    Err(err) => {
                        debug!(
                            primary_id = %trimmed_pid,
                            error = %err,
                            "IApplicationActivationManager::ActivateApplication failed"
                        );
                    }
                },
                Err(err) => {
                    debug!(
                        primary_id = %trimmed_pid,
                        error = %err,
                        "CoCreateInstance(ApplicationActivationManager) failed"
                    );
                }
            }
        }
    }

    if need_uninit {
        unsafe {
            CoUninitialize();
        }
    }

    activated
}

fn to_wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn activator_clsid_cache() -> &'static Mutex<HashMap<String, GUID>> {
    static CACHE: OnceLock<Mutex<HashMap<String, GUID>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn find_toast_activator_clsid(primary_id: &str) -> Option<GUID> {
    let key = primary_id.to_ascii_lowercase();
    if let Ok(guard) = activator_clsid_cache().lock() {
        if let Some(&guid) = guard.get(&key) {
            return Some(guid);
        }
    }

    // 1. Registry HKCU & HKLM \SOFTWARE\Classes\AppUserModelId\<primary_id> -> CustomActivator
    //    (try both raw primary_id and slash-normalized variant used by Windows)
    let slash_variant = primary_id.replace('\\', "/");
    let candidates: Vec<&str> = if slash_variant != primary_id {
        vec![primary_id, slash_variant.as_str()]
    } else {
        vec![primary_id]
    };

    for root in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE] {
        for cand in &candidates {
            if let Some(guid) = read_custom_activator_from_reg(root, cand) {
                if let Ok(mut guard) = activator_clsid_cache().lock() {
                    guard.insert(key, guid);
                }
                return Some(guid);
            }
        }
    }

    // 2. Start Menu .lnk shortcuts: match PKEY_AppUserModel_ID -> read PKEY_AppUserModel_ToastActivatorCLSID
    if let Some(guid) = find_toast_activator_in_start_menu(primary_id) {
        if let Ok(mut guard) = activator_clsid_cache().lock() {
            guard.insert(key, guid);
        }
        return Some(guid);
    }

    None
}

fn read_custom_activator_from_reg(root: HKEY, primary_id: &str) -> Option<GUID> {
    let subkey = format!("SOFTWARE\\Classes\\AppUserModelId\\{primary_id}");
    let subkey_w = to_wide_z(&subkey);
    let mut buf = [0u16; 128];
    let mut bytes = (buf.len() * size_of::<u16>()) as u32;
    let ok = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            w!("CustomActivator"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
        .is_ok()
    };
    if !ok || bytes < 4 {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1);
    let clsid_str = String::from_utf16_lossy(&buf[..len]);
    parse_clsid_string(&clsid_str)
}

fn parse_clsid_string(raw: &str) -> Option<GUID> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let braced = if trimmed.starts_with('{') && trimmed.ends_with('}') {
        trimmed.to_string()
    } else {
        format!("{{{trimmed}}}")
    };
    let wide = to_wide_z(&braced);
    unsafe { CLSIDFromString(PCWSTR(wide.as_ptr())).ok() }
}

const PKEY_APP_USER_MODEL_ID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 5,
};

const PKEY_APP_USER_MODEL_TOAST_ACTIVATOR_CLSID: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3),
    pid: 26,
};

fn find_toast_activator_in_start_menu(primary_id: &str) -> Option<GUID> {
    let target_norm = primary_id.replace('\\', "/").to_ascii_lowercase();
    let mut roots = Vec::new();
    if let Some(appdata) = std::env::var_os("APPDATA") {
        roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
        roots.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    for root in roots {
        if let Some(guid) = scan_lnk_dir_for_activator(&root, &target_norm, 0) {
            return Some(guid);
        }
    }
    None
}

fn scan_lnk_dir_for_activator(dir: &Path, target_norm: &str, depth: usize) -> Option<GUID> {
    if depth > 4 || !dir.is_dir() {
        return None;
    }
    let entries = std::fs::read_dir(dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(g) = scan_lnk_dir_for_activator(&path, target_norm, depth + 1) {
                return Some(g);
            }
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lnk"))
            .unwrap_or(false)
        {
            if let Some(g) = read_lnk_toast_activator(&path, target_norm) {
                return Some(g);
            }
        }
    }
    None
}

fn read_lnk_toast_activator(lnk_path: &Path, target_norm: &str) -> Option<GUID> {
    let path_w: Vec<u16> = lnk_path
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(PCWSTR(path_w.as_ptr()), None, GPS_DEFAULT).ok()?;
        let id_prop = store.GetValue(&PKEY_APP_USER_MODEL_ID).ok()?;
        let aumid = id_prop.to_string();
        if aumid.trim().replace('\\', "/").to_ascii_lowercase() != target_norm {
            return None;
        }

        let clsid_prop = store
            .GetValue(&PKEY_APP_USER_MODEL_TOAST_ACTIVATOR_CLSID)
            .ok()?;
        let guid = parse_clsid_string(&clsid_prop.to_string())?;
        if guid != GUID::zeroed() {
            Some(guid)
        } else {
            None
        }
    }
}

/// Extracts `(title, body)` from a Windows Toast XML payload by collecting `<text>` nodes.
pub fn parse_toast_xml(xml: &str) -> (String, String) {
    let mut texts: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<text") {
        let after_tag = &rest[start + 5..];
        let Some(gt_rel) = after_tag.find('>') else {
            break;
        };
        let tag_head = &after_tag[..gt_rel];
        let content_start = &after_tag[gt_rel + 1..];
        // Self-closing `<text .../>`
        if tag_head.trim_end().ends_with('/') {
            rest = content_start;
            continue;
        }
        let Some(end_rel) = content_start.find("</text>") else {
            break;
        };
        let raw_text = content_start[..end_rel].trim();
        if !raw_text.is_empty() {
            let decoded = unescape_xml(raw_text);
            let cleaned = decoded.trim().to_string();
            if !cleaned.is_empty() {
                texts.push(cleaned);
            }
        }
        rest = &content_start[end_rel + 7..];
    }

    match texts.len() {
        0 => (String::new(), String::new()),
        1 => (texts.remove(0), String::new()),
        _ => {
            let title = texts.remove(0);
            let body = texts.join(" · ");
            (title, body)
        }
    }
}

fn unescape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.char_indices().peekable();
    while let Some((i, ch)) = chars.next() {
        if ch == '&' {
            if let Some(semi) = input[i..].find(';') {
                let entity = &input[i + 1..i + semi];
                let decoded = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                        u32::from_str_radix(&entity[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                    }
                    _ if entity.starts_with('#') => entity[1..]
                        .parse::<u32>()
                        .ok()
                        .and_then(char::from_u32),
                    _ => None,
                };
                if let Some(c) = decoded {
                    out.push(c);
                    let target_end = i + semi;
                    while let Some(&(next_i, _)) = chars.peek() {
                        chars.next();
                        if next_i >= target_end {
                            break;
                        }
                    }
                    continue;
                }
            }
        }
        out.push(ch);
    }
    out
}

/// Converts a Windows `NotificationHandler.PrimaryId` (AUMID, package family, or exe path)
/// into a clean display name.
pub fn friendly_app_name(primary_id: &str) -> String {
    let trimmed = primary_id.trim();
    if trimmed.is_empty() {
        return "System".to_string();
    }

    // Handle paths like `C:\...\app.exe` or `{GUID}\...\app.exe`
    if trimmed.contains('\\') || trimmed.contains('/') {
        let leaf = trimmed
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(trimmed);
        let stem = leaf
            .strip_suffix(".exe")
            .or_else(|| leaf.strip_suffix(".EXE"))
            .unwrap_or(leaf);
        return format_friendly_segment(stem);
    }

    // Handle UWP AUMIDs like `Microsoft.Windows.ShellExperienceHost_cw5n1h2txyewy!App`
    // and Electron/reverse-DNS IDs like `ai.opencode.desktop`, `Mattermost.Desktop`, `com.squirrel.Discord.Discord`.
    let before_bang = trimmed.split('!').next().unwrap_or(trimmed);
    let before_pkg = before_bang.split('_').next().unwrap_or(before_bang);
    const GENERIC_SEGMENTS: &[&str] = &[
        "app", "desktop", "client", "windows", "win32", "win", "exe", "electron",
        "prod", "beta", "stable", "release", "main", "ui", "gui", "com", "org", "net", "io", "ai",
    ];
    let segment = before_pkg
        .rsplit('.')
        .find(|s| {
            !s.is_empty()
                && !GENERIC_SEGMENTS
                    .iter()
                    .any(|g| s.eq_ignore_ascii_case(g))
        })
        .unwrap_or(before_pkg);
    format_friendly_segment(segment)
}

fn format_friendly_segment(raw: &str) -> String {
    let stripped = if raw.len() > 7 && raw.ends_with("Desktop") {
        &raw[..raw.len() - 7]
    } else if raw.len() > 3 && raw.ends_with("Win") {
        &raw[..raw.len() - 3]
    } else if raw.len() > 3 && raw.ends_with("UWP") {
        &raw[..raw.len() - 3]
    } else {
        raw
    };

    let known = match stripped.to_ascii_lowercase().as_str() {
        "applemusic" => Some("Apple Music"),
        "appletv" => Some("Apple TV"),
        "appledevices" => Some("Apple Devices"),
        "spotify" | "spotifyab" | "spotifymusic" => Some("Spotify"),
        "youtubemusic" => Some("YouTube Music"),
        "youtube" => Some("YouTube"),
        "zunemusic" | "zunevideo" => Some("Media Player"),
        "msedge" => Some("Edge"),
        "vlc" => Some("VLC"),
        "whatsapp" => Some("WhatsApp"),
        "foobar2000" => Some("foobar2000"),
        _ => None,
    };
    if let Some(name) = known {
        return name.to_string();
    }

    split_camel_case(&title_case_first(stripped))
}

fn split_camel_case(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= 1 {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 4);
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 && c.is_uppercase() {
            let prev = chars[i - 1];
            let next_is_lower = chars.get(i + 1).map(|n| n.is_lowercase()).unwrap_or(false);
            if prev.is_lowercase() || (prev.is_uppercase() && next_is_lower) {
                out.push(' ');
            }
        }
        out.push(c);
    }
    out
}

fn title_case_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "System".to_string(),
    }
}

/// Formats a Windows FILETIME timestamp as a compact relative time label.
pub fn format_relative_filetime(arrival_ft: u64, now_ft: u64) -> String {
    if arrival_ft == 0 || now_ft <= arrival_ft {
        return "Now".to_string();
    }
    let diff_secs = (now_ft - arrival_ft) / 10_000_000;
    if diff_secs < 60 {
        "Now".to_string()
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else {
        format!("{}d ago", diff_secs / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toast_xml_and_entities() {
        let xml = r#"<toast launch="https://example.com/a&amp;b" activationType="protocol"><visual><binding template="ToastGeneric"><text id="1">Build &amp; Test</text><text id="2">All 12 tests passed &lt;ok&gt;</text></binding></visual></toast>"#;
        let (title, body) = parse_toast_xml(xml);
        assert_eq!(title, "Build & Test");
        assert_eq!(body, "All 12 tests passed <ok>");
        let (launch, act) = extract_toast_launch_info(xml);
        assert_eq!(launch.as_deref(), Some("https://example.com/a&b"));
        assert_eq!(act.as_deref(), Some("protocol"));
        assert!(is_protocol_uri("https://example.com/a&b", act.as_deref()));

        // Telegram / messaging app toast with structured launch args (not a URL)
        let tg_xml = r#"<toast launch="action=show&amp;peer=123456&amp;msg=789"><visual><binding template="ToastGeneric"><text>Alice</text><text>Hey! launch="fake"</text></binding></visual></toast>"#;
        let (tg_launch, tg_act) = extract_toast_launch_info(tg_xml);
        assert_eq!(tg_launch.as_deref(), Some("action=show&peer=123456&msg=789"));
        assert_eq!(tg_act, None);
        assert!(!is_protocol_uri("action=show&peer=123456&msg=789", None));
        assert!(is_protocol_uri("tg://resolve?domain=test", None));
        assert!(!is_protocol_uri(r"C:\Program Files\App\app.exe", None));
    }

    #[test]
    fn formats_friendly_app_names() {
        assert_eq!(
            friendly_app_name("Microsoft.Windows.Explorer_cw5n1h2txyewy!App"),
            "Explorer"
        );
        assert_eq!(friendly_app_name("com.squirrel.Discord.Discord"), "Discord");
        assert_eq!(friendly_app_name("ai.opencode.desktop"), "Opencode");
        assert_eq!(friendly_app_name("Mattermost.Desktop"), "Mattermost");
        assert_eq!(friendly_app_name("Telegram.TelegramDesktop"), "Telegram");
        assert_eq!(
            friendly_app_name(r"C:\Program Files\Mozilla Firefox\firefox.exe"),
            "Firefox"
        );
        assert_eq!(friendly_app_name(""), "System");
    }

    #[test]
    fn formats_relative_filetime_labels() {
        let now = 133_800_000_000_000_000u64;
        assert_eq!(format_relative_filetime(now - 20 * 10_000_000, now), "Now");
        assert_eq!(
            format_relative_filetime(now - 300 * 10_000_000, now),
            "5m ago"
        );
        assert_eq!(
            format_relative_filetime(now - 7200 * 10_000_000, now),
            "2h ago"
        );
        assert_eq!(
            format_relative_filetime(now - 172_800 * 10_000_000, now),
            "2d ago"
        );
    }
}
