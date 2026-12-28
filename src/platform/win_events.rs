use std::cell::RefCell;
use std::mem::size_of;

use tracing::{info, warn};
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentProcessId, GetCurrentThreadId, OpenProcess, PROCESS_NAME_FORMAT,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE, QueryFullProcessImageNameW,
    TerminateProcess,
};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, SendInput,
    VK_MENU,
};
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, BringWindowToTop, EVENT_OBJECT_CREATE,
    EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_SHOW,
    EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART,
    EVENT_SYSTEM_MOVESIZEEND, EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GWL_STYLE, GetAncestor,
    GetClassNameW, GetForegroundWindow, GetWindow, GetWindowLongW, GetWindowRect,
    GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    OBJID_WINDOW, SW_MINIMIZE, SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow,
    SwitchToThisWindow, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS, WS_CHILD, WS_EX_APPWINDOW,
    WS_EX_TOOLWINDOW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::core::{PCWSTR, PWSTR, w};

use crate::ipc::{EventBus, ShellEvent, UiAction, WindowEvent};

thread_local! {
    static HOOK_BUS: RefCell<Option<EventBus>> = const { RefCell::new(None) };
}

/// Manages Win32 `SetWinEventHook` subscriptions for zero-polling window tracking.
pub struct WinEventTracker {
    hooks: Vec<HWINEVENTHOOK>,
}

