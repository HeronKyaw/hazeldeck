use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};

const MAX_CLIPBOARD_HISTORY: usize = 30;
const MAX_CLIPBOARD_IMAGES: usize = 6;
const MAX_CLIPBOARD_ENTRY_CHARS: usize = 2048;
const MAX_CLIPBOARD_DIB_BYTES: usize = 8 * 1024 * 1024;
const CF_DIB_FMT: u32 = 8;

static NEXT_CLIP_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
pub enum ClipboardContent {
    Text(String),
    Image {
        #[allow(dead_code)]
        width: u32,
        #[allow(dead_code)]
        height: u32,
        dib: Vec<u8>,
    },
}

#[derive(Debug, Clone)]
pub struct ClipboardEntry {
    pub id: u64,
    pub content: ClipboardContent,
    pub preview: String,
    pub pinned: bool,
}

impl ClipboardEntry {
    pub fn is_image(&self) -> bool {
        matches!(self.content, ClipboardContent::Image { .. })
    }

    pub fn text(&self) -> Option<&str> {
        match &self.content {
            ClipboardContent::Text(s) => Some(s.as_str()),
            ClipboardContent::Image { .. } => None,
        }
    }
}

static CLIPBOARD_HISTORY: Mutex<VecDeque<ClipboardEntry>> = Mutex::new(VecDeque::new());

/// Records a new text snippet captured via `WM_CLIPBOARDUPDATE` (zero polling).
pub fn record_clipboard_text(raw: String) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let stored: String = if raw.chars().count() > MAX_CLIPBOARD_ENTRY_CHARS {
        raw.chars().take(MAX_CLIPBOARD_ENTRY_CHARS).collect()
    } else {
        raw
    };
    let preview: String = stored
        .replace('\r', " ")
        .replace('\n', " ↵ ")
        .trim()
        .chars()
        .take(96)
        .collect();

    if let Ok(mut hist) = CLIPBOARD_HISTORY.lock() {
        let mut was_pinned = false;
        if let Some(pos) = hist.iter().position(|e| e.text() == Some(stored.as_str())) {
            was_pinned = hist[pos].pinned;
            hist.remove(pos);
        }
        let id = NEXT_CLIP_ID.fetch_add(1, Ordering::Relaxed);
        hist.push_front(ClipboardEntry {
            id,
            content: ClipboardContent::Text(stored),
            preview,
            pinned: was_pinned,
        });
        prune_history(&mut hist);
    }
}

/// Records a `CF_DIB` bitmap captured via `WM_CLIPBOARDUPDATE` (bounded by count & byte size).
pub fn record_clipboard_dib(dib: Vec<u8>) {
    if dib.len() < 40 || dib.len() > MAX_CLIPBOARD_DIB_BYTES {
        return;
    }
    // Parse BITMAPINFOHEADER width (offset 4..8) and height (offset 8..12)
    let width = i32::from_le_bytes([dib[4], dib[5], dib[6], dib[7]]).unsigned_abs();
    let height = i32::from_le_bytes([dib[8], dib[9], dib[10], dib[11]]).unsigned_abs();
    if width == 0 || height == 0 {
        return;
    }
    let kb = (dib.len() / 1024).max(1);
    let preview = format!("Image ({width} × {height}, {kb} KB)");

    if let Ok(mut hist) = CLIPBOARD_HISTORY.lock() {
        // Deduplicate by exact byte length + sample bytes
        let mut was_pinned = false;
        if let Some(pos) = hist.iter().position(|e| match &e.content {
            ClipboardContent::Image { dib: existing, .. } => {
                existing.len() == dib.len() && existing == &dib
            }
            _ => false,
        }) {
            was_pinned = hist[pos].pinned;
            hist.remove(pos);
        }

        let id = NEXT_CLIP_ID.fetch_add(1, Ordering::Relaxed);
        hist.push_front(ClipboardEntry {
            id,
            content: ClipboardContent::Image { width, height, dib },
            preview,
            pinned: was_pinned,
        });

        // Cap total image entries (dropping oldest unpinned images first)
        let mut img_count = hist.iter().filter(|e| e.is_image()).count();
        while img_count > MAX_CLIPBOARD_IMAGES {
            if let Some(pos) = hist.iter().rposition(|e| e.is_image() && !e.pinned) {
                hist.remove(pos);
                img_count -= 1;
            } else {
                break;
            }
        }
        prune_history(&mut hist);
    }
}

fn prune_history(hist: &mut VecDeque<ClipboardEntry>) {
    while hist.len() > MAX_CLIPBOARD_HISTORY {
        if let Some(pos) = hist.iter().rposition(|e| !e.pinned) {
            hist.remove(pos);
        } else {
            hist.pop_back();
        }
    }
}

