use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, bounded};
use tracing::{debug, info};

use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, FOLDERID_Desktop, FOLDERID_PublicDesktop, IEnumShellItems,
    IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem, SHGetKnownFolderPath,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_NORMALDISPLAY,
};
use windows::core::w;

use crate::config::{Config, FileIndexProvider};
use crate::ipc::{EventBus, ShellEvent};

use super::actions::{SYSTEM_ACTIONS, SystemActionKind};
use super::math::evaluate_math;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchItemKind {
    App,
    File,
    Math { result: String },
    SystemAction(SystemActionKind),
    Clipboard { id: u64, text: String, pinned: bool },
    ClipboardImage { id: u64, pinned: bool },
    Emoji { glyph: String },
    SwitchWindow { hwnd: isize },
    WebSearch { url: String },
    ShellCommand { command: String },
    AddTodo { title: String },
}

/// Lightweight snapshot of open top-level windows `(hwnd, title, app_name)` synced from `ShellState`
/// so Spotlight can jump straight to any open window without Win32 calls during search.
fn open_windows_store() -> &'static Mutex<Vec<(isize, String, String)>> {
    static STORE: OnceLock<Mutex<Vec<(isize, String, String)>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn update_open_windows_snapshot(windows: Vec<(isize, String, String)>) {
    if let Ok(mut guard) = open_windows_store().lock() {
        *guard = windows;
    }
}

const EMOJI_TABLE: &[(&str, &str, &str)] = &[
    ("😀", "grinning smile happy", "Grinning Face"),
    ("😂", "joy laugh lol tears", "Face with Tears of Joy"),
    ("😊", "blush smile warm", "Smiling Face"),
    ("😍", "heart eyes love", "Heart Eyes"),
    ("🤔", "thinking hmm wonder", "Thinking Face"),
    ("😎", "cool sunglasses", "Smiling Face with Sunglasses"),
    ("🥳", "party celebrate birthday", "Partying Face"),
    ("😭", "cry sad sob", "Loudly Crying Face"),
    ("🔥", "fire hot lit flame", "Fire"),
    ("✨", "sparkles magic shine", "Sparkles"),
    ("🚀", "rocket launch ship deploy", "Rocket"),
    ("🎉", "tada party confetti celebrate", "Party Popper"),
    ("❤️", "heart red love", "Red Heart"),
    ("👍", "thumbsup yes ok approve like", "Thumbs Up"),
    ("👎", "thumbsdown no dislike", "Thumbs Down"),
    ("👏", "clap applause bravo", "Clapping Hands"),
    ("🙏", "pray thanks please", "Folded Hands"),
    ("👋", "wave hello hi bye", "Waving Hand"),
    ("🤝", "handshake deal agree", "Handshake"),
    ("👀", "eyes look watch review", "Eyes"),
    ("🧠", "brain smart idea think", "Brain"),
    ("💡", "bulb idea tip light", "Light Bulb"),
    ("⚡", "zap lightning fast bolt", "High Voltage"),
    ("⭐", "star favorite", "Star"),
    ("🌟", "glowing star", "Glowing Star"),
    ("✅", "check done ok yes green", "Check Mark Button"),
    ("❌", "cross x no error cancel", "Cross Mark"),
    ("⚠️", "warning alert caution", "Warning"),
    ("❗", "exclamation important", "Exclamation Mark"),
    ("❓", "question help", "Question Mark"),
    ("📌", "pin pushpin tack", "Pushpin"),
    ("📎", "paperclip attach", "Paperclip"),
    ("📝", "memo note edit write", "Memo"),
    ("📁", "folder dir directory", "File Folder"),
    ("🔍", "search find magnifier", "Magnifying Glass"),
    ("🔒", "lock secure private", "Locked"),
    ("🔑", "key password auth", "Key"),
    ("⚙️", "gear settings config", "Gear"),
    ("🛠️", "tools build fix wrench", "Hammer and Wrench"),
    ("🐛", "bug issue defect", "Bug"),
    ("🧪", "test lab experiment", "Test Tube"),
    ("📦", "package box release", "Package"),
    ("🎯", "target goal bullseye", "Direct Hit"),
    ("🏆", "trophy win award", "Trophy"),
    ("⏱️", "timer stopwatch clock", "Stopwatch"),
    ("📅", "calendar date schedule", "Calendar"),
    ("☕", "coffee cafe break", "Hot Beverage"),
    ("🎵", "music note audio", "Musical Note"),
    ("📷", "camera photo screenshot", "Camera"),
    ("🎥", "video record movie", "Movie Camera"),
    ("💻", "laptop computer dev code", "Laptop"),
    ("🌐", "globe web internet", "Globe"),
    ("→", "arrow right next", "Right Arrow"),
    ("←", "arrow left back prev", "Left Arrow"),
    ("↑", "arrow up", "Up Arrow"),
    ("↓", "arrow down", "Down Arrow"),
    ("↔", "arrow both left right", "Left Right Arrow"),
    ("✓", "check tick yes", "Check Mark"),
    ("✗", "cross x ballot", "Ballot X"),
    ("•", "bullet dot", "Bullet"),
    ("—", "emdash dash long", "Em Dash"),
    ("…", "ellipsis dots", "Horizontal Ellipsis"),
    ("©", "copyright copy", "Copyright"),
    ("™", "trademark tm", "Trade Mark"),
    ("®", "registered reg", "Registered"),
    ("°", "degree deg temp", "Degree Sign"),
    ("±", "plusminus pm", "Plus-Minus"),
    ("×", "multiply times mult", "Multiplication Sign"),
    ("÷", "divide div", "Division Sign"),
    ("≠", "neq notequal", "Not Equal"),
    ("≤", "leq less equal", "Less-Than or Equal"),
    ("≥", "geq greater equal", "Greater-Than or Equal"),
    ("≈", "approx about", "Almost Equal"),
    ("∞", "infinity inf", "Infinity"),
    ("€", "euro eur currency", "Euro Sign"),
    ("£", "pound gbp currency", "Pound Sign"),
    ("¥", "yen jpy currency", "Yen Sign"),
    ("⌘", "cmd command mac", "Command Key"),
    ("⌥", "opt option alt", "Option Key"),
    ("⇧", "shift", "Shift Key"),
    ("¯\\_(ツ)_/¯", "shrug dunno kaomoji", "Shrug Kaomoji"),
    ("(╯°□°)╯︵ ┻━┻", "tableflip flip angry kaomoji", "Table Flip"),
];

