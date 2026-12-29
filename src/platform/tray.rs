use std::collections::{HashMap, HashSet};
use std::path::Path;

use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowExW, GetWindowThreadProcessId, IsWindow, IsWindowVisible,
};
use windows::core::{PCWSTR, PWSTR, w};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrayAppItem {
    pub name: String,
    pub tooltip: String,
    pub exe_path: String,
    pub app_key: String,
    pub is_promoted: bool,
    pub hwnd: Option<isize>,
}

/// Discovers currently running background/tray applications by cross-referencing
/// Windows' `HKCU\Control Panel\NotifyIconSettings` registry records with live
/// process windows from `EnumWindows`. Zero background polling — called on demand
/// when the user opens the Top Bar System Tray flyout.
pub fn query_running_tray_apps() -> Vec<TrayAppItem> {
    let running = collect_running_process_windows();
    if running.is_empty() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut seen_keys: HashSet<String> = HashSet::new();

    // Live UI Automation scan of Explorer's taskbar notification area & overflow window
    // captures dynamic tooltips and freshly launched tray apps immediately.
    let uia_live = query_uia_live_tray_buttons();

    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\NotifyIconSettings"),
            0,
            KEY_READ,
            &mut root,
        )
        .is_err()
        {
            return out;
        }

        let mut index: u32 = 0;
        let mut name_buf = [0u16; 256];
        loop {
            let mut name_len = name_buf.len() as u32;
            let status = RegEnumKeyExW(
                root,
                index,
                PWSTR(name_buf.as_mut_ptr()),
                &mut name_len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            index += 1;
            if status.is_err() {
                break;
            }

            let mut sub = HKEY::default();
            if RegOpenKeyExW(
                root,
                PCWSTR(name_buf.as_ptr()),
                0,
                KEY_READ,
                &mut sub,
            )
            .is_err()
            {
                continue;
            }

            let raw_exe = read_reg_string(sub, w!("ExecutablePath")).unwrap_or_default();
            let tooltip = read_reg_string(sub, w!("InitialTooltip")).unwrap_or_default();
            let is_promoted = read_reg_dword(sub, w!("IsPromoted")).unwrap_or(0) != 0;
            let _ = RegCloseKey(sub);

            if raw_exe.is_empty() {
                continue;
            }

            let resolved = resolve_known_folder_path(&raw_exe);
            let fname = Path::new(&resolved)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname.is_empty()
                || fname == "explorer.exe"
                || fname == "hazeldeck.exe"
                || fname == "shellexperiencehost.exe"
                || fname == "searchhost.exe"
                || fname == "startmenuexperiencehost.exe"
            {
                continue;
            }

            let Some(proc_info) = running.get(&fname) else {
                continue;
            };

            if !seen_keys.insert(fname.clone()) {
                continue;
            }

            let exe_path = if Path::new(&proc_info.exe_path).exists() {
                proc_info.exe_path.clone()
            } else {
                resolved
            };

            let app_stem = Path::new(&exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&fname)
                .to_string();
            let clean_tooltip = uia_live
                .iter()
                .find(|u| {
                    let ul = u.name.to_ascii_lowercase();
                    (!tooltip.is_empty() && ul.contains(&tooltip.to_ascii_lowercase()))
                        || uia_matches_stem(&ul, &app_stem.to_ascii_lowercase())
                })
                .map(|u| u.name.clone())
                .unwrap_or_else(|| {
                    tooltip
                        .lines()
                        .next()
                        .unwrap_or("")
                        .trim()
                        .to_string()
                });
            let display_name = if !clean_tooltip.is_empty() && clean_tooltip.len() <= 42 {
                clean_tooltip.clone()
            } else {
                prettify_exe_stem(&app_stem)
            };

            out.push(TrayAppItem {
                name: display_name,
                tooltip: if clean_tooltip.is_empty() {
                    prettify_exe_stem(&app_stem)
                } else {
                    clean_tooltip
                },
                exe_path,
                app_key: fname,
                is_promoted,
                hwnd: proc_info.best_hwnd,
            });
        }

        let _ = RegCloseKey(root);
    }

    // Merge real live `Shell_NotifyIconW` registrations captured by TrayProxyService
    // (catches freshly launched apps, 32-bit apps, and message-only tray apps even if
    // NotifyIconSettings hasn't been flushed by Explorer yet).
    if let Ok(guard) = tray_store().lock() {
        for rec in guard.values() {
            if rec.hwnd == 0 || !unsafe { IsWindow(HWND(rec.hwnd as *mut _)).as_bool() } {
                continue;
            }
            let fname = rec.app_key.to_ascii_lowercase();
            if fname.is_empty()
                || fname == "explorer.exe"
                || fname == "hazeldeck.exe"
                || fname == "shellexperiencehost.exe"
                || fname == "searchhost.exe"
                || fname == "startmenuexperiencehost.exe"
            {
                continue;
            }
            if !seen_keys.insert(fname.clone()) {
                continue;
            }
            let exe_path = if !rec.exe_path.is_empty() && Path::new(&rec.exe_path).exists() {
                rec.exe_path.clone()
            } else if let Some(p) = running.get(&fname) {
                p.exe_path.clone()
            } else {
                rec.exe_path.clone()
            };
            let app_stem = Path::new(&exe_path)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&fname)
                .to_string();
            let short_tip = rec.tip.lines().next().unwrap_or("").trim().to_string();
            let display_name = if !short_tip.is_empty() && short_tip.len() <= 42 {
                short_tip.clone()
            } else {
                prettify_exe_stem(&app_stem)
            };
            let best_hwnd = running
                .get(&fname)
                .and_then(|p| p.best_hwnd)
                .or(Some(rec.hwnd));
            out.push(TrayAppItem {
                name: display_name,
                tooltip: if short_tip.is_empty() {
                    prettify_exe_stem(&app_stem)
                } else {
                    short_tip
                },
                exe_path,
                app_key: fname,
                is_promoted: false,
                hwnd: best_hwnd,
            });
        }
    }

    // Add dynamically launched UIA tray icons not yet recorded in NotifyIconSettings
    for u in uia_live {
        let ul = u.name.to_ascii_lowercase();
        if out.iter().any(|existing| {
            existing.tooltip.to_ascii_lowercase() == ul
                || existing.name.to_ascii_lowercase() == ul
        }) {
            continue;
        }
        // Try to match to a running process by stem (bidirectional + token matching so
        // "iCloud" -> iCloudHome.exe and "Phone Link" -> PhoneExperienceHost.exe match)
        if let Some((fname, proc_info)) = running.iter().find(|(k, _)| {
            let stem = k.trim_end_matches(".exe");
            stem.len() >= 3 && uia_matches_stem(&ul, stem)
        }) {
            if seen_keys.insert(fname.clone()) {
                let short_name = u.name.lines().next().unwrap_or(&u.name).trim().to_string();
                out.push(TrayAppItem {
                    name: if short_name.len() <= 42 {
                        short_name.clone()
                    } else {
                        prettify_exe_stem(fname.trim_end_matches(".exe"))
                    },
                    tooltip: short_name,
                    exe_path: proc_info.exe_path.clone(),
                    app_key: fname.clone(),
                    is_promoted: u.is_promoted,
                    hwnd: proc_info.best_hwnd,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        b.is_promoted
            .cmp(&a.is_promoted)
            .then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out
}

#[derive(Debug, Clone)]
struct UiaLiveTrayButton {
    name: String,
    is_promoted: bool,
}

/// Uses Windows UI Automation (`IUIAutomation`) to inspect Explorer's live notification area
/// (`Shell_TrayWnd`) and hidden overflow window (`NotifyIconOverflowWindow`) on demand.
fn query_uia_live_tray_buttons() -> Vec<UiaLiveTrayButton> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, TreeScope_Descendants, UIA_ButtonControlTypeId,
    };
    use windows::Win32::UI::WindowsAndMessaging::FindWindowW;

    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };
    let mut items = Vec::new();
    let uia: IUIAutomation = match unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) } {
        Ok(u) => u,
        Err(_) => {
            if com_ok {
                unsafe { CoUninitialize() };
            }
            return items;
        }
    };
    let Ok(cond) = (unsafe { uia.CreateTrueCondition() }) else {
        if com_ok {
            unsafe { CoUninitialize() };
        }
        return items;
    };

    let targets = [
        (w!("Shell_TrayWnd"), true),
        (w!("TopLevelWindowForOverflowXamlIsland"), false),
        (w!("NotifyIconOverflowWindow"), false),
    ];

    for (cls, is_promoted) in targets {
        let Ok(hwnd) = (unsafe { FindWindowW(cls, PCWSTR::null()) }) else {
            continue;
        };
        if hwnd.0.is_null() {
            continue;
        }
        let Ok(root) = (unsafe { uia.ElementFromHandle(hwnd) }) else {
            continue;
        };
        let Ok(found) = (unsafe { root.FindAll(TreeScope_Descendants, &cond) }) else {
            continue;
        };
        let len = unsafe { found.Length().unwrap_or(0) }.min(96);
        for i in 0..len {
            let Ok(el) = (unsafe { found.GetElement(i) }) else {
                continue;
            };
            let Ok(ctrl_type) = (unsafe { el.CurrentControlType() }) else {
                continue;
            };
            if ctrl_type != UIA_ButtonControlTypeId {
                continue;
            }
            let name = unsafe { el.CurrentName() }
                .map(|b| b.to_string())
                .unwrap_or_default();
            let trimmed = name.trim();
            if trimmed.is_empty() || trimmed.len() > 160 {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            // Skip standard Windows taskbar chrome buttons (Start, Search, Task View, Clock, Chevron, etc.)
            if matches!(
                lower.as_str(),
                "start"
                    | "search"
                    | "task view"
                    | "widgets"
                    | "show hidden icons"
                    | "notification chevron"
                    | "show desktop"
                    | "copilot"
            ) || lower.contains("system clock")
                || lower.contains("network ")
                || lower.contains("speakers:")
                || lower.contains("battery status")
            {
                continue;
            }
            items.push(UiaLiveTrayButton {
                name: trimmed.to_string(),
                is_promoted,
            });
        }
    }

    if com_ok {
        unsafe { CoUninitialize() };
    }
    items
}