/// Toggles the pinned state of a clipboard entry by `id`. Returns the new pinned state.
pub fn toggle_pin_clipboard(id: u64) -> Option<bool> {
    let mut hist = CLIPBOARD_HISTORY.lock().ok()?;
    let entry = hist.iter_mut().find(|e| e.id == id)?;
    entry.pinned = !entry.pinned;
    Some(entry.pinned)
}

/// Returns the raw `CF_DIB` bytes for an image clipboard entry by `id`.
pub fn get_clipboard_dib(id: u64) -> Option<Vec<u8>> {
    let hist = CLIPBOARD_HISTORY.lock().ok()?;
    let entry = hist.iter().find(|e| e.id == id)?;
    match &entry.content {
        ClipboardContent::Image { dib, .. } => Some(dib.clone()),
        _ => None,
    }
}

/// Returns recent clipboard entries (pinned first, then newest) matching an optional filter.
pub fn query_clipboard_history(filter: &str, max_items: usize) -> Vec<ClipboardEntry> {
    let q = filter.trim().to_ascii_lowercase();
    let Ok(hist) = CLIPBOARD_HISTORY.lock() else {
        return Vec::new();
    };
    let matches_filter = |e: &&ClipboardEntry| {
        if q.is_empty() {
            return true;
        }
        if e.preview.to_ascii_lowercase().contains(&q) {
            return true;
        }
        e.text()
            .map(|t| t.to_ascii_lowercase().contains(&q))
            .unwrap_or(false)
    };
    let pinned = hist.iter().filter(|e| e.pinned).filter(matches_filter);
    let unpinned = hist.iter().filter(|e| !e.pinned).filter(matches_filter);
    pinned.chain(unpinned).take(max_items).cloned().collect()
}

/// Reads a `CF_DIB` bitmap from the Windows clipboard if available and within size limits.
pub fn read_dib_from_clipboard() -> Option<Vec<u8>> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let h = GetClipboardData(CF_DIB_FMT).ok()?;
            let hglobal = windows::Win32::Foundation::HGLOBAL(h.0);
            let size = GlobalSize(hglobal);
            if !(40..=MAX_CLIPBOARD_DIB_BYTES).contains(&size) {
                return None;
            }
            let ptr = GlobalLock(hglobal);
            if ptr.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(ptr as *const u8, size);
            let bytes = slice.to_vec();
            let _ = GlobalUnlock(hglobal);
            Some(bytes)
        })();
        let _ = CloseClipboard();
        result
    }
}

/// Copies raw `CF_DIB` bytes back onto the Windows clipboard.
pub fn write_dib_to_clipboard(dib: &[u8]) -> bool {
    if dib.len() < 40 {
        return false;
    }
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = match GlobalAlloc(GMEM_MOVEABLE, dib.len()) {
            Ok(hglobal) => {
                let ptr = GlobalLock(hglobal);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(dib.as_ptr(), ptr as *mut u8, dib.len());
                    let _ = GlobalUnlock(hglobal);
                    SetClipboardData(CF_DIB_FMT, HANDLE(hglobal.0)).is_ok()
                } else {
                    false
                }
            }
            Err(_) => false,
        };
        let _ = CloseClipboard();
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_deduplicates_pins_and_queries_clipboard() {
        record_clipboard_text("hello world".to_string());
        record_clipboard_text("rust hazeldeck".to_string());
        record_clipboard_text("hello world".to_string());

        let items = query_clipboard_history("", 5);
        assert!(items.len() >= 2);
        assert_eq!(items[0].text(), Some("hello world"));

        let rust_id = items
            .iter()
            .find(|e| e.text() == Some("rust hazeldeck"))
            .unwrap()
            .id;
        assert_eq!(toggle_pin_clipboard(rust_id), Some(true));

        let after_pin = query_clipboard_history("", 5);
        assert_eq!(after_pin[0].id, rust_id);
        assert!(after_pin[0].pinned);

        // Unpin to keep global test state tidy
        assert_eq!(toggle_pin_clipboard(rust_id), Some(false));
    }

    #[test]
    fn records_image_dib_metadata_safely() {
        let mut fake_dib = vec![0u8; 64];
        fake_dib[0..4].copy_from_slice(&40u32.to_le_bytes());
        fake_dib[4..8].copy_from_slice(&320i32.to_le_bytes());
        fake_dib[8..12].copy_from_slice(&240i32.to_le_bytes());
        record_clipboard_dib(fake_dib);

        let imgs = query_clipboard_history("320", 5);
        assert!(imgs.iter().any(|e| e.is_image() && e.preview.contains("320 × 240")));
    }
}