fn search_emojis(filter: &str, max_items: usize) -> Vec<SearchItem> {
    let q = filter.trim().to_ascii_lowercase();
    EMOJI_TABLE
        .iter()
        .filter_map(|&(glyph, keywords, name)| {
            let score = if q.is_empty() {
                100
            } else if name.to_ascii_lowercase().contains(&q) {
                400
            } else if keywords.split_whitespace().any(|k| k.starts_with(&q)) {
                350
            } else if keywords.contains(&q) {
                200
            } else {
                return None;
            };
            Some(SearchItem {
                title: format!("{glyph}  {name}"),
                subtitle: format!("Emoji & Symbol · {keywords}"),
                target_path: glyph.to_string(),
                kind: SearchItemKind::Emoji {
                    glyph: glyph.to_string(),
                },
                score: 14_000 + score,
            })
        })
        .take(max_items)
        .collect()
}

#[derive(Debug, Clone)]
pub struct SearchItem {
    pub title: String,
    pub subtitle: String,
    pub target_path: String,
    pub kind: SearchItemKind,
    pub score: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppCategory {
    Apps,
    Dev,
    Games,
    Media,
    System,
}

#[allow(dead_code)]
impl AppCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Apps => "Apps",
            Self::Dev => "Dev",
            Self::Games => "Games",
            Self::Media => "Media",
            Self::System => "System",
        }
    }
}

#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct IndexedApp {
    pub name: String,
    pub name_lower: String,
    pub path: String,
    pub app_key: String,
    pub category: AppCategory,
}

#[derive(Debug, Clone)]
struct IndexedEntry {
    name: String,
    name_lower: String,
    path: String,
}

fn to_indexed_apps(entries: &[IndexedEntry]) -> Vec<IndexedApp> {
    entries
        .iter()
        .map(|e| {
            let app_key = Path::new(&e.path)
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_else(|| e.name_lower.clone());
            let category = classify_app(&e.name_lower, &e.path);
            IndexedApp {
                name: e.name.clone(),
                name_lower: e.name_lower.clone(),
                path: e.path.clone(),
                app_key,
                category,
            }
        })
        .collect()
}

pub enum IndexCommand {
    Query {
        query_id: u64,
        text: String,
    },
    UpdateConfig(Box<Config>),
    Rescan,
    Shutdown,
}

/// Background service owning Start Menu app index + bounded, throttled file index.
pub struct IndexService {
    tx: Option<Sender<IndexCommand>>,
    thread: Option<JoinHandle<()>>,
}

impl IndexService {
    pub fn start(bus: EventBus, config: Config) -> Self {
        let (tx, rx) = bounded::<IndexCommand>(64);
        let handle = thread::Builder::new()
            .name("hazeldeck-indexer".to_string())
            .spawn(move || index_worker_loop(bus, rx, config))
            .expect("failed to spawn index worker");

        Self {
            tx: Some(tx),
            thread: Some(handle),
        }
    }

    pub fn query(&self, query_id: u64, text: String) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(IndexCommand::Query { query_id, text });
        }
    }

    pub fn update_config(&self, config: Config) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(IndexCommand::UpdateConfig(Box::new(config)));
        }
    }

    #[allow(dead_code)]
    pub fn rescan(&self) {
        if let Some(tx) = &self.tx {
            let _ = tx.try_send(IndexCommand::Rescan);
        }
    }
}

impl Drop for IndexService {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.try_send(IndexCommand::Shutdown);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn index_worker_loop(bus: EventBus, rx: Receiver<IndexCommand>, mut config: Config) {
    let mut apps = scan_start_menu_apps();
    let mut files = scan_configured_files(&config);
    let mut last_scan = Instant::now();

    bus.emit(ShellEvent::AppIndexUpdated(to_indexed_apps(&apps)));

    info!(
        apps = apps.len(),
        files = files.len(),
        "Search index ready"
    );