impl WinEventTracker {
    pub fn install(bus: EventBus) -> Self {
        HOOK_BUS.with(|cell| {
            *cell.borrow_mut() = Some(bus);
        });

        let ranges = [
            (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
            (EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MOVESIZEEND),
            (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
            (EVENT_OBJECT_CREATE, EVENT_OBJECT_HIDE),
            (EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE),
        ];

        let mut hooks = Vec::with_capacity(ranges.len());
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;

        for (min_ev, max_ev) in ranges {
            let h = unsafe {
                SetWinEventHook(min_ev, max_ev, None, Some(win_event_proc), 0, 0, flags)
            };
            if !h.is_invalid() {
                hooks.push(h);
            } else {
                warn!(min_ev, max_ev, "SetWinEventHook returned invalid handle");
            }
        }

        info!(hook_count = hooks.len(), "installed WinEventHook window tracker");
        Self { hooks }
    }
}

impl Drop for WinEventTracker {
    fn drop(&mut self) {
        for h in self.hooks.drain(..) {
            unsafe {
                let _ = UnhookWinEvent(h);
            }
        }
        HOOK_BUS.with(|cell| {
            let _ = cell.borrow_mut().take();
        });
    }
}

unsafe extern "system" fn win_event_proc(
    _hook: HWINEVENTHOOK,
    event: u32,
    hwnd: HWND,
    id_object: i32,
    id_child: i32,
    _id_event_thread: u32,
    _event_time: u32,
) {
    if id_object != OBJID_WINDOW.0 || id_child != 0 || hwnd.0.is_null() {
        return;
    }

    // 1) Keep stock Windows taskbars hidden if Explorer attempts to re-show them while cutover is active.
    // 2) Instantly trigger HazelDeck notification refresh when Windows shows a "New notification" toast
    //    (because NTFS defers FindFirstChangeNotificationW on open SQLite WAL files), and suppress the
    //    native Windows popup when HazelDeck banner mode is active.
    if event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_CREATE || event == EVENT_OBJECT_NAMECHANGE {
        let mut cls_buf = [0u16; 64];
        let cls_len = unsafe { GetClassNameW(hwnd, &mut cls_buf) };
        if cls_len > 0 {
            let cls = String::from_utf16_lossy(&cls_buf[..cls_len as usize]);
            if event == EVENT_OBJECT_SHOW
                && crate::platform::taskbar::is_taskbar_hidden()
                && (cls == "Shell_TrayWnd" || cls == "Shell_SecondaryTrayWnd")
            {
                crate::platform::taskbar::rehide_if_needed(hwnd);
                return;
            }
            // Event-driven suppression of Windows 10/11 native Volume/Brightness OSD (zero blinking)
            if (event == EVENT_OBJECT_SHOW || event == EVENT_OBJECT_CREATE)
                && crate::ui::hud::should_suppress_windows_osd()
            {
                let is_xaml_osd = cls == "XamlExplorerHostIslandWindow" && {
                    let ex = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 };
                    (ex & windows::Win32::UI::WindowsAndMessaging::WS_EX_NOACTIVATE.0) != 0
                };
                let is_legacy_osd = cls == "NativeHWNDHost"
                    && unsafe {
                        windows::Win32::UI::WindowsAndMessaging::FindWindowExW(
                            hwnd,
                            HWND::default(),
                            w!("DirectUIHWND"),
                            None,
                        )
                        .map(|c| !c.0.is_null())
                        .unwrap_or(false)
                    };
                if is_xaml_osd || is_legacy_osd {
                    unsafe {
                        use windows::Win32::UI::WindowsAndMessaging::{
                            SW_HIDE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                            SetWindowPos, ShowWindowAsync,
                        };
                        let _ = ShowWindowAsync(hwnd, SW_HIDE);
                        let _ = SetWindowPos(
                            hwnd,
                            HWND::default(),
                            -32000,
                            -32000,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW,
                        );
                    }
                    return;
                }
            }
            if cls == "Windows.UI.Core.CoreWindow" {
                let title = get_window_title(hwnd);
                if title.eq_ignore_ascii_case("New notification") {
                    if crate::ui::toast::should_suppress_windows_banners() {
                        unsafe {
                            use windows::Win32::UI::WindowsAndMessaging::{
                                SW_HIDE, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER,
                                SetWindowPos,
                            };
                            let _ = SetWindowPos(
                                hwnd,
                                HWND::default(),
                                -32000,
                                -32000,
                                0,
                                0,
                                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_HIDEWINDOW,
                            );
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                    if event != EVENT_OBJECT_NAMECHANGE {
                        HOOK_BUS.with(|cell| {
                            if let Some(bus) = cell.borrow().as_ref() {
                                bus.emit(ShellEvent::Ui(UiAction::RefreshNotifications));
                            }
                        });
                    }
                    return;
                }
            }
        }
    }

    let raw = hwnd.0 as isize;
    let mapped = match event {
        EVENT_SYSTEM_FOREGROUND => WindowEvent::Focused { hwnd: raw },
        EVENT_OBJECT_CREATE | EVENT_OBJECT_SHOW => WindowEvent::CreatedOrShown { hwnd: raw },
        EVENT_OBJECT_DESTROY | EVENT_OBJECT_HIDE => WindowEvent::DestroyedOrHidden { hwnd: raw },
        EVENT_OBJECT_NAMECHANGE => WindowEvent::TitleChanged { hwnd: raw },
        EVENT_SYSTEM_MINIMIZESTART => WindowEvent::Minimized {
            hwnd: raw,
            minimized: true,
        },
        EVENT_SYSTEM_MINIMIZEEND => WindowEvent::Minimized {
            hwnd: raw,
            minimized: false,
        },
        EVENT_SYSTEM_MOVESIZEEND => WindowEvent::MovedOrResized { hwnd: raw },
        _ => return,
    };

    HOOK_BUS.with(|cell| {
        if let Some(bus) = cell.borrow().as_ref() {
            bus.emit(ShellEvent::Window(mapped));
        }
    });
}

/// Enumerates all currently open top-level taskbar-eligible windows at startup.
pub fn enumerate_existing_windows() -> Vec<isize> {
    let mut hwnds: Vec<isize> = Vec::new();
    let ptr = &mut hwnds as *mut Vec<isize>;
    unsafe {
        let _ = EnumWindows(Some(enum_windows_proc), LPARAM(ptr as isize));
    }
    hwnds
}

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if is_taskbar_eligible_window(hwnd) {
        let list = unsafe { &mut *(lparam.0 as *mut Vec<isize>) };
        list.push(hwnd.0 as isize);
    }
    BOOL(1)
}

/// Filters out invisible, cloaked UWP/virtual-desktop, tool, owned, and shell-chrome windows.
pub fn is_taskbar_eligible_window(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() {
            return false;
        }

        // Reject child windows (e.g. "Chrome Legacy Window" / Chrome_RenderWidgetHostHWND).
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if (style & WS_CHILD.0) != 0 {
            return false;
        }
        if GetAncestor(hwnd, GA_ROOT) != hwnd {
            return false;
        }

        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return false;
        }

        let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
        let is_app_window = (ex_style & WS_EX_APPWINDOW.0) != 0;
        let is_tool_window = (ex_style & WS_EX_TOOLWINDOW.0) != 0;

        if !is_app_window {
            if is_tool_window {
                return false;
            }
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                if !owner.0.is_null() {
                    return false;
                }
            }
        }

