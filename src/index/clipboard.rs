use std::collections::VecDeque;
use std::sync::Mutex;

const MAX_CLIPBOARD_HISTORY: usize = 30;
const MAX_CLIPBOARD_ENTRY_CHARS: usize = 2048;

#[derive(Debug, Clone)]
pub struct ClipboardEntry {
    pub text: String,
    pub preview: String,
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
        // Deduplicate: move to front if already present
        if let Some(pos) = hist.iter().position(|e| e.text == stored) {
            hist.remove(pos);
        }
        hist.push_front(ClipboardEntry {
            text: stored,
            preview,
        });
        while hist.len() > MAX_CLIPBOARD_HISTORY {
            hist.pop_back();
        }
    }
}

/// Returns recent clipboard entries matching an optional case-insensitive filter.
pub fn query_clipboard_history(filter: &str, max_items: usize) -> Vec<ClipboardEntry> {
    let q = filter.trim().to_ascii_lowercase();
    let Ok(hist) = CLIPBOARD_HISTORY.lock() else {
        return Vec::new();
    };
    hist.iter()
        .filter(|e| q.is_empty() || e.text.to_ascii_lowercase().contains(&q))
        .take(max_items)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_deduplicates_and_queries_clipboard() {
        record_clipboard_text("hello world".to_string());
        record_clipboard_text("rust hazeldeck".to_string());
        record_clipboard_text("hello world".to_string());

        let items = query_clipboard_history("", 5);
        assert!(items.len() >= 2);
        assert_eq!(items[0].text, "hello world");

        let filtered = query_clipboard_history("hazeldeck", 5);
        assert!(filtered.iter().any(|e| e.text == "rust hazeldeck"));
    }
}