    loop {
        let rescan_interval =
            Duration::from_secs((config.search.file_index.rescan_interval_mins.max(5) as u64) * 60);

        match rx.recv_timeout(Duration::from_secs(30)) {
            Ok(first_cmd) => {
                // Coalesce rapid typing bursts: keep only the latest Query in the queue.
                let mut latest_query: Option<(u64, String)> = None;
                let mut needs_rescan = false;
                let mut should_exit = false;

                let mut batch = vec![first_cmd];
                while let Ok(next) = rx.try_recv() {
                    batch.push(next);
                }

                for cmd in batch {
                    match cmd {
                        IndexCommand::Shutdown => {
                            should_exit = true;
                            break;
                        }
                        IndexCommand::Query { query_id, text } => {
                            latest_query = Some((query_id, text));
                        }
                        IndexCommand::UpdateConfig(new_cfg) => {
                            config = *new_cfg;
                            needs_rescan = true;
                        }
                        IndexCommand::Rescan => {
                            needs_rescan = true;
                        }
                    }
                }

                if should_exit {
                    break;
                }

                if needs_rescan {
                    apps = scan_start_menu_apps();
                    files = scan_configured_files(&config);
                    last_scan = Instant::now();
                    bus.emit(ShellEvent::AppIndexUpdated(to_indexed_apps(&apps)));
                    debug!(apps = apps.len(), files = files.len(), "rebuilt Search index");
                }

                if let Some((query_id, text)) = latest_query {
                    let results = execute_search(&text, &apps, &files, &config);
                    bus.emit(ShellEvent::SearchResults { query_id, results });
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Timeout) => {
                if last_scan.elapsed() >= rescan_interval {
                    apps = scan_start_menu_apps();
                    files = scan_configured_files(&config);
                    last_scan = Instant::now();
                    bus.emit(ShellEvent::AppIndexUpdated(to_indexed_apps(&apps)));
                }
            }
            Err(crossbeam_channel::RecvTimeoutError::Disconnected) => break,
        }
    }
}

fn execute_search(
    raw_query: &str,
    apps: &[IndexedEntry],
    files: &[IndexedEntry],
    config: &Config,
) -> Vec<SearchItem> {
    let query = raw_query.trim();
    let max_total = config.search.max_results_rendered.max(1);
    let max_cat = config.search.max_results_per_category.max(1);

    if query.is_empty() {
        // Show top apps immediately on open for instant launch.
        return apps
            .iter()
            .take(max_total)
            .map(|a| SearchItem {
                title: a.name.clone(),
                subtitle: "Application".to_string(),
                target_path: a.path.clone(),
                kind: SearchItemKind::App,
                score: 0,
            })
            .collect();
    }

    let query_lower = query.to_ascii_lowercase();
    let mut results: Vec<SearchItem> = Vec::new();

    // 0a. Shell Command Runner (`> <cmd>`)
    if config.search.enable_shell_runner {
        if let Some(cmd) = query.strip_prefix('>').map(str::trim) {
            if !cmd.is_empty() {
                return vec![SearchItem {
                    title: format!("Run: {cmd}"),
                    subtitle: "Shell Command (PowerShell / cmd)".to_string(),
                    target_path: cmd.to_string(),
                    kind: SearchItemKind::ShellCommand {
                        command: cmd.to_string(),
                    },
                    score: 20_000,
                }];
            }
        }
    }

    // 1b. Quick-add To-Do via `todo <task>` or `t <task>`
    if let Some(rest) = query
        .strip_prefix("todo ")
        .or_else(|| query.strip_prefix("TODO "))
        .or_else(|| query.strip_prefix("t "))
    {
        let task = rest.trim();
        if !task.is_empty() {
            return vec![SearchItem {
                title: format!("Add To-Do: {task}"),
                subtitle: "HazelDeck To-Do List · Press Enter to add task".to_string(),
                target_path: task.to_string(),
                kind: SearchItemKind::AddTodo {
                    title: task.to_string(),
                },
                score: 20_000,
            }];
        }
    }

    // 0b. Emoji & Symbol Picker (`:<query>` or `emoji [query]`)
    if let Some(emoji_q) = query
        .strip_prefix(':')
        .or_else(|| {
            if query_lower == "emoji" {
                Some("")
            } else {
                query
                    .strip_prefix("emoji ")
                    .or_else(|| query.strip_prefix("EMOJI "))
            }
        })
    {
        let hits = search_emojis(emoji_q, max_total);
        if !hits.is_empty() {
            return hits;
        }
    }

    // 0b2. Explicit Open Window Switcher (`w <query>` or `win <query>`)
    if let Some(win_q) = query
        .strip_prefix("w ")
        .or_else(|| query.strip_prefix("W "))
        .or_else(|| query.strip_prefix("win "))
        .or_else(|| query.strip_prefix("WIN "))
        .or_else(|| if query_lower == "w" || query_lower == "win" { Some("") } else { None })
    {
        let wq = win_q.trim().to_ascii_lowercase();
        let snap = open_windows_store()
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let mut win_hits: Vec<SearchItem> = snap
            .into_iter()
            .filter_map(|(hwnd, title, app)| {
                let s = if wq.is_empty() {
                    100
                } else {
                    let st = fuzzy_score(&wq, &title.to_ascii_lowercase());
                    let sa = fuzzy_score(&wq, &app.to_ascii_lowercase());
                    st.into_iter().chain(sa).max()?
                };
                Some(SearchItem {
                    title: if title.trim().is_empty() {
                        app.clone()
                    } else {
                        title
                    },
                    subtitle: format!("Open Window · {app}"),
                    target_path: String::new(),
                    kind: SearchItemKind::SwitchWindow { hwnd },
                    score: 16_000 + s,
                })
            })
            .collect();
        win_hits.sort_by(|a, b| b.score.cmp(&a.score));
        win_hits.truncate(max_total);
        if !win_hits.is_empty() {
            return win_hits;
        }
    }

    // 0b3. Clipboard History (`cb [filter]` or `clip [filter]`)
    if config.search.enable_clipboard_history {
        let cb_filter = if query_lower == "cb" || query_lower == "clip" {
            Some("")
        } else {
            query
                .strip_prefix("cb ")
                .or_else(|| query.strip_prefix("CB "))
                .or_else(|| query.strip_prefix("clip "))
                .or_else(|| query.strip_prefix("CLIP "))
        };
        if let Some(filter) = cb_filter {
            let entries = super::clipboard::query_clipboard_history(filter, max_total);
            if entries.is_empty() {
                return vec![SearchItem {
                    title: "Clipboard history is empty".to_string(),
                    subtitle: "Copy text or images anywhere to populate history".to_string(),
                    target_path: String::new(),
                    kind: SearchItemKind::Clipboard {
                        id: 0,
                        text: String::new(),
                        pinned: false,
                    },
                    score: 10_000,
                }];
            }
            return entries
                .into_iter()
                .enumerate()
                .map(|(i, e)| {
                    let pin_tag = if e.pinned { "📌 " } else { "" };
                    let sub_pin = if e.pinned {
                        "Pinned · Enter to copy · Ctrl+P to unpin"
                    } else {
                        "Clipboard · Enter to copy · Ctrl+P to pin"
                    };
                    match e.content {
                        super::clipboard::ClipboardContent::Text(text) => SearchItem {
                            title: format!("{pin_tag}{}", e.preview),
                            subtitle: sub_pin.to_string(),
                            target_path: String::new(),
                            kind: SearchItemKind::Clipboard {
                                id: e.id,
                                text,
                                pinned: e.pinned,
                            },
                            score: 15_000 - i as i32,
                        },
                        super::clipboard::ClipboardContent::Image { .. } => SearchItem {
                            title: format!("{pin_tag}{}", e.preview),
                            subtitle: format!("Image {sub_pin}"),
                            target_path: String::new(),
                            kind: SearchItemKind::ClipboardImage {
                                id: e.id,
                                pinned: e.pinned,
                            },
                            score: 15_000 - i as i32,
                        },
                    }
                })
                .collect();
        }
    }

    // 0c. Web Search & Direct URL Launch (`g `, `yt `, `ddg `, `gh `, `https://`, `www.`)
    if config.search.enable_web_search {
        if let Some((title, subtitle, url)) = parse_web_query(query) {
            results.push(SearchItem {
                title,
                subtitle,
                target_path: url.clone(),
                kind: SearchItemKind::WebSearch { url },
                score: 12_000,
            });
        }
    }

    // 1. Instant math & unit/currency evaluation
    if config.search.enable_math {
        if let Some(ans) = evaluate_math(query) {
            results.push(SearchItem {
                title: format!("= {ans}"),
                subtitle: format!("Copy result · {query}"),
                target_path: ans.clone(),
                kind: SearchItemKind::Math { result: ans },
                score: 10_000,
            });
        }
    }

    // 1c. Open Windows matching query (jump directly to an open tab/window)
    if let Ok(snap) = open_windows_store().lock() {
        let mut win_hits: Vec<SearchItem> = snap
            .iter()
            .filter_map(|(hwnd, title, app)| {
                let st = fuzzy_score(&query_lower, &title.to_ascii_lowercase());
                let sa = fuzzy_score(&query_lower, &app.to_ascii_lowercase());
                let s = st.into_iter().chain(sa).max()?;
                Some(SearchItem {
                    title: if title.trim().is_empty() {
                        app.clone()
                    } else {
                        title.clone()
                    },
                    subtitle: format!("Open Window · {app}"),
                    target_path: String::new(),
                    kind: SearchItemKind::SwitchWindow { hwnd: *hwnd },
                    score: s + 650,
                })
            })
            .collect();
        win_hits.sort_by(|a, b| b.score.cmp(&a.score));
        win_hits.truncate(3.min(max_cat));
        results.extend(win_hits);
    }

    // 2. Apps (Start Menu .lnk/.exe)
    let mut app_hits: Vec<SearchItem> = apps
        .iter()
        .filter_map(|a| {
            let s = fuzzy_score(&query_lower, &a.name_lower)?;
            Some(SearchItem {
                title: a.name.clone(),
                subtitle: "Application".to_string(),
                target_path: a.path.clone(),
                kind: SearchItemKind::App,
                score: s + 500, // prioritize apps over files
            })
        })
        .collect();
    app_hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
    app_hits.truncate(max_cat);
    results.extend(app_hits);

    // 3. System Actions
    if config.search.enable_system_actions {
        let mut act_hits: Vec<SearchItem> = SYSTEM_ACTIONS
            .iter()
            .filter_map(|act| {
                let s_title = fuzzy_score(&query_lower, &act.title.to_ascii_lowercase());
                let s_kw = fuzzy_score(&query_lower, act.keywords);
                let best = match (s_title, s_kw) {
                    (Some(a), Some(b)) => a.max(b - 40),
                    (Some(a), None) => a,
                    (None, Some(b)) => b - 40,
                    (None, None) => return None,
                };
                Some(SearchItem {
                    title: act.title.to_string(),
                    subtitle: act.subtitle.to_string(),
                    target_path: String::new(),
                    kind: SearchItemKind::SystemAction(act.kind),
                    score: best + 350,
                })
            })
            .collect();
        act_hits.sort_by(|a, b| b.score.cmp(&a.score));
        act_hits.truncate(max_cat);
        results.extend(act_hits);
    }

    // 4. Indexed Files (Everything IPC if configured & running, else built-in index)
    if config.search.file_index.enabled
        && config.search.file_index.provider != FileIndexProvider::Disabled
    {
        let mut used_everything = false;
        if config.search.file_index.provider == FileIndexProvider::EverythingSdk {
            if let Some(hits) = super::everything::query_everything(query, max_cat) {
                used_everything = true;
                for (rank, hit) in hits.into_iter().enumerate() {
                    let bonus = (max_cat.saturating_sub(rank) as i32) * 10;
                    results.push(SearchItem {
                        title: hit.name,
                        subtitle: hit.full_path.clone(),
                        target_path: hit.full_path,
                        kind: SearchItemKind::File,
                        score: 200 + bonus,
                    });
                }
            }
        }
        if !used_everything {
            let mut file_hits: Vec<SearchItem> = files
                .iter()
                .filter_map(|f| {
                    let s = fuzzy_score(&query_lower, &f.name_lower)?;
                    Some(SearchItem {
                        title: f.name.clone(),
                        subtitle: f.path.clone(),
                        target_path: f.path.clone(),
                        kind: SearchItemKind::File,
                        score: s,
                    })
                })
                .collect();
            file_hits.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.title.cmp(&b.title)));
            file_hits.truncate(max_cat);
            results.extend(file_hits);
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score));
    results.truncate(max_total);
    results
}