struct RunningProc {
    exe_path: String,
    best_hwnd: Option<isize>,
    has_visible: bool,
}

fn collect_running_process_windows() -> HashMap<String, RunningProc> {
    let mut map: HashMap<String, RunningProc> = HashMap::new();
    let ptr = &mut map as *mut HashMap<String, RunningProc>;

    unsafe {
        let _ = EnumWindows(Some(enum_tray_proc), LPARAM(ptr as isize));

        // Also walk HWND_MESSAGE (-3) child windows: many background tray apps (Steam, Discord,
        // OneDrive, VPNs, PowerToys, NVIDIA, etc.) only keep a message-only window when minimized
        // to the hidden tray, which EnumWindows does not visit.
        let hwnd_message = HWND(-3isize as *mut _);
        let mut child = HWND::default();
        let mut guard = 0usize;
        while guard < 4096 {
            guard += 1;
            let Ok(next) = FindWindowExW(hwnd_message, child, PCWSTR::null(), PCWSTR::null())
            else {
                break;
            };
            if next.0.is_null() {
                break;
            }
            let _ = enum_tray_proc(next, LPARAM(ptr as isize));
            child = next;
        }

        // Also include running background/MSIX processes (e.g. PhoneExperienceHost.exe,
        // iCloudHome.exe, iCloudServices.exe) that may not own a top-level or HWND_MESSAGE window
        // while minimized to the system tray.
        collect_toolhelp_processes(&mut map);
    }

    map
}

