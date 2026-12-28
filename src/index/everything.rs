//! Zero-dependency Voidtools Everything IPC client over Win32 `WM_COPYDATA`.
//!
//! Queries a running Everything instance with a bounded timeout (150ms) and
//! returns `None` when Everything is not running so the caller can seamlessly
//! fall back to HazelDeck's built-in file index.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::mem::size_of;
use std::os::windows::ffi::OsStrExt;
use std::sync::Once;

use tracing::debug;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW, RegisterClassW, SMTO_ABORTIFHUNG,
    SendMessageTimeoutW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_COPYDATA, WNDCLASSW,
};
use windows::core::w;

const EVERYTHING_IPC_COPYDATAQUERYW: usize = 2;
const EVERYTHING_IPC_REPLY_ID: u32 = 0xA0AD_0C11;
const EVERYTHING_TIMEOUT_MS: u32 = 150;

#[derive(Debug, Clone)]
pub struct EverythingHit {
    pub name: String,
    pub full_path: String,
}

#[repr(C)]
struct EverythingIpcQueryHeader {
    reply_hwnd: u32,
    reply_copydata_message: u32,
    search_flags: u32,
    offset: u32,
    max_results: u32,
}

#[repr(C)]
struct EverythingIpcListHeader {
    totfolders: u32,
    totfiles: u32,
    totitems: u32,
    numfolders: u32,
    numfiles: u32,
    numitems: u32,
    offset: u32,
}

#[repr(C)]
struct EverythingIpcItem {
    flags: u32,
    filename_offset: u32,
    path_offset: u32,
}

thread_local! {
    static REPLY_RESULTS: RefCell<Option<Vec<EverythingHit>>> = const { RefCell::new(None) };
}

static REGISTER_CLASS: Once = Once::new();

/// Returns `true` if the Voidtools Everything IPC window is currently present.
pub fn is_everything_running() -> bool {
    unsafe {
        FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None)
            .map(|h| !h.0.is_null())
            .unwrap_or(false)
    }
}

/// Queries a running Voidtools Everything instance for up to `max_results` items matching `query`.
/// Returns `None` if Everything is not running, times out, or fails to reply.
pub fn query_everything(query: &str, max_results: usize) -> Option<Vec<EverythingHit>> {
    let trimmed = query.trim();
    if trimmed.is_empty() || max_results == 0 {
        return Some(Vec::new());
    }

    let target_hwnd = unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), None).ok()? };
    if target_hwnd.0.is_null() {
        return None;
    }

    let reply_hwnd = create_reply_window()?;
    REPLY_RESULTS.with(|cell| {
        *cell.borrow_mut() = None;
    });

    // Build EVERYTHING_IPC_QUERYW header + UTF-16 null-terminated query string.
    let wide_query: Vec<u16> = OsStr::new(trimmed)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let header = EverythingIpcQueryHeader {
        reply_hwnd: (reply_hwnd.0 as usize) as u32,
        reply_copydata_message: EVERYTHING_IPC_REPLY_ID,
        search_flags: 0,
        offset: 0,
        max_results: max_results.min(64) as u32,
    };

    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            (&header as *const EverythingIpcQueryHeader).cast::<u8>(),
            size_of::<EverythingIpcQueryHeader>(),
        )
    };
    let query_bytes = unsafe {
        std::slice::from_raw_parts(wide_query.as_ptr().cast::<u8>(), wide_query.len() * 2)
    };

    let mut payload = Vec::with_capacity(header_bytes.len() + query_bytes.len());
    payload.extend_from_slice(header_bytes);
    payload.extend_from_slice(query_bytes);

    let cds = COPYDATASTRUCT {
        dwData: EVERYTHING_IPC_COPYDATAQUERYW,
        cbData: payload.len() as u32,
        lpData: payload.as_mut_ptr().cast(),
    };

    let mut result_val = 0usize;
    let sent = unsafe {
        SendMessageTimeoutW(
            target_hwnd,
            WM_COPYDATA,
            WPARAM(reply_hwnd.0 as usize),
            LPARAM((&cds as *const COPYDATASTRUCT) as isize),
            SMTO_ABORTIFHUNG,
            EVERYTHING_TIMEOUT_MS,
            Some(&mut result_val),
        )
    };

    unsafe {
        let _ = DestroyWindow(reply_hwnd);
    }

    if sent.0 == 0 {
        debug!("Everything IPC SendMessageTimeoutW timed out or failed");
        return None;
    }

    REPLY_RESULTS.with(|cell| cell.borrow_mut().take())
}

fn create_reply_window() -> Option<HWND> {
    let hinstance = unsafe { GetModuleHandleW(None).ok()? };
    let class_name = w!("HazelDeck_EverythingReply");
    REGISTER_CLASS.call_once(|| unsafe {
        let wc = WNDCLASSW {
            lpfnWndProc: Some(reply_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);
    });

    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class_name,
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            HWND::default(),
            None,
            hinstance,
            None,
        )
        .ok()
    }
}

unsafe extern "system" fn reply_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_COPYDATA && lparam.0 != 0 {
        let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
        if cds.dwData == EVERYTHING_IPC_REPLY_ID as usize
            && !cds.lpData.is_null()
            && (cds.cbData as usize) >= size_of::<EverythingIpcListHeader>()
        {
            let buf = unsafe {
                std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize)
            };
            let hits = parse_everything_list(buf);
            REPLY_RESULTS.with(|cell| {
                *cell.borrow_mut() = Some(hits);
            });
            return LRESULT(1);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn parse_everything_list(buf: &[u8]) -> Vec<EverythingHit> {
    if buf.len() < size_of::<EverythingIpcListHeader>() {
        return Vec::new();
    }
    let header = unsafe { &*(buf.as_ptr().cast::<EverythingIpcListHeader>()) };
    let num_items = (header.numitems as usize).min(64);
    let items_start = size_of::<EverythingIpcListHeader>();
    let items_end = items_start.saturating_add(num_items * size_of::<EverythingIpcItem>());
    if items_end > buf.len() {
        return Vec::new();
    }

    let mut out = Vec::with_capacity(num_items);
    for idx in 0..num_items {
        let off = items_start + idx * size_of::<EverythingIpcItem>();
        let item = unsafe { &*(buf.as_ptr().add(off).cast::<EverythingIpcItem>()) };
        let name = read_wide_z(buf, item.filename_offset as usize);
        let dir = read_wide_z(buf, item.path_offset as usize);
        if name.is_empty() {
            continue;
        }
        let full_path = if dir.is_empty() {
            name.clone()
        } else if dir.ends_with('\\') {
            format!("{dir}{name}")
        } else {
            format!("{dir}\\{name}")
        };
        out.push(EverythingHit { name, full_path });
    }
    out
}

fn read_wide_z(buf: &[u8], byte_offset: usize) -> String {
    if byte_offset >= buf.len() {
        return String::new();
    }
    let mut units = Vec::new();
    let mut pos = byte_offset;
    while pos + 1 < buf.len() {
        let code = u16::from_le_bytes([buf[pos], buf[pos + 1]]);
        if code == 0 {
            break;
        }
        units.push(code);
        pos += 2;
    }
    String::from_utf16_lossy(&units)
}