/// Fast zero-allocation fuzzy subsequence scorer (rewards prefix, word-boundary, and contiguous hits).
pub fn fuzzy_score(query_lower: &str, candidate_lower: &str) -> Option<i32> {
    if query_lower.is_empty() {
        return Some(0);
    }
    if candidate_lower == query_lower {
        return Some(1000);
    }
    if candidate_lower.starts_with(query_lower) {
        return Some(850 - (candidate_lower.len() as i32).min(200));
    }
    if let Some(pos) = candidate_lower.find(query_lower) {
        let boundary_bonus = if pos == 0
            || matches!(
                candidate_lower.as_bytes().get(pos - 1),
                Some(b' ' | b'-' | b'_' | b'.' | b'\\')
            ) {
            120
        } else {
            0
        };
        return Some(600 + boundary_bonus - (pos as i32) * 4);
    }

    let q_bytes = query_lower.as_bytes();
    let c_bytes = candidate_lower.as_bytes();
    let mut qi = 0;
    let mut score = 200;
    let mut prev_match: Option<usize> = None;

    for (ci, &cb) in c_bytes.iter().enumerate() {
        if cb == q_bytes[qi] {
            if let Some(pm) = prev_match {
                if ci == pm + 1 {
                    score += 25; // contiguous bonus
                } else {
                    score -= ((ci - pm) as i32).min(15);
                }
            } else if ci == 0 {
                score += 40;
            }
            if ci > 0 && matches!(c_bytes[ci - 1], b' ' | b'-' | b'_' | b'.') {
                score += 30; // word-start bonus
            }
            prev_match = Some(ci);
            qi += 1;
            if qi == q_bytes.len() {
                return Some(score - (c_bytes.len() as i32 / 4));
            }
        }
    }
    None
}