        if !IsIconic(hwnd).as_bool() {
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_ok() {
                if rect.right - rect.left <= 0 || rect.bottom - rect.top <= 0 {
                    return false;
                }
            }
        }

        let class = get_window_class(hwnd);
        if matches!(
            class.as_str(),
            "Progman"
                | "WorkerW"
                | "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "Windows.UI.Core.CoreWindow"
                | "Chrome_RenderWidgetHostHWND"
                | "Intermediate D3D Window"
                | "ApplicationFrameInputSinkWindow"
                | "HazelDeck_Coordinator"
                | "HazelDeck_HUD"
                | "HazelDeck_TopBar"
                | "HazelDeck_Dock"
                | "HazelDeck_DockBg"
                | "HazelDeck_Preview"
                | "HazelDeck_Search"
                | "HazelDeck_Switcher"
                | "HazelDeck_Menu"
        ) {
            return false;
        }

        // Filter out transient Windows shell pickers (e.g. "Pick an app" OpenWith.exe)
        let pid = get_window_pid(hwnd);
        if let Some(exe_path) = query_process_image_path(pid) {
            if let Some(fname) = std::path::Path::new(&exe_path)
                .file_name()
                .and_then(|s| s.to_str())
            {
                if fname.eq_ignore_ascii_case("OpenWith.exe") {
                    return false;
                }
            }
        }
    }
    true
}

pub fn get_window_title(hwnd: HWND) -> String {
    unsafe {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let copied = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

pub fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

pub fn get_window_pid(hwnd: HWND) -> u32 {
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

pub fn query_process_image_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut size = buf.len() as u32;
        let res = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(handle);
        if res.is_ok() && size > 0 {
            Some(String::from_utf16_lossy(&buf[..size as usize]))
        } else {
            None
        }
    }
}

/// Restores (if minimized) and reliably brings the given window to the foreground,
/// even when invoked from a `WS_EX_NOACTIVATE` overlay or `WH_KEYBOARD_LL` switcher.
pub fn activate_window(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }

        // Satisfy Windows 11's ForegroundLockTimeout with a no-op Alt keyup input event
        // so SetForegroundWindow succeeds even when switching away from WindowsApps/UWP windows.
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let inputs = [INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_MENU,
                    dwFlags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP,
                    ..Default::default()
                },
            },
        }];
        let _ = SendInput(&inputs, size_of::<INPUT>() as i32);

        let fg = GetForegroundWindow();
        let fg_tid = if !fg.0.is_null() {
            GetWindowThreadProcessId(fg, None)
        } else {
            0
        };
        let cur_tid = GetCurrentThreadId();
        let attached =
            fg_tid != 0 && fg_tid != cur_tid && AttachThreadInput(cur_tid, fg_tid, true).as_bool();

        let _ = BringWindowToTop(hwnd);
        let ok = SetForegroundWindow(hwnd).as_bool();

        if attached {
            let _ = AttachThreadInput(cur_tid, fg_tid, false);
        }

        if !ok {
            SwitchToThisWindow(hwnd, true);
        }
    }
}

pub fn minimize_window(raw_hwnd: isize) {
    let hwnd = HWND(raw_hwnd as *mut _);
    if hwnd.0.is_null() {
        return;
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_MINIMIZE);
    }
}

/// Launches an executable or `.lnk` shortcut via ShellExecuteW without blocking the UI thread.
pub fn launch_path(path: &str) {
    launch_path_with_args(path, None, None);
}

