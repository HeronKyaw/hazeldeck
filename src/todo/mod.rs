use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::Write;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tracing::warn;
use windows::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::core::PCWSTR;

pub const TODO_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoPriority {
    Low,
    #[default]
    Normal,
    High,
}

impl TodoPriority {
    pub const fn cycle(self) -> Self {
        match self {
            Self::Low => Self::Normal,
            Self::Normal => Self::High,
            Self::High => Self::Low,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Low => "Low",
            Self::Normal => "Normal",
            Self::High => "High",
        }
    }

    pub const fn sort_rank(self) -> u8 {
        match self {
            Self::High => 0,
            Self::Normal => 1,
            Self::Low => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TodoFilter {
    #[default]
    All,
    Active,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub completed: bool,
    #[serde(default)]
    pub priority: TodoPriority,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_date: Option<String>,
    #[serde(default)]
    pub created_date: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TodoStore {
    pub schema_version: u32,
    pub next_id: u64,
    pub items: Vec<TodoItem>,
}

impl Default for TodoStore {
    fn default() -> Self {
        Self {
            schema_version: TODO_SCHEMA_VERSION,
            next_id: 1,
            items: Vec::new(),
        }
    }
}

/// Resolves `%APPDATA%\HazelDeck\todos.toml` alongside `config.toml`.
pub fn todo_path_for_config(config_file: &Path) -> PathBuf {
    match config_file.parent() {
        Some(dir) => dir.join("todos.toml"),
        None => PathBuf::from("todos.toml"),
    }
}

pub fn today_date_key() -> String {
    let st = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02}", st.wYear, st.wMonth, st.wDay)
}

impl TodoStore {
    pub fn load_or_default(path: &Path) -> Self {
        if !path.exists() {
            return Self::default();
        }
        match fs::read_to_string(path) {
            Ok(raw) => match toml::from_str::<Self>(&raw) {
                Ok(mut store) => {
                    store.normalize();
                    store
                }
                Err(err) => {
                    warn!(path = %path.display(), error = %err, "failed to parse todos.toml; using empty store");
                    Self::default()
                }
            },
            Err(err) => {
                warn!(path = %path.display(), error = %err, "failed to read todos.toml; using empty store");
                Self::default()
            }
        }
    }

    pub fn save_atomic(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create_dir_all: {e}"))?;
        }
        let serialized =
            toml::to_string_pretty(self).map_err(|e| format!("serialize todos.toml: {e}"))?;
        let tmp_path = path.with_extension("toml.tmp");
        {
            let mut f = File::create(&tmp_path).map_err(|e| format!("create tmp: {e}"))?;
            f.write_all(serialized.as_bytes())
                .map_err(|e| format!("write tmp: {e}"))?;
            f.sync_all().map_err(|e| format!("sync tmp: {e}"))?;
        }
        let src_w = to_wide_null(tmp_path.as_os_str());
        let dst_w = to_wide_null(path.as_os_str());
        unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            )
            .map_err(|e| format!("MoveFileExW: {e}"))?;
        }
        Ok(())
    }

    fn normalize(&mut self) {
        if self.schema_version == 0 {
            self.schema_version = TODO_SCHEMA_VERSION;
        }
        let max_id = self.items.iter().map(|i| i.id).max().unwrap_or(0);
        if self.next_id <= max_id {
            self.next_id = max_id + 1;
        }
        self.items.retain(|i| !i.title.trim().is_empty());
    }

    pub fn add_item(
        &mut self,
        title: String,
        priority: TodoPriority,
        due_date: Option<String>,
    ) -> Option<u64> {
        let trimmed = title.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        self.items.push(TodoItem {
            id,
            title: trimmed,
            completed: false,
            priority,
            due_date: due_date
                .map(|d| d.trim().to_string())
                .filter(|d| !d.is_empty()),
            created_date: today_date_key(),
        });
        Some(id)
    }

    pub fn toggle_item(&mut self, id: u64) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.completed = !item.completed;
            true
        } else {
            false
        }
    }

    pub fn cycle_priority(&mut self, id: u64) -> bool {
        if let Some(item) = self.items.iter_mut().find(|i| i.id == id) {
            item.priority = item.priority.cycle();
            true
        } else {
            false
        }
    }

    pub fn delete_item(&mut self, id: u64) -> bool {
        let before = self.items.len();
        self.items.retain(|i| i.id != id);
        self.items.len() != before
    }

    pub fn clear_completed(&mut self) -> usize {
        let before = self.items.len();
        self.items.retain(|i| !i.completed);
        before - self.items.len()
    }

    pub fn active_count(&self) -> usize {
        self.items.iter().filter(|i| !i.completed).count()
    }

    pub fn completed_count(&self) -> usize {
        self.items.iter().filter(|i| i.completed).count()
    }

    pub fn filtered_items(&self, filter: TodoFilter) -> Vec<&TodoItem> {
        let mut list: Vec<&TodoItem> = self
            .items
            .iter()
            .filter(|item| match filter {
                TodoFilter::All => true,
                TodoFilter::Active => !item.completed,
                TodoFilter::Done => item.completed,
            })
            .collect();
        list.sort_by(|a, b| {
            a.completed
                .cmp(&b.completed)
                .then_with(|| a.priority.sort_rank().cmp(&b.priority.sort_rank()))
                .then_with(|| b.id.cmp(&a.id))
        });
        list
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn todo_crud_priority_filter_and_roundtrip() {
        let dir = std::env::temp_dir().join(format!("hazeldeck_todo_test_{}", std::process::id()));
        let path = dir.join("todos.toml");

        let mut store = TodoStore::default();
        assert_eq!(store.add_item("   ".into(), TodoPriority::Normal, None), None);

        let id1 = store
            .add_item("Ship v1.1".into(), TodoPriority::High, Some("2026-12-31".into()))
            .unwrap();
        let id2 = store
            .add_item("Write docs".into(), TodoPriority::Low, None)
            .unwrap();
        let id3 = store
            .add_item("Fix bug".into(), TodoPriority::Normal, None)
            .unwrap();

        assert_eq!(store.active_count(), 3);
        let ordered = store.filtered_items(TodoFilter::All);
        assert_eq!(ordered[0].id, id1);
        assert_eq!(ordered[1].id, id3);
        assert_eq!(ordered[2].id, id2);

        assert!(store.toggle_item(id1));
        assert_eq!(store.active_count(), 2);
        assert_eq!(store.completed_count(), 1);
        assert_eq!(store.filtered_items(TodoFilter::Done).len(), 1);
        assert_eq!(store.filtered_items(TodoFilter::Active).len(), 2);

        assert!(store.cycle_priority(id2));
        assert_eq!(
            store.items.iter().find(|i| i.id == id2).unwrap().priority,
            TodoPriority::Normal
        );

        store.save_atomic(&path).expect("save todos.toml");
        let reloaded = TodoStore::load_or_default(&path);
        assert_eq!(reloaded.items.len(), 3);
        assert_eq!(reloaded.active_count(), 2);

        assert_eq!(store.clear_completed(), 1);
        assert_eq!(store.items.len(), 2);
        assert!(store.delete_item(id3));
        assert_eq!(store.items.len(), 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