fn scan_start_menu_apps() -> Vec<IndexedEntry> {
    let mut start_menu_roots = Vec::new();
    if let Ok(appdata) = std::env::var("APPDATA") {
        start_menu_roots.push(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }
    if let Ok(progdata) = std::env::var("PROGRAMDATA") {
        start_menu_roots.push(
            PathBuf::from(progdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs"),
        );
    }

    let mut seen = HashSet::new();
    let mut entries = Vec::new();

    // Scan Steam & Epic games FIRST so installed games aren't shadowed by generic Desktop .url files
    scan_steam_games(&mut seen, &mut entries);
    scan_epic_games(&mut seen, &mut entries);
    for root in start_menu_roots {
        walk_apps_dir(&root, 0, 5, false, &mut seen, &mut entries);
    }
    // Only scan top-level Desktop / Public Desktop shortcuts (.lnk/.url), never recursing into
    // Desktop project folders or random loose .exe binaries.
    for folder_id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        if let Some(p) = resolve_known_folder(folder_id) {
            walk_apps_dir(&p, 0, 0, true, &mut seen, &mut entries);
        }
    }
    scan_uwp_apps(&mut seen, &mut entries);
    entries.sort_by(|a, b| a.name_lower.cmp(&b.name_lower));
    entries
}

/// Enumerates installed UWP / Microsoft Store / MSIX apps (Microsoft Store, Apple Music,
/// Calculator, Photos, Terminal, WhatsApp, etc.) via native `FOLDERID_AppsFolder` Shell COM.
fn scan_uwp_apps(seen: &mut HashSet<String>, out: &mut Vec<IndexedEntry>) {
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
                    let name_opt = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| {
                        let s = p.to_string().ok();
                        CoTaskMemFree(Some(p.0 as *const _));
                        s
                    });
                    let parse_opt = item
                        .GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)
                        .ok()
                        .and_then(|p| {
                            let s = p.to_string().ok();
                            CoTaskMemFree(Some(p.0 as *const _));
                            s
                        });
                    if let (Some(name), Some(parse)) = (name_opt, parse_opt) {
                        let name = name.trim().to_string();
                        let parse = parse.trim().to_string();
                        if name.is_empty() || parse.is_empty() {
                            continue;
                        }
                        let lower = name.to_ascii_lowercase();
                        if is_noisy_shortcut(&lower, &parse) {
                            continue;
                        }
                        // Only add UWP/MSIX/AppUserModelID entries (or desktop apps not already indexed)
                        let launch_path = if parse.contains('\\') || parse.contains('/') {
                            parse
                        } else {
                            format!("shell:AppsFolder\\{parse}")
                        };
                        if seen.insert(lower.clone()) {
                            out.push(IndexedEntry {
                                name,
                                name_lower: lower,
                                path: launch_path,
                            });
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
}

fn resolve_known_folder(folder_id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.as_ptr() as *const _));
        s.map(PathBuf::from)
    }
}

fn read_reg_string(root: windows::Win32::System::Registry::HKEY, subkey: windows::core::PCWSTR, value: windows::core::PCWSTR) -> Option<String> {
    let mut buf = [0u16; 512];
    let mut bytes = (buf.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut bytes),
        )
    };
    if status.0 != 0 || bytes < 2 {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1);
    let s = String::from_utf16_lossy(&buf[..len]).trim().to_string();
    if s.is_empty() { None } else { Some(s) }
}