/// Launches an executable or document with optional CLI arguments and working directory.
/// Automatically redirects raw `C:\Program Files\WindowsApps\<Package>\...\*.exe` paths to their
/// `shell:AppsFolder\<AUMID>` URI so MSIX/Store apps do not fail with `0xc0000022` (ACCESS_DENIED).
pub fn launch_path_with_args(path: &str, args: Option<&str>, working_dir: Option<&str>) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;

    let resolved_uwp = resolve_windows_apps_to_shell_uri(path);
    let effective_path = if let Some(ref uri) = resolved_uwp {
        info!(
            original = %path,
            resolved = %uri,
            "redirected packaged WindowsApps exe to shell:AppsFolder URI"
        );
        uri.as_str()
    } else {
        path
    };
    let effective_dir = if resolved_uwp.is_some() {
        None
    } else {
        working_dir
    };

    let path_w: Vec<u16> = OsStr::new(effective_path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let args_w: Option<Vec<u16>> = args
        .filter(|s| !s.trim().is_empty())
        .map(|s| OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect());
    let dir_w: Option<Vec<u16>> = effective_dir
        .filter(|s| !s.trim().is_empty())
        .map(|s| OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect());

    unsafe {
        let _ = ShellExecuteW(
            HWND::default(),
            w!("open"),
            PCWSTR(path_w.as_ptr()),
            args_w.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            dir_w.as_ref().map(|v| PCWSTR(v.as_ptr())).unwrap_or(PCWSTR::null()),
            SW_SHOW,
        );
    }
}

/// Extracts the Package Family Name (e.g. `AppleInc.AppleMusicWin_nzyj5cx40ttqa`) from either:
/// - a `shell:AppsFolder\<PackageFamilyName>!<AppId>` URI, or
/// - a raw MSIX path inside `...\WindowsApps\<PackageFullName>\...`.
///
/// Returns `None` for normal Win32 paths and for App Execution Aliases such as
/// `%LOCALAPPDATA%\Microsoft\WindowsApps\wt.exe` (which have no package subdirectory).
pub fn extract_package_family_name(path: &str) -> Option<String> {
    let trimmed = path.trim().trim_matches('"');
    let lower = trimmed.to_ascii_lowercase();

    if let Some(rest) = lower.strip_prefix("shell:appsfolder\\") {
        let orig_rest = &trimmed["shell:appsfolder\\".len()..];
        let bang = rest.find('!')?;
        let pfn = orig_rest[..bang].trim();
        return (!pfn.is_empty()).then(|| pfn.to_string());
    }

    let normalized = trimmed.replace('/', "\\");
    let norm_lower = normalized.to_ascii_lowercase();
    let marker = "\\windowsapps\\";
    let idx = norm_lower.find(marker)?;
    let after = &normalized[idx + marker.len()..];
    // Must have a package directory segment followed by a `\` (excludes App Execution Aliases like
    // `...\Microsoft\WindowsApps\wt.exe`).
    let sep = after.find('\\')?;
    let pkg_full_name = &after[..sep];
    let parts: Vec<&str> = pkg_full_name.split('_').collect();
    if parts.len() < 5 {
        return None;
    }
    let name = parts[0];
    let version = parts[1];
    let publisher_id = parts[parts.len() - 1];
    if name.is_empty()
        || publisher_id.is_empty()
        || !version.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return None;
    }
    Some(format!("{name}_{publisher_id}"))
}

/// Returns `true` if `path` points directly inside a restricted MSIX `WindowsApps\<PackageFullName>\...`
/// folder (which Windows rejects with `0xc0000022` when launched directly).
pub fn is_windows_apps_package_path(path: &str) -> bool {
    let trimmed = path.trim().trim_matches('"');
    !trimmed
        .to_ascii_lowercase()
        .starts_with("shell:appsfolder\\")
        && extract_package_family_name(trimmed).is_some()
}

fn enumerate_apps_folder_entries() -> Vec<(String, String)> {
    use windows::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
        SHGetKnownFolderItem, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
    };

    let mut out = Vec::new();
    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let _ = (|| -> windows::core::Result<()> {
            let folder: IShellItem =
                SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let enumerator: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut items = [None; 1];
            let mut fetched = 0u32;
            while enumerator.Next(&mut items, Some(&mut fetched)).is_ok() && fetched == 1 {
                if let Some(item) = items[0].take() {
                    let parse_opt = item
                        .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                        .ok()
                        .and_then(|p| {
                            let s = p.to_string().ok();
                            CoTaskMemFree(Some(p.0 as *const _));
                            s
                        });
                    let name_opt = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| {
                        let s = p.to_string().ok();
                        CoTaskMemFree(Some(p.0 as *const _));
                        s
                    });
                    if let (Some(aumid), Some(name)) = (parse_opt, name_opt) {
                        let aumid = aumid.trim().to_string();
                        let name = name.trim().to_string();
                        if !aumid.is_empty() && aumid.contains('!') {
                            out.push((aumid, name));
                        }
                    }
                }
            }
            Ok(())
        })();
        if com_ok {
            CoUninitialize();
        }
    }
    out
}

