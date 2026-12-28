/// App-grouped Most Recently Used (MRU) + stable-order tracker.
/// - `groups()` returns MRU order (for Top Bar active app and `Alt+Tab` switcher).
/// - `groups_stable()` returns stable first-seen order (for Dock icons so they never jump on click).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppGroup {
    pub app_key: String,
    /// Windows belonging to this app, ordered most-recently-focused first.
    pub windows: Vec<isize>,
}

#[derive(Debug, Default)]
pub struct MruAppTracker {
    groups: Vec<AppGroup>,
    stable_order: Vec<String>,
}

impl MruAppTracker {
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            stable_order: Vec::new(),
        }
    }

    /// Returns app groups in Most Recently Used order.
    pub fn groups(&self) -> &[AppGroup] {
        &self.groups
    }

    /// Returns app groups in stable first-seen order (for Dock).
    pub fn groups_stable(&self) -> Vec<&AppGroup> {
        self.stable_order
            .iter()
            .filter_map(|key| self.groups.iter().find(|g| &g.app_key == key))
            .collect()
    }

    pub fn active_app_key(&self) -> Option<&str> {
        self.groups.first().map(|g| g.app_key.as_str())
    }

    /// Registers a window without promoting its app group to the front of MRU.
    pub fn upsert_window(&mut self, hwnd: isize, app_key: &str) {
        if let Some(group) = self.groups.iter_mut().find(|g| g.app_key == app_key) {
            if !group.windows.contains(&hwnd) {
                group.windows.push(hwnd);
            }
        } else {
            self.groups.push(AppGroup {
                app_key: app_key.to_string(),
                windows: vec![hwnd],
            });
            if !self.stable_order.iter().any(|k| k == app_key) {
                self.stable_order.push(app_key.to_string());
            }
        }
    }

    /// Promotes both the app group and the specific window to index 0 (MRU head)
    /// without altering `stable_order`.
    pub fn focus_window(&mut self, hwnd: isize, app_key: &str) {
        for g in &mut self.groups {
            if g.app_key != app_key {
                g.windows.retain(|&w| w != hwnd);
            }
        }
        self.groups.retain(|g| !g.windows.is_empty());

        if let Some(pos) = self.groups.iter().position(|g| g.app_key == app_key) {
            let mut group = self.groups.remove(pos);
            group.windows.retain(|&w| w != hwnd);
            group.windows.insert(0, hwnd);
            self.groups.insert(0, group);
        } else {
            self.groups.insert(
                0,
                AppGroup {
                    app_key: app_key.to_string(),
                    windows: vec![hwnd],
                },
            );
            if !self.stable_order.iter().any(|k| k == app_key) {
                self.stable_order.push(app_key.to_string());
            }
        }

        self.prune_stable_order();
    }

    /// Removes a window and prunes its app group if no windows remain.
    pub fn remove_window(&mut self, hwnd: isize) {
        for g in &mut self.groups {
            g.windows.retain(|&w| w != hwnd);
        }
        self.groups.retain(|g| !g.windows.is_empty());
        self.prune_stable_order();
    }

    fn prune_stable_order(&mut self) {
        self.stable_order
            .retain(|key| self.groups.iter().any(|g| &g.app_key == key));
    }

    /// Reorders an unpinned running app within the Dock's unpinned section,
    /// ignoring any pinned app keys that are also present in `stable_order`.
    pub fn reorder_stable_unpinned(
        &mut self,
        app_key: &str,
        target_unpinned_index: usize,
        pinned_keys: &[String],
    ) {
        let is_pinned = |k: &str| pinned_keys.iter().any(|p| p.eq_ignore_ascii_case(k));
        let mut unpinned: Vec<String> = self
            .stable_order
            .iter()
            .filter(|k| !is_pinned(k))
            .cloned()
            .collect();

        let Some(old_pos) = unpinned.iter().position(|k| k == app_key) else {
            return;
        };
        let mut insert_at = target_unpinned_index;
        if old_pos < insert_at {
            insert_at = insert_at.saturating_sub(1);
        }
        let item = unpinned.remove(old_pos);
        let clamped = insert_at.min(unpinned.len());
        unpinned.insert(clamped, item);

        let mut unpinned_iter = unpinned.into_iter();
        for slot in &mut self.stable_order {
            if !is_pinned(slot) {
                if let Some(next_key) = unpinned_iter.next() {
                    *slot = next_key;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mru_groups_reorders_on_focus_and_prunes_empty() {
        let mut mru = MruAppTracker::new();
        mru.upsert_window(10, "code.exe");
        mru.upsert_window(11, "code.exe");
        mru.upsert_window(20, "chrome.exe");
        mru.upsert_window(30, "terminal.exe");

        mru.focus_window(20, "chrome.exe");
        assert_eq!(mru.active_app_key(), Some("chrome.exe"));

        // Stable order for Dock must NOT jump on focus.
        let stable_keys: Vec<&str> = mru
            .groups_stable()
            .iter()
            .map(|g| g.app_key.as_str())
            .collect();
        assert_eq!(stable_keys, vec!["code.exe", "chrome.exe", "terminal.exe"]);

        mru.focus_window(11, "code.exe");
        assert_eq!(mru.active_app_key(), Some("code.exe"));
        assert_eq!(mru.groups()[0].windows, vec![11, 10]);

        mru.remove_window(20);
        assert_eq!(mru.groups().len(), 2);
        let stable_after: Vec<&str> = mru
            .groups_stable()
            .iter()
            .map(|g| g.app_key.as_str())
            .collect();
        assert_eq!(stable_after, vec!["code.exe", "terminal.exe"]);

        mru.remove_window(11);
        mru.remove_window(10);
        assert_eq!(mru.active_app_key(), Some("terminal.exe"));
    }

    #[test]
    fn reorder_unpinned_ignores_interleaved_pinned_apps() {
        let mut mru = MruAppTracker::new();
        mru.upsert_window(1, "pinned_a.exe");
        mru.upsert_window(2, "unpin_1.exe");
        mru.upsert_window(3, "pinned_b.exe");
        mru.upsert_window(4, "unpin_2.exe");
        mru.upsert_window(5, "unpin_3.exe");

        let pinned = vec!["pinned_a.exe".to_string(), "pinned_b.exe".to_string()];

        // Move unpin_1 to the end (unpinned slot 3 -> after unpin_3)
        mru.reorder_stable_unpinned("unpin_1.exe", 3, &pinned);
        let unpinned: Vec<&str> = mru
            .groups_stable()
            .into_iter()
            .map(|g| g.app_key.as_str())
            .filter(|k| !pinned.iter().any(|p| p == k))
            .collect();
        assert_eq!(unpinned, vec!["unpin_2.exe", "unpin_3.exe", "unpin_1.exe"]);

        // Move unpin_1 back to unpinned slot 0 (front of unpinned section)
        mru.reorder_stable_unpinned("unpin_1.exe", 0, &pinned);
        let unpinned: Vec<&str> = mru
            .groups_stable()
            .into_iter()
            .map(|g| g.app_key.as_str())
            .filter(|k| !pinned.iter().any(|p| p == k))
            .collect();
        assert_eq!(unpinned, vec!["unpin_1.exe", "unpin_2.exe", "unpin_3.exe"]);
    }
}