/// Scans installed Steam games from the Steam registry install path + `libraryfolders.vdf` +
/// `appmanifest_*.acf` so games launch directly via `steam://rungameid/<id>`.
fn scan_steam_games(seen: &mut HashSet<String>, out: &mut Vec<IndexedEntry>) {
    let mut steam_roots: Vec<PathBuf> = Vec::new();
    if let Some(p) = read_reg_string(HKEY_CURRENT_USER, w!("Software\\Valve\\Steam"), w!("SteamPath")) {
        steam_roots.push(PathBuf::from(p.replace('/', "\\")));
    }
    if let Some(p) = read_reg_string(
        HKEY_LOCAL_MACHINE,
        w!("SOFTWARE\\WOW6432Node\\Valve\\Steam"),
        w!("InstallPath"),
    ) {
        let pb = PathBuf::from(p);
        if !steam_roots.iter().any(|r| r == &pb) {
            steam_roots.push(pb);
        }
    }
    let default_steam = PathBuf::from("C:\\Program Files (x86)\\Steam");
    if !steam_roots.iter().any(|r| r == &default_steam) {
        steam_roots.push(default_steam);
    }

    let mut lib_roots: Vec<PathBuf> = steam_roots.clone();
    for root in &steam_roots {
        for vdf_rel in ["steamapps\\libraryfolders.vdf", "config\\libraryfolders.vdf"] {
            let vdf_path = root.join(vdf_rel);
            if let Ok(content) = fs::read_to_string(&vdf_path) {
                for line in content.lines() {
                    let trimmed = line.trim();
                    if trimmed.starts_with("\"path\"") {
                        if let Some(raw_val) = trimmed.split('"').nth(3) {
                            let clean = raw_val.replace("\\\\", "\\");
                            let p = PathBuf::from(clean);
                            if !lib_roots.iter().any(|r| r == &p) {
                                lib_roots.push(p);
                            }
                        }
                    }
                }
            }
        }
    }

    for lib in lib_roots {
        let steamapps = lib.join("steamapps");
        let Ok(rd) = fs::read_dir(&steamapps) else {
            continue;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !fname.starts_with("appmanifest_") || !fname.ends_with(".acf") {
                continue;
            }
            let Ok(text) = fs::read_to_string(&path) else {
                continue;
            };
            let mut appid: Option<String> = None;
            let mut name: Option<String> = None;
            for line in text.lines() {
                let t = line.trim();
                if t.starts_with("\"appid\"") {
                    appid = t.split('"').nth(3).map(str::to_string);
                } else if t.starts_with("\"name\"") {
                    name = t.split('"').nth(3).map(str::to_string);
                }
            }
            if let (Some(id), Some(game_name)) = (appid, name) {
                let lower = game_name.to_ascii_lowercase();
                if lower.contains("steamworks")
                    || lower.contains("proton")
                    || lower.contains("steam linux runtime")
                    || lower.contains("redistributable")
                {
                    continue;
                }
                if seen.insert(lower.clone()) {
                    out.push(IndexedEntry {
                        name: game_name,
                        name_lower: lower,
                        path: format!("steam://rungameid/{id}"),
                    });
                }
            }
        }
    }
}

/// Scans installed Epic Games titles from `ProgramData\Epic\EpicGamesLauncher\Data\Manifests\*.item`.
fn scan_epic_games(seen: &mut HashSet<String>, out: &mut Vec<IndexedEntry>) {
    let progdata = std::env::var("PROGRAMDATA").unwrap_or_else(|_| "C:\\ProgramData".to_string());
    let manifests = PathBuf::from(progdata)
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests");
    let Ok(rd) = fs::read_dir(&manifests) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("item") {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let mut display_name: Option<String> = None;
        let mut app_name: Option<String> = None;
        let mut is_incomplete = false;
        for line in text.lines() {
            let t = line.trim();
            if t.starts_with("\"DisplayName\"") {
                display_name = t.split('"').nth(3).map(str::to_string);
            } else if t.starts_with("\"AppName\"") {
                app_name = t.split('"').nth(3).map(str::to_string);
            } else if t.starts_with("\"bIsIncompleteInstall\"") && t.contains("true") {
                is_incomplete = true;
            }
        }
        if is_incomplete {
            continue;
        }
        if let (Some(name), Some(app)) = (display_name, app_name) {
            let lower = name.to_ascii_lowercase();
            if lower.contains("unreal engine") || lower.contains("epic online services") {
                continue;
            }
            if seen.insert(lower.clone()) {
                out.push(IndexedEntry {
                    name,
                    name_lower: lower,
                    path: format!("com.epicgames.launcher://apps/{app}?action=launch&silent=true"),
                });
            }
        }
    }
}

fn is_noisy_shortcut(name_lower: &str, path: &str) -> bool {
    const NOISE_KEYWORDS: &[&str] = &[
        "uninstall",
        "readme",
        "release notes",
        "changelog",
        "license",
        "eula",
        "manual",
        "documentation",
        "module docs",
        "python manuals",
        "help",
        "website",
        "visit ",
        "homepage",
        "online ",
        "forum",
        "support",
        "updater",
        "check for update",
        "repair ",
        "modify ",
        "remove ",
        "developer command prompt",
        "developer powershell",
        "x64 native tools",
        "x86 native tools",
        "cross tools command prompt",
        "diagnostics hub",
        "feedback hub",
        "get started",
        "tips",
        "microsoft 365 copilot",
        "cortana",
    ];
    if NOISE_KEYWORDS.iter().any(|k| name_lower.contains(k)) {
        return true;
    }
    let path_lower = path.to_ascii_lowercase();
    if path_lower.contains("unins000") || path_lower.contains("uninst") {
        return true;
    }
    false
}