fn apps_folder_cache() -> &'static std::sync::Mutex<Option<Vec<(String, String)>>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Option<Vec<(String, String)>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(None))
}

fn pick_best_aumid_for_pfn<'a>(
    entries: &'a [(String, String)],
    pfn: &str,
    exe_stem: Option<&str>,
) -> Option<&'a str> {
    let prefix = format!("{pfn}!").to_ascii_lowercase();
    let matches: Vec<&str> = entries
        .iter()
        .filter_map(|(aumid, _)| {
            aumid
                .to_ascii_lowercase()
                .starts_with(&prefix)
                .then_some(aumid.as_str())
        })
        .collect();
    if matches.is_empty() {
        return None;
    }
    if matches.len() == 1 {
        return Some(matches[0]);
    }
    if let Some(stem) = exe_stem {
        if let Some(&m) = matches.iter().find(|a| {
            a.split_once('!')
                .is_some_and(|(_, app_id)| app_id.eq_ignore_ascii_case(stem))
        }) {
            return Some(m);
        }
    }
    if let Some(&m) = matches.iter().find(|a| {
        a.split_once('!')
            .is_some_and(|(_, app_id)| app_id.eq_ignore_ascii_case("App"))
    }) {
        return Some(m);
    }
    Some(matches[0])
}

/// Resolves a raw `C:\Program Files\WindowsApps\<PackageFullName>\...\Foo.exe` path to its
/// launchable `shell:AppsFolder\<AUMID>` URI. Returns `None` for non-packaged paths.
pub fn resolve_windows_apps_to_shell_uri(path: &str) -> Option<String> {
    if !is_windows_apps_package_path(path) {
        return None;
    }
    let pfn = extract_package_family_name(path)?;
    let exe_stem = std::path::Path::new(path.trim().trim_matches('"'))
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned());

    let cache = apps_folder_cache();
    if let Ok(mut guard) = cache.lock() {
        if guard.is_none() {
            *guard = Some(enumerate_apps_folder_entries());
        }
        if let Some(entries) = guard.as_deref() {
            if let Some(aumid) = pick_best_aumid_for_pfn(entries, &pfn, exe_stem.as_deref()) {
                return Some(format!("shell:AppsFolder\\{aumid}"));
            }
        }
        // Cache miss (e.g., newly installed Store app): refresh once.
        let fresh = enumerate_apps_folder_entries();
        let found = pick_best_aumid_for_pfn(&fresh, &pfn, exe_stem.as_deref())
            .map(|aumid| format!("shell:AppsFolder\\{aumid}"));
        *guard = Some(fresh);
        if found.is_some() {
            return found;
        }
    }

    // Standard MSIX default AppId fallback if AppsFolder enumeration yielded no entry.
    Some(format!("shell:AppsFolder\\{pfn}!App"))
}

/// Returns the friendly Shell display name (e.g. `"Apple Music"`, `"Terminal"`) for a
/// `shell:AppsFolder\<AUMID>` URI, if installed in `FOLDERID_AppsFolder`.
pub fn resolve_apps_folder_display_name(shell_uri: &str) -> Option<String> {
    let trimmed = shell_uri.trim().trim_matches('"');
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("shell:appsfolder\\") {
        return None;
    }
    let target_aumid = &trimmed["shell:appsfolder\\".len()..];
    let cache = apps_folder_cache();
    if let Ok(mut guard) = cache.lock() {
        if guard.is_none() {
            *guard = Some(enumerate_apps_folder_entries());
        }
        if let Some(entries) = guard.as_deref() {
            if let Some((_, name)) = entries
                .iter()
                .find(|(aumid, _)| aumid.eq_ignore_ascii_case(target_aumid))
            {
                if !name.is_empty() {
                    return Some(name.clone());
                }
            }
        }
    }
    None
}