fn collect_toolhelp_processes(map: &mut HashMap<String, RunningProc>) {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return;
        };
        if snap.is_invalid() {
            return;
        }
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let fname = String::from_utf16_lossy(&entry.szExeFile[..end]).to_ascii_lowercase();
                if !fname.is_empty() && !map.contains_key(&fname) {
                    if let Some(exe_path) = query_process_path(entry.th32ProcessID) {
                        map.insert(
                            fname,
                            RunningProc {
                                exe_path,
                                best_hwnd: None,
                                has_visible: false,
                            },
                        );
                    }
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
}

fn uia_matches_stem(uia_lower: &str, stem_lower: &str) -> bool {
    if stem_lower.len() < 3 {
        return false;
    }
    if uia_lower.contains(stem_lower) {
        return true;
    }
    if uia_lower.len() >= 3 && stem_lower.contains(uia_lower) {
        return true;
    }
    uia_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok.len() >= 4 && stem_lower.contains(tok))
}

unsafe extern "system" fn enum_tray_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let map = unsafe { &mut *(lparam.0 as *mut HashMap<String, RunningProc>) };
    let mut pid: u32 = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == 0 {
        return BOOL(1);
    }

    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    let Some(exe_path) = query_process_path(pid) else {
        return BOOL(1);
    };
    let fname = Path::new(&exe_path)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if fname.is_empty() {
        return BOOL(1);
    }

    let raw = hwnd.0 as isize;
    match map.get_mut(&fname) {
        Some(entry) => {
            if visible && !entry.has_visible {
                entry.best_hwnd = Some(raw);
                entry.has_visible = true;
            }
        }
        None => {
            map.insert(
                fname,
                RunningProc {
                    exe_path,
                    best_hwnd: if visible { Some(raw) } else { None },
                    has_visible: visible,
                },
            );
        }
    }

    BOOL(1)
}

fn query_process_path(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if ok && len > 0 {
            Some(String::from_utf16_lossy(&buf[..len as usize]))
        } else {
            None
        }
    }
}