fn classify_app(name_lower: &str, path: &str) -> AppCategory {
    let path_lower = path.to_ascii_lowercase();

    // 1. Games (Steam, Epic, Ubisoft, Battle.net, Riot, or .url game shortcuts)
    if path_lower.starts_with("steam://")
        || path_lower.starts_with("com.epicgames.launcher://")
        || path_lower.starts_with("uplay://")
        || path_lower.starts_with("battlenet://")
    {
        return AppCategory::Games;
    }
    if path_lower.ends_with(".url") {
        if let Ok(content) = fs::read_to_string(path) {
            let cl = content.to_ascii_lowercase();
            if cl.contains("steam://")
                || cl.contains("com.epicgames.launcher://")
                || cl.contains("uplay://")
                || cl.contains("battlenet://")
                || cl.contains("riotclient")
            {
                return AppCategory::Games;
            }
        }
    }
    const GAME_KEYWORDS: &[&str] = &[
        "steam",
        "epic games",
        "riot client",
        "valorant",
        "league of legends",
        "battle.net",
        "ubisoft",
        "ea app",
        "xbox",
        "minecraft",
        "roblox",
        "gog galaxy",
        "genshin",
        "dota",
        "counter-strike",
        "overwatch",
        "geforce",
        "razer",
        "game bar",
    ];
    if GAME_KEYWORDS.iter().any(|k| name_lower.contains(k)) {
        return AppCategory::Games;
    }

    // 2. Developer & Engineering tools
    const DEV_KEYWORDS: &[&str] = &[
        "visual studio",
        "vs code",
        "code",
        "cursor",
        "antigravity",
        "windsurf",
        "zed",
        "sublime",
        "notepad++",
        "git",
        "github",
        "docker",
        "wsl",
        "ubuntu",
        "debian",
        "terminal",
        "powershell",
        "pwsh",
        "command prompt",
        "python",
        "node.js",
        "rust",
        "intellij",
        "pycharm",
        "webstorm",
        "rider",
        "goland",
        "clion",
        "datagrip",
        "android studio",
        "postman",
        "insomnia",
        "dbeaver",
        "pgadmin",
        "wireshark",
        "fiddler",
        "putty",
        "winscp",
        "filezilla",
        "cmake",
        "blender",
        "unity",
        "unreal",
        "godot",
        "figma",
        "dev home",
        "idle (",
    ];
    if DEV_KEYWORDS.iter().any(|k| name_lower.contains(k)) {
        return AppCategory::Dev;
    }

    // 3. Media & Creative
    const MEDIA_KEYWORDS: &[&str] = &[
        "spotify",
        "apple music",
        "music",
        "vlc",
        "obs ",
        "obs studio",
        "audacity",
        "premiere",
        "photoshop",
        "illustrator",
        "after effects",
        "davinci",
        "lightroom",
        "capcut",
        "gimp",
        "inkscape",
        "krita",
        "handbrake",
        "media player",
        "movies",
        "photos",
        "paint",
        "snipping",
        "sound recorder",
        "clipchamp",
        "netflix",
        "prime video",
        "itunes",
        "foobar",
        "mpv",
        "camera",
        "youtube",
    ];
    if MEDIA_KEYWORDS.iter().any(|k| name_lower.contains(k)) {
        return AppCategory::Media;
    }

    // 4. Built-in Windows System & Administrative Tools (hidden from default "All" view)
    const SYSTEM_KEYWORDS: &[&str] = &[
        "control panel",
        "event viewer",
        "registry editor",
        "task manager",
        "task scheduler",
        "services",
        "computer management",
        "component services",
        "defragment",
        "disk cleanup",
        "resource monitor",
        "performance monitor",
        "system configuration",
        "system information",
        "local security policy",
        "odbc data sources",
        "iscsi initiator",
        "print management",
        "recovery drive",
        "windows memory diagnostic",
        "windows defender",
        "windows security",
        "windows backup",
        "windows tools",
        "windows fax",
        "hyper-v",
        "character map",
        "narrator",
        "magnifier",
        "on-screen keyboard",
        "live captions",
        "voice access",
        "steps recorder",
        "remote desktop",
        "quick assist",
        "file explorer",
        "run",
        "settings",
        "device manager",
        "disk management",
        "family",
        "phone link",
        "solitaire",
        "power automate",
        "pc health check",
        "windows media player legacy",
    ];
    if SYSTEM_KEYWORDS.iter().any(|k| name_lower == *k || name_lower.contains(k))
        || path_lower.contains("\\administrative tools\\")
        || path_lower.contains("\\windows tools\\")
        || path_lower.contains("\\accessibility\\")
        || path_lower.contains("\\system32\\")
        || path_lower.ends_with(".msc")
    {
        return AppCategory::System;
    }

    AppCategory::Apps
}

fn walk_apps_dir(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    shortcuts_only: bool,
    seen: &mut HashSet<String>,
    out: &mut Vec<IndexedEntry>,
) {
    if depth > max_depth {
        return;
    }
    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < max_depth {
                walk_apps_dir(&path, depth + 1, max_depth, shortcuts_only, seen, out);
            }
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            let valid_ext = if shortcuts_only {
                ext.eq_ignore_ascii_case("lnk") || ext.eq_ignore_ascii_case("url")
            } else {
                ext.eq_ignore_ascii_case("lnk")
                    || ext.eq_ignore_ascii_case("exe")
                    || ext.eq_ignore_ascii_case("url")
            };
            if valid_ext {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let lower = stem.to_ascii_lowercase();
                    let path_str = path.to_string_lossy().to_string();
                    if is_noisy_shortcut(&lower, &path_str) {
                        continue;
                    }
                    if seen.insert(lower.clone()) {
                        out.push(IndexedEntry {
                            name: stem.to_string(),
                            name_lower: lower,
                            path: path_str,
                        });
                    }
                }
            }
        }
    }
}