/// Normalizes a path before persisting it to `dock.pinned_apps`, converting raw MSIX
/// `WindowsApps` executable paths to durable `shell:AppsFolder\<AUMID>` URIs.
pub fn normalize_pin_path(path: &str) -> String {
    resolve_windows_apps_to_shell_uri(path).unwrap_or_else(|| path.to_string())
}

/// Returns `true` if a `dock.pinned_apps` entry represents the same app as `(app_key, exe_path)`,
/// matching by filename (`app_key`), exact path, or MSIX Package Family Name.
pub fn pinned_entry_matches(pinned_path: &str, app_key: &str, exe_path: &str) -> bool {
    if !exe_path.is_empty() && pinned_path.eq_ignore_ascii_case(exe_path) {
        return true;
    }
    if std::path::Path::new(pinned_path)
        .file_name()
        .map(|n| n.to_string_lossy().eq_ignore_ascii_case(app_key))
        .unwrap_or(false)
    {
        return true;
    }
    if let Some(pin_pfn) = extract_package_family_name(pinned_path) {
        if let Some(exe_pfn) = extract_package_family_name(exe_path) {
            if pin_pfn.eq_ignore_ascii_case(&exe_pfn) {
                return true;
            }
        }
    }
    false
}

/// Copies UTF-16 text to the Windows clipboard (used for Spotlight math results).
pub fn copy_text_to_clipboard(text: &str) {
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;

    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();

    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
            let ptr = GlobalLock(hmem) as *mut u16;
            if !ptr.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                let _ = GlobalUnlock(hmem);
                let _ = SetClipboardData(CF_UNICODETEXT, HANDLE(hmem.0));
            }
        }
        let _ = CloseClipboard();
    }
}

/// Reads UTF-16 text from the Windows clipboard (used for Spotlight & Wi-Fi password paste).
pub fn read_text_from_clipboard() -> Option<String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, OpenClipboard};
    use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(HWND::default()).is_err() {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF_UNICODETEXT).ok()?;
            let ptr = GlobalLock(HGLOBAL(h.0 as *mut _)) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 512 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let s = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(HGLOBAL(h.0 as *mut _));
            Some(s)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Immediately terminates the owning process(es) of the given windows ("End Task / Force Quit").
/// Safely skips HazelDeck's own process ID.
pub fn force_quit_windows(hwnds: &[isize]) {
    let own_pid = unsafe { GetCurrentProcessId() };
    let mut terminated = std::collections::HashSet::new();
    for &raw in hwnds {
        let hwnd = HWND(raw as *mut _);
        if hwnd.0.is_null() {
            continue;
        }
        let mut pid = 0u32;
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != 0 && pid != own_pid && terminated.insert(pid) {
            unsafe {
                if let Ok(hproc) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(hproc, 1);
                    let _ = CloseHandle(hproc);
                }
            }
        }
    }
}

/// Safely launches the official interactive uninstaller for an app:
/// - Steam games (`steam://rungameid/<id>`) -> `steam://uninstall/<id>`
/// - Win32 desktop apps -> looks up `UninstallString` in Windows Uninstall registry
/// - UWP / Store / fallback -> opens Windows Settings → Installed Apps (`ms-settings:appsfeatures`)
pub fn uninstall_app(app_label: &str, exe_path: &str) {
    let path_trim = exe_path.trim();
    if let Some(app_id) = path_trim.strip_prefix("steam://rungameid/") {
        let id = app_id.trim();
        if !id.is_empty() {
            launch_path(&format!("steam://uninstall/{id}"));
            return;
        }
    }

    let lower = path_trim.to_ascii_lowercase();
    if lower.starts_with("shell:appsfolder\\") || lower.starts_with("com.epicgames.launcher://") {
        launch_path("ms-settings:appsfeatures");
        return;
    }

    if let Some(cmd) = find_registry_uninstall_string(app_label) {
        if spawn_uninstall_command(&cmd) {
            return;
        }
    }

    launch_path("ms-settings:appsfeatures");
}