unsafe fn read_reg_string(key: HKEY, name: PCWSTR) -> Option<String> {
    let mut kind = REG_VALUE_TYPE::default();
    let mut len: u32 = 0;
    unsafe {
        RegQueryValueExW(key, name, None, Some(&mut kind), None, Some(&mut len))
            .ok()
            .ok()?;
    }
    if len == 0 || (kind != REG_SZ && kind != REG_EXPAND_SZ) {
        return None;
    }
    let mut buf = vec![0u8; len as usize];
    unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(buf.as_mut_ptr()),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    let words: Vec<u16> = buf
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    let end = words.iter().position(|&w| w == 0).unwrap_or(words.len());
    Some(String::from_utf16_lossy(&words[..end]))
}

unsafe fn read_reg_dword(key: HKEY, name: PCWSTR) -> Option<u32> {
    let mut kind = REG_VALUE_TYPE::default();
    let mut val: u32 = 0;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        RegQueryValueExW(
            key,
            name,
            None,
            Some(&mut kind),
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut len),
        )
        .ok()
        .ok()?;
    }
    if kind == REG_DWORD { Some(val) } else { None }
}

fn resolve_known_folder_path(raw: &str) -> String {
    let upper = raw.to_ascii_uppercase();
    let replacements = [
        (
            "{6D809377-6AF0-444B-8957-A3773F02200E}",
            std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string()),
        ),
        (
            "{7C5A40EF-A0FB-4BFC-874A-C0F2E0B9FA8E}",
            std::env::var("ProgramFiles(x86)")
                .unwrap_or_else(|_| "C:\\Program Files (x86)".to_string()),
        ),
        (
            "{F38BF404-1D43-42F2-9305-67DE0B28FC23}",
            std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string()),
        ),
        (
            "{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}",
            format!(
                "{}\\System32",
                std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string())
            ),
        ),
    ];
    for (guid, base) in replacements {
        if upper.starts_with(guid) {
            return format!("{base}{}", &raw[guid.len()..]);
        }
    }
    raw.to_string()
}

fn prettify_exe_stem(stem: &str) -> String {
    match stem.to_ascii_lowercase().as_str() {
        "phoneexperiencehost" | "yourphone" => return "Phone Link".to_string(),
        "icloudhome" | "icloudservices" | "iclouddrive" | "icloudphotos" => {
            return "iCloud".to_string();
        }
        _ => {}
    }
    let cleaned = stem.replace(['_', '-'], " ");
    let mut chars = cleaned.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => stem.to_string(),
    }
}