fn scan_configured_files(config: &Config) -> Vec<IndexedEntry> {
    let fi = &config.search.file_index;
    if !fi.enabled || fi.provider == FileIndexProvider::Disabled {
        return Vec::new();
    }
    if fi.provider == FileIndexProvider::EverythingSdk && super::everything::is_everything_running()
    {
        info!("Everything IPC detected; skipping built-in file walk");
        return Vec::new();
    }

    let exclude_dirs: HashSet<String> = fi
        .exclude_paths
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();
    let exclude_exts: HashSet<String> = fi
        .exclude_extensions
        .iter()
        .map(|s| s.trim_start_matches('.').to_ascii_lowercase())
        .collect();

    let mut out = Vec::new();
    let throttle = Duration::from_millis(fi.scan_throttle_ms as u64);
    let mut visited_dirs: usize = 0;

    for raw_root in &fi.include_paths {
        let expanded = expand_env_vars(raw_root);
        let root = PathBuf::from(expanded);
        if root.exists() {
            walk_files_bounded(
                &root,
                0,
                fi.max_depth,
                fi.max_indexed_files,
                &exclude_dirs,
                &exclude_exts,
                throttle,
                &mut visited_dirs,
                &mut out,
            );
        }
        if out.len() >= fi.max_indexed_files {
            break;
        }
    }

    out
}

#[allow(clippy::too_many_arguments)]
fn walk_files_bounded(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    max_files: usize,
    exclude_dirs: &HashSet<String>,
    exclude_exts: &HashSet<String>,
    throttle: Duration,
    visited_dirs: &mut usize,
    out: &mut Vec<IndexedEntry>,
) {
    if depth > max_depth || out.len() >= max_files {
        return;
    }

    *visited_dirs += 1;
    if !throttle.is_zero() && (*visited_dirs).is_multiple_of(32) {
        thread::sleep(throttle);
    }

    let Ok(rd) = fs::read_dir(dir) else {
        return;
    };

    for entry in rd.flatten() {
        if out.len() >= max_files {
            break;
        }
        let path = entry.path();
        let Some(name_os) = path.file_name() else {
            continue;
        };
        let name = name_os.to_string_lossy();
        let lower = name.to_ascii_lowercase();

        if path.is_dir() {
            if !exclude_dirs.contains(&lower) && !lower.starts_with('.') {
                walk_files_bounded(
                    &path,
                    depth + 1,
                    max_depth,
                    max_files,
                    exclude_dirs,
                    exclude_exts,
                    throttle,
                    visited_dirs,
                    out,
                );
            }
        } else {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                if exclude_exts.contains(&ext.to_ascii_lowercase()) {
                    continue;
                }
            }
            out.push(IndexedEntry {
                name: name.into_owned(),
                name_lower: lower,
                path: path.to_string_lossy().to_string(),
            });
        }
    }
}

fn expand_env_vars(input: &str) -> String {
    let mut out = input.to_string();
    for var in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "PROGRAMDATA"] {
        let token = format!("%{var}%");
        if out.contains(&token) {
            if let Ok(val) = std::env::var(var) {
                out = out.replace(&token, &val);
            }
        }
    }
    out
}

fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len() * 2);
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            other => {
                use std::fmt::Write;
                let _ = write!(out, "%{other:02X}");
            }
        }
    }
    out
}

fn parse_web_query(query: &str) -> Option<(String, String, String)> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if let Some(q) = trimmed.strip_prefix("g ").or_else(|| trimmed.strip_prefix("G ")) {
        let q = q.trim();
        if !q.is_empty() {
            return Some((
                format!("Google: {q}"),
                "Search Google in default browser".to_string(),
                format!("https://www.google.com/search?q={}", percent_encode_query(q)),
            ));
        }
    }
    if let Some(q) = trimmed.strip_prefix("yt ").or_else(|| trimmed.strip_prefix("YT ")) {
        let q = q.trim();
        if !q.is_empty() {
            return Some((
                format!("YouTube: {q}"),
                "Search YouTube in default browser".to_string(),
                format!(
                    "https://www.youtube.com/results?search_query={}",
                    percent_encode_query(q)
                ),
            ));
        }
    }
    if let Some(q) = trimmed.strip_prefix("ddg ").or_else(|| trimmed.strip_prefix("DDG ")) {
        let q = q.trim();
        if !q.is_empty() {
            return Some((
                format!("DuckDuckGo: {q}"),
                "Search DuckDuckGo in default browser".to_string(),
                format!("https://duckduckgo.com/?q={}", percent_encode_query(q)),
            ));
        }
    }
    if let Some(q) = trimmed.strip_prefix("gh ").or_else(|| trimmed.strip_prefix("GH ")) {
        let q = q.trim();
        if !q.is_empty() {
            return Some((
                format!("GitHub: {q}"),
                "Search GitHub in default browser".to_string(),
                format!("https://github.com/search?q={}", percent_encode_query(q)),
            ));
        }
    }
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Some((
            format!("Open {trimmed}"),
            "Open URL in default browser".to_string(),
            trimmed.to_string(),
        ));
    }
    if lower.starts_with("www.") && !trimmed.contains(' ') {
        return Some((
            format!("Open {trimmed}"),
            "Open URL in default browser".to_string(),
            format!("https://{trimmed}"),
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_scoring_ranks_exact_and_prefix_above_subsequence() {
        let exact = fuzzy_score("code", "code").unwrap();
        let prefix = fuzzy_score("code", "code insiders").unwrap();
        let subseq = fuzzy_score("code", "c_o_d_e_x").unwrap();
        assert!(exact > prefix);
        assert!(prefix > subseq);
        assert!(fuzzy_score("zzz", "chrome").is_none());
    }

    #[test]
    fn search_respects_result_cap_and_includes_math() {
        let mut cfg = Config::default();
        cfg.search.max_results_rendered = 4;
        let apps = vec![
            IndexedEntry {
                name: "Visual Studio Code".into(),
                name_lower: "visual studio code".into(),
                path: "C:\\code.exe".into(),
            },
            IndexedEntry {
                name: "Chrome".into(),
                name_lower: "chrome".into(),
                path: "C:\\chrome.exe".into(),
            },
        ];
        let res = execute_search("12 * 12", &apps, &[], &cfg);
        assert!(!res.is_empty());
        assert_eq!(res[0].kind, SearchItemKind::Math { result: "144".into() });
        assert!(res.len() <= 4);
    }
}