fn find_registry_uninstall_string(app_label: &str) -> Option<String> {
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
        RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::{PCWSTR, PWSTR, w};

    let needle = app_label.trim().to_ascii_lowercase();
    if needle.len() < 2 {
        return None;
    }

    let roots: [(HKEY, PCWSTR); 3] = [
        (
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
        (
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall"),
        ),
    ];

    let read_val = |hkey: HKEY, name: PCWSTR| -> Option<String> {
        let mut buf = [0u16; 1024];
        let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
        let st = unsafe {
            RegGetValueW(
                hkey,
                None,
                name,
                RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut bytes),
            )
        };
        if st.0 != 0 || bytes < 2 {
            return None;
        }
        let len = (bytes as usize / 2).saturating_sub(1);
        let s = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        if s.is_empty() { None } else { Some(s) }
    };

    let mut partial_match: Option<String> = None;

    for (root, subkey_path) in roots {
        let mut parent = HKEY::default();
        if unsafe { RegOpenKeyExW(root, subkey_path, 0, KEY_READ, &mut parent) }.0 != 0 {
            continue;
        }
        let mut index = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let res = unsafe {
                RegEnumKeyExW(
                    parent,
                    index,
                    PWSTR(name_buf.as_mut_ptr()),
                    &mut name_len,
                    None,
                    PWSTR::null(),
                    None,
                    None,
                )
            };
            if res.0 != 0 {
                break;
            }
            index += 1;

            let mut child = HKEY::default();
            if unsafe {
                RegOpenKeyExW(parent, PCWSTR(name_buf.as_ptr()), 0, KEY_READ, &mut child)
            }
            .0 == 0
            {
                if let Some(disp) = read_val(child, w!("DisplayName")) {
                    let disp_low = disp.to_ascii_lowercase();
                    if disp_low == needle {
                        if let Some(uninst) = read_val(child, w!("UninstallString")) {
                            unsafe {
                                let _ = RegCloseKey(child);
                                let _ = RegCloseKey(parent);
                            }
                            return Some(uninst);
                        }
                    } else if partial_match.is_none()
                        && (disp_low.starts_with(&needle) || needle.starts_with(&disp_low))
                    {
                        partial_match = read_val(child, w!("UninstallString"));
                    }
                }
                unsafe {
                    let _ = RegCloseKey(child);
                }
            }
        }
        unsafe {
            let _ = RegCloseKey(parent);
        }
    }

    partial_match
}

fn spawn_uninstall_command(raw_cmd: &str) -> bool {
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Split executable path and arguments cleanly (handles quoted paths and MsiExec.exe /I -> /X)
    let (exe, args) = if let Some(rest) = trimmed.strip_prefix('"') {
        if let Some(end_q) = rest.find('"') {
            (&rest[..end_q], rest[end_q + 1..].trim())
        } else {
            (rest, "")
        }
    } else if let Some(sp) = trimmed.find(' ') {
        (&trimmed[..sp], trimmed[sp + 1..].trim())
    } else {
        (trimmed, "")
    };

    let mut final_args = args.to_string();
    if exe.to_ascii_lowercase().contains("msiexec") {
        final_args = final_args
            .replace("/I{", "/X{")
            .replace("/i{", "/X{")
            .replace("/I ", "/X ")
            .replace("/i ", "/X ");
    }

    let exe_w: Vec<u16> = exe.encode_utf16().chain(std::iter::once(0)).collect();
    let args_w: Vec<u16> = final_args.encode_utf16().chain(std::iter::once(0)).collect();
    let res = unsafe {
        ShellExecuteW(
            HWND::default(),
            windows::core::w!("open"),
            PCWSTR(exe_w.as_ptr()),
            if final_args.is_empty() {
                PCWSTR::null()
            } else {
                PCWSTR(args_w.as_ptr())
            },
            PCWSTR::null(),
            windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        )
    };
    (res.0 as isize) > 32
}

/// Queries the Windows Recycle Bin for `(item_count, total_size_bytes)`.
pub fn query_recycle_bin() -> (u64, u64) {
    use windows::Win32::UI::Shell::{SHQUERYRBINFO, SHQueryRecycleBinW};
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok() {
        (info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64)
    } else {
        (0, 0)
    }
}