/// Triggers an app's REAL native Windows 11 system tray right-click menu via
/// UI Automation (`IUIAutomationElement3::ShowContextMenu`) across both
/// `Shell_TrayWnd` and `TopLevelWindowForOverflowXamlIsland`.
pub fn show_native_tray_context_menu(app_name: &str, tooltip: &str) -> bool {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoUninitialize,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement3, TreeScope_Descendants,
        UIA_ButtonControlTypeId, UIA_ControlTypePropertyId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, FindWindowW, SW_HIDE, SW_SHOWNOACTIVATE, ShowWindowAsync,
    };
    use windows::core::{Interface, VARIANT};

    let needles: Vec<String> = [app_name, tooltip]
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.len() >= 2)
        .collect();
    if needles.is_empty() {
        return false;
    }

    unsafe {
        let com_ok = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let result = (|| -> Option<bool> {
            let uia: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let btn_cond = uia
                .CreatePropertyCondition(
                    UIA_ControlTypePropertyId,
                    &VARIANT::from(UIA_ButtonControlTypeId.0 as i32),
                )
                .ok()?;

            // 1. Check both primary tray (Shell_TrayWnd) and Windows 11 XAML Overflow island
            let mut containers: Vec<(HWND, Option<HWND>)> = Vec::new();
            if let Ok(tray) = FindWindowW(w!("Shell_TrayWnd"), None) {
                if !tray.0.is_null() {
                    containers.push((tray, None));
                }
            }
            if let Ok(overflow) = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None) {
                if !overflow.0.is_null() {
                    let bridge = FindWindowExW(
                        overflow,
                        HWND::default(),
                        w!("Windows.UI.Composition.DesktopWindowContentBridge"),
                        None,
                    )
                    .unwrap_or(overflow);
                    let target = if bridge.0.is_null() { overflow } else { bridge };
                    containers.push((target, Some(overflow)));
                }
            } else if let Ok(legacy) = FindWindowW(w!("NotifyIconOverflowWindow"), None) {
                if !legacy.0.is_null() {
                    containers.push((legacy, Some(legacy)));
                }
            }

            for (root_hwnd, temp_show) in containers {
                if let Some(outer) = temp_show {
                    let _ = ShowWindowAsync(outer, SW_SHOWNOACTIVATE);
                    std::thread::sleep(std::time::Duration::from_millis(60));
                }

                let mut triggered = false;
                if let Ok(root_el) = uia.ElementFromHandle(root_hwnd) {
                    if let Ok(found) = root_el.FindAll(TreeScope_Descendants, &btn_cond) {
                        let count = found.Length().unwrap_or(0);
                        for i in 0..count {
                            let Ok(el) = found.GetElement(i) else {
                                continue;
                            };
                            let Ok(name_bstr) = el.CurrentName() else {
                                continue;
                            };
                            let name_lower = name_bstr.to_string().to_ascii_lowercase();
                            if name_lower.is_empty() {
                                continue;
                            }
                            let matched = needles
                                .iter()
                                .any(|n| name_lower.contains(n.as_str()) || n.contains(&name_lower));
                            if matched {
                                if let Ok(el3) = el.cast::<IUIAutomationElement3>() {
                                    if el3.ShowContextMenu().is_ok() {
                                        triggered = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }

                if let Some(outer) = temp_show {
                    let _ = ShowWindowAsync(outer, SW_HIDE);
                }
                if triggered {
                    return Some(true);
                }
            }

            Some(false)
        })()
        .unwrap_or(false);

        if com_ok {
            CoUninitialize();
        }
        result
    }
}

/// Reveals Windows 11's native System Tray Overflow popup (`TopLevelWindowForOverflowXamlIsland`
/// or legacy `NotifyIconOverflowWindow`) positioned cleanly near the Top Bar Tray button so the
/// user can interact directly with any app's native tray icon and right-click menu.
pub fn open_native_tray_overflow(anchor_x_px: i32, anchor_y_px: i32) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowRect, HWND_TOPMOST, SW_SHOW, SWP_NOSIZE, SWP_SHOWWINDOW,
        SetForegroundWindow, SetWindowPos, ShowWindow,
    };

    unsafe {
        let hwnd = FindWindowW(w!("TopLevelWindowForOverflowXamlIsland"), None)
            .ok()
            .filter(|h| !h.0.is_null())
            .or_else(|| {
                FindWindowW(w!("NotifyIconOverflowWindow"), None)
                    .ok()
                    .filter(|h| !h.0.is_null())
            });
        let Some(hwnd) = hwnd else {
            return false;
        };

        let mut rc = RECT::default();
        let _ = GetWindowRect(hwnd, &mut rc);
        let w = (rc.right - rc.left).max(160);
        let left = (anchor_x_px - w / 2).max(8);
        let top = (anchor_y_px + 8).max(8);

        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            left,
            top,
            0,
            0,
            SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        true
    }
}

/// Runs `query_running_tray_apps()` on a background thread (deduplicated so at most
/// one query is in flight at a time) and delivers the fresh list via `EventBus`.
pub fn refresh_tray_apps_async(bus: crate::ipc::EventBus) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static IN_FLIGHT: AtomicBool = AtomicBool::new(false);

    if IN_FLIGHT.swap(true, Ordering::AcqRel) {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("hazeldeck-tray-refresh".to_string())
        .spawn(move || {
            let items = query_running_tray_apps();
            IN_FLIGHT.store(false, Ordering::Release);
            bus.emit(crate::ipc::ShellEvent::TrayAppsUpdated(items));
        });
    if spawned.is_err() {
        IN_FLIGHT.store(false, Ordering::Release);
    }
}

/// Cleanly quits a background/tray application by its executable filename (`app_key`, e.g. `"discord.exe"`).
/// Sends `WM_CLOSE` to its top-level and message-only windows first, then terminates any lingering tray process.
pub fn quit_tray_app(app_key: &str) {
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Threading::{PROCESS_TERMINATE, TerminateProcess};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    let target = app_key.to_ascii_lowercase();
    if target.is_empty() || target == "explorer.exe" || target == "hazeldeck.exe" {
        return;
    }

    // Immediately drop cached proxy records for this app so it doesn't linger in queries.
    if let Ok(mut map) = tray_store().lock() {
        map.retain(|_, rec| rec.app_key.to_ascii_lowercase() != target);
    }

    struct CollectCtx {
        target: String,
        pids: HashSet<u32>,
        hwnds: Vec<HWND>,
    }

    unsafe extern "system" fn collect_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = unsafe { &mut *(lparam.0 as *mut CollectCtx) };
        let mut pid: u32 = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            return BOOL(1);
        }
        if let Some(path) = query_process_path(pid) {
            let fname = Path::new(&path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            if fname == ctx.target {
                ctx.pids.insert(pid);
                ctx.hwnds.push(hwnd);
            }
        }
        BOOL(1)
    }

    let mut ctx = CollectCtx {
        target: target.clone(),
        pids: HashSet::new(),
        hwnds: Vec::new(),
    };
    unsafe {
        let _ = EnumWindows(
            Some(collect_proc),
            LPARAM(&mut ctx as *mut CollectCtx as isize),
        );

        // Also walk HWND_MESSAGE (-3) child windows for tray-only background apps.
        let hwnd_message = HWND(-3isize as *mut _);
        let mut child = HWND::default();
        let mut guard = 0usize;
        while guard < 4096 {
            guard += 1;
            let Ok(next) = FindWindowExW(hwnd_message, child, PCWSTR::null(), PCWSTR::null())
            else {
                break;
            };
            if next.0.is_null() {
                break;
            }
            let _ = collect_proc(next, LPARAM(&mut ctx as *mut CollectCtx as isize));
            child = next;
        }

        // Also catch any background processes matching `target` without windows.
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            if !snap.is_invalid() {
                let mut entry = PROCESSENTRY32W {
                    dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                    ..Default::default()
                };
                if Process32FirstW(snap, &mut entry).is_ok() {
                    loop {
                        let end = entry
                            .szExeFile
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(entry.szExeFile.len());
                        let fname = String::from_utf16_lossy(&entry.szExeFile[..end])
                            .to_ascii_lowercase();
                        if fname == target {
                            ctx.pids.insert(entry.th32ProcessID);
                        }
                        if Process32NextW(snap, &mut entry).is_err() {
                            break;
                        }
                    }
                }
                let _ = CloseHandle(snap);
            }
        }

        for h in &ctx.hwnds {
            let _ = PostMessageW(*h, WM_CLOSE, windows::Win32::Foundation::WPARAM(0), LPARAM(0));
        }
    }

    let pids: Vec<u32> = ctx.pids.into_iter().collect();
    if pids.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(350));
        for pid in pids {
            unsafe {
                if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(h, 0);
                    let _ = CloseHandle(h);
                }
            }
        }
    });
}