/// Prompts the user with Windows' native confirmation dialog to empty the Recycle Bin.
pub fn empty_recycle_bin() {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::SHEmptyRecycleBinW;
    std::thread::Builder::new()
        .name("hazeldeck-empty-bin".to_string())
        .spawn(|| unsafe {
            let com_ok = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
            let _ = SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), 0);
            if com_ok {
                CoUninitialize();
            }
        })
        .ok();
}

/// Moves the given file/folder paths safely into the Windows Recycle Bin (`FO_DELETE` + `FOF_ALLOWUNDO`).
pub fn move_paths_to_recycle_bin(paths: &[String]) {
    use windows::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, SHFILEOPSTRUCTW, SHFileOperationW,
    };
    if paths.is_empty() {
        return;
    }
    let mut wide: Vec<u16> = Vec::new();
    for p in paths {
        wide.extend(p.encode_utf16());
        wide.push(0);
    }
    wide.push(0); // double-null terminated list required by SHFileOperationW
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND::default(),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION).0 as u16,
        ..Default::default()
    };
    unsafe {
        let _ = SHFileOperationW(&mut op);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_pfn_from_windows_apps_and_shell_uri() {
        let apple_exe = r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1284.20225.0_x64__nzyj5cx40ttqa\AppleMusic.exe";
        let apple_uri = r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";
        assert_eq!(
            extract_package_family_name(apple_exe).as_deref(),
            Some("AppleInc.AppleMusicWin_nzyj5cx40ttqa")
        );
        assert_eq!(
            extract_package_family_name(apple_uri).as_deref(),
            Some("AppleInc.AppleMusicWin_nzyj5cx40ttqa")
        );
        assert!(is_windows_apps_package_path(apple_exe));
        assert!(!is_windows_apps_package_path(apple_uri));

        let wt_exe = r"C:\Program Files\WindowsApps\Microsoft.WindowsTerminal_1.22.10731.0_x64__8wekyb3d8bbwe\WindowsTerminal.exe";
        assert_eq!(
            extract_package_family_name(wt_exe).as_deref(),
            Some("Microsoft.WindowsTerminal_8wekyb3d8bbwe")
        );
        assert!(is_windows_apps_package_path(wt_exe));
    }

    #[test]
    fn ignores_app_execution_aliases_and_win32_paths() {
        let wt_alias = r"C:\Users\heron\AppData\Local\Microsoft\WindowsApps\wt.exe";
        assert_eq!(extract_package_family_name(wt_alias), None);
        assert!(!is_windows_apps_package_path(wt_alias));

        let chrome = r"C:\Program Files\Google\Chrome\Application\chrome.exe";
        assert_eq!(extract_package_family_name(chrome), None);
        assert!(!is_windows_apps_package_path(chrome));
    }

    #[test]
    fn pinned_entry_matches_across_windows_apps_and_shell_uri() {
        let apple_exe = r"C:\Program Files\WindowsApps\AppleInc.AppleMusicWin_1.1284.20225.0_x64__nzyj5cx40ttqa\AppleMusic.exe";
        let apple_uri = r"shell:AppsFolder\AppleInc.AppleMusicWin_nzyj5cx40ttqa!App";
        assert!(pinned_entry_matches(apple_uri, "applemusic.exe", apple_exe));
        assert!(pinned_entry_matches(
            apple_exe,
            "appleinc.applemusicwin_nzyj5cx40ttqa!app",
            apple_uri
        ));
    }

    #[test]
    fn picks_best_aumid_among_multi_app_package() {
        let entries = vec![
            ("Vendor.Suite_abc123!Helper".to_string(), "Helper".to_string()),
            ("Vendor.Suite_abc123!App".to_string(), "Suite".to_string()),
            ("Vendor.Suite_abc123!Music".to_string(), "Music".to_string()),
        ];
        assert_eq!(
            pick_best_aumid_for_pfn(&entries, "Vendor.Suite_abc123", Some("music")),
            Some("Vendor.Suite_abc123!Music")
        );
        assert_eq!(
            pick_best_aumid_for_pfn(&entries, "Vendor.Suite_abc123", Some("unknown")),
            Some("Vendor.Suite_abc123!App")
        );
    }
}