// ============================================================================
// Native `Shell_TrayWnd` WM_COPYDATA Proxy (Zero DLL Injection)
// ============================================================================
// Captures real `Shell_NotifyIconW` registrations (`hWnd`, `uID`, `uCallbackMessage`,
// `uVersion`, `szTip`) and forwards every message verbatim to Explorer's real
// `Shell_TrayWnd`. When the user right-clicks a tray icon in HazelDeck, we send
// the exact Windows tray callback message (`WM_RBUTTONUP` + `WM_CONTEXTMENU`)
// directly to the app's own `hWnd`, popping up its 100% real native menu!

use std::sync::{Mutex, OnceLock};

const SHELLTRAY_SIGNATURE: u32 = 0x3475_3423;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;
const NIM_SETVERSION: u32 = 4;
const NIF_MESSAGE: u32 = 0x0000_0001;
const NIF_TIP: u32 = 0x0000_0004;

#[repr(C)]
struct ShellTrayWireHeader {
    signature: u32,
    dw_message: u32,
    cb_size: u32,
    hwnd: u32,
    uid: u32,
    u_flags: u32,
    u_callback_message: u32,
    h_icon: u32,
}

#[derive(Debug, Clone)]
pub struct LiveTrayRecord {
    pub hwnd: isize,
    pub uid: u32,
    pub callback_msg: u32,
    pub version: u32,
    pub tip: String,
    pub app_key: String,
    #[allow(dead_code)]
    pub exe_path: String,
    pub pid: u32,
}

static LIVE_TRAY_ICONS: OnceLock<Mutex<HashMap<(isize, u32), LiveTrayRecord>>> = OnceLock::new();
static REAL_EXPLORER_TRAY: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn tray_store() -> &'static Mutex<HashMap<(isize, u32), LiveTrayRecord>> {
    LIVE_TRAY_ICONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Runs a lightweight hidden `Shell_TrayWnd` message proxy on a dedicated thread
/// that mirrors all `Shell_NotifyIcon` packets to Explorer while recording each
/// app's real callback `hWnd`, `uID`, `uCallbackMessage`, and `uVersion`.
pub struct TrayProxyService {
    proxy_hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl TrayProxyService {
    pub fn start() -> Self {
        // Capture Explorer's real `Shell_TrayWnd` BEFORE creating our proxy!
        if let Some(real) = crate::platform::taskbar::find_explorer_tray_wnd() {
            REAL_EXPLORER_TRAY.store(real.0 as isize, std::sync::atomic::Ordering::Release);
        }

        let proxy_hwnd = std::sync::Arc::new(std::sync::atomic::AtomicIsize::new(0));
        let hwnd_clone = proxy_hwnd.clone();

        let thread = std::thread::Builder::new()
            .name("hazeldeck-tray-proxy".to_string())
            .spawn(move || tray_proxy_thread(hwnd_clone))
            .ok();

        Self { proxy_hwnd, thread }
    }
}

impl Drop for TrayProxyService {
    fn drop(&mut self) {
        let raw = self.proxy_hwnd.load(std::sync::atomic::Ordering::Acquire);
        if raw != 0 {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                    HWND(raw as *mut _),
                    windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                    windows::Win32::Foundation::WPARAM(0),
                    LPARAM(0),
                );
            }
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn tray_proxy_thread(hwnd_out: std::sync::Arc<std::sync::atomic::AtomicIsize>) {
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DispatchMessageW, GetMessageW, HWND_BROADCAST, HWND_TOPMOST, MSG,
        RegisterClassW, RegisterWindowMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SetWindowPos, TranslateMessage, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_POPUP,
    };

    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let wc = WNDCLASSW {
            lpfnWndProc: Some(tray_proxy_wndproc),
            hInstance: hinst.into(),
            lpszClassName: w!("Shell_TrayWnd"),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("Shell_TrayWnd"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinst,
            None,
        ) else {
            return;
        };

        // Keep proxy ahead of Explorer's Shell_TrayWnd in Z-order so FindWindowW("Shell_TrayWnd")
        // routes Shell_NotifyIcon WM_COPYDATA through our forwarding proxy first.
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        hwnd_out.store(hwnd.0 as isize, std::sync::atomic::Ordering::Release);

        // Ask all running tray apps (including 32-bit apps like Steam) to re-announce their icons
        // via PostMessageW(HWND_BROADCAST) so we capture their real callbacks.
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if taskbar_created != 0 {
            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                HWND_BROADCAST,
                taskbar_created,
                windows::Win32::Foundation::WPARAM(0),
                LPARAM(0),
            );
        }

        // Automatically tear down the temporary Shell_TrayWnd proxy after 3000ms so
        // `FindWindowW("Shell_TrayWnd")` always resolves to Explorer's real taskbar for
        // `SHAppBarMessage` (Top Bar / Dock work-area reservation) and system calls!
        let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(hwnd, 1, 3000, None);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        hwnd_out.store(0, std::sync::atomic::Ordering::Release);
    }
}

unsafe extern "system" fn tray_proxy_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, DestroyWindow, KillTimer, PostQuitMessage, SendMessageW, WM_CLOSE,
        WM_COPYDATA, WM_DESTROY, WM_TIMER,
    };

    match msg {
        WM_TIMER if wparam.0 == 1 => {
            unsafe {
                let _ = KillTimer(hwnd, 1);
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_COPYDATA => {
            // 1. Capture live tray metadata if this is a Shell_NotifyIcon packet
            let cds = lparam.0 as *const COPYDATASTRUCT;
            if !cds.is_null() {
                let cds_ref = unsafe { &*cds };
                if cds_ref.dwData == 1
                    && !cds_ref.lpData.is_null()
                    && (cds_ref.cbData as usize) >= std::mem::size_of::<ShellTrayWireHeader>()
                {
                    let hdr = unsafe { &*(cds_ref.lpData as *const ShellTrayWireHeader) };
                    if hdr.signature == SHELLTRAY_SIGNATURE {
                        record_tray_packet(hdr, cds_ref.lpData as *const u8, cds_ref.cbData as usize);
                    }
                }
            }

            // 2. Always forward verbatim to Explorer's real Shell_TrayWnd so Windows stays 100% intact
            let real = REAL_EXPLORER_TRAY.load(std::sync::atomic::Ordering::Acquire);
            if real != 0 && real != hwnd.0 as isize {
                return unsafe { SendMessageW(HWND(real as *mut _), msg, wparam, lparam) };
            }
            LRESULT(1)
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn record_tray_packet(hdr: &ShellTrayWireHeader, raw: *const u8, len: usize) {
    let app_hwnd = (hdr.hwnd as i32) as isize;
    let uid = hdr.uid;
    if app_hwnd == 0 {
        return;
    }

    let Ok(mut map) = tray_store().lock() else {
        return;
    };

    if hdr.dw_message == NIM_DELETE {
        map.remove(&(app_hwnd, uid));
        return;
    }

    let tip = if (hdr.u_flags & NIF_TIP) != 0 && len >= 32 + 256 {
        let slice = unsafe { std::slice::from_raw_parts(raw.add(32) as *const u16, 128) };
        let nul = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..nul]).trim().to_string())
    } else {
        None
    };

    let version_opt = if hdr.dw_message == NIM_SETVERSION && len >= 812 {
        let v = unsafe { *(raw.add(808) as *const u32) };
        Some(v)
    } else {
        None
    };

    let entry = map.entry((app_hwnd, uid)).or_insert_with(|| {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(HWND(app_hwnd as *mut _), Some(&mut pid));
        }
        let exe_path = if pid != 0 {
            query_process_path(pid).unwrap_or_default()
        } else {
            String::new()
        };
        let app_key = Path::new(&exe_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        LiveTrayRecord {
            hwnd: app_hwnd,
            uid,
            callback_msg: 0,
            version: 0,
            tip: String::new(),
            app_key,
            exe_path,
            pid,
        }
    });

    if (hdr.u_flags & NIF_MESSAGE) != 0 && hdr.u_callback_message != 0 {
        entry.callback_msg = hdr.u_callback_message;
    }
    if let Some(t) = tip {
        if !t.is_empty() {
            entry.tip = t;
        }
    }
    if let Some(v) = version_opt {
        entry.version = v;
    }
    let _ = (NIM_ADD, NIM_MODIFY);
}

/// Sends a real Windows `Shell_NotifyIcon` right-click or left-click callback directly to
/// the application's own tray window (`hWnd`), causing the app itself to open its authentic
/// native Windows context menu right at `(cursor_x, cursor_y)`!
pub fn send_real_tray_click(
    app_key: &str,
    app_name: &str,
    right_click: bool,
    cursor_x: i32,
    cursor_y: i32,
) -> bool {
    use windows::Win32::Foundation::WPARAM;
    use windows::Win32::UI::WindowsAndMessaging::{
        AllowSetForegroundWindow, IsWindow, PostMessageW, SetForegroundWindow, WM_CONTEXTMENU,
        WM_LBUTTONDOWN, WM_LBUTTONUP, WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    let target = app_key.to_ascii_lowercase();
    let stem = target.trim_end_matches(".exe");
    let name_lower = app_name.trim().to_ascii_lowercase();
    let rec = {
        let Ok(mut map) = tray_store().lock() else {
            return false;
        };
        // Prune dead HWNDs
        map.retain(|(h, _), _| unsafe { IsWindow(HWND(*h as *mut _)).as_bool() });
        map.values()
            .find(|r| {
                r.callback_msg != 0
                    && (r.app_key == target
                        || (!stem.is_empty()
                            && r.tip.to_ascii_lowercase().contains(stem))
                        || (!name_lower.is_empty()
                            && r.tip.to_ascii_lowercase().contains(&name_lower)))
            })
            .cloned()
    };

    let Some(rec) = rec else {
        return false;
    };

    let app_hwnd = HWND(rec.hwnd as *mut _);
    unsafe {
        if rec.pid != 0 {
            let _ = AllowSetForegroundWindow(rec.pid);
        }
        let _ = SetForegroundWindow(app_hwnd);

        let pack_u32 = |lo: u16, hi: u16| -> usize { ((hi as usize) << 16) | (lo as usize) };

        if rec.version >= 4 {
            // NOTIFYICON_VERSION_4 protocol: wParam = MAKEWPARAM(x, y), lParam = MAKELPARAM(event, uID)
            let wp = WPARAM(pack_u32(cursor_x as i16 as u16, cursor_y as i16 as u16));
            let uid16 = (rec.uid & 0xFFFF) as u16;
            if right_click {
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(WM_RBUTTONDOWN as u16, uid16) as isize),
                );
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(WM_RBUTTONUP as u16, uid16) as isize),
                );
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(WM_CONTEXTMENU as u16, uid16) as isize),
                );
            } else {
                const NIN_SELECT: u16 = 0x0400;
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(WM_LBUTTONDOWN as u16, uid16) as isize),
                );
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(WM_LBUTTONUP as u16, uid16) as isize),
                );
                let _ = PostMessageW(
                    app_hwnd,
                    rec.callback_msg,
                    wp,
                    LPARAM(pack_u32(NIN_SELECT, uid16) as isize),
                );
            }
        } else {
            // Legacy protocol: wParam = uID, lParam = mouse message
            let wp = WPARAM(rec.uid as usize);
            if right_click {
                let _ = PostMessageW(app_hwnd, rec.callback_msg, wp, LPARAM(WM_RBUTTONDOWN as isize));
                let _ = PostMessageW(app_hwnd, rec.callback_msg, wp, LPARAM(WM_RBUTTONUP as isize));
                let _ = PostMessageW(app_hwnd, rec.callback_msg, wp, LPARAM(WM_CONTEXTMENU as isize));
            } else {
                let _ = PostMessageW(app_hwnd, rec.callback_msg, wp, LPARAM(WM_LBUTTONDOWN as isize));
                let _ = PostMessageW(app_hwnd, rec.callback_msg, wp, LPARAM(WM_LBUTTONUP as isize));
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_known_folder_guids() {
        let resolved =
            resolve_known_folder_path("{6D809377-6AF0-444B-8957-A3773F02200E}\\App\\app.exe");
        assert!(resolved.ends_with("\\App\\app.exe"));
        assert!(!resolved.contains('{'));
    }
}
