\# HazelDeck — Architecture \& Execution Plan



\## Vision

A near-zero-idle-overhead, Windows-native macOS/Linux hybrid shell with \*\*6 decoupled surfaces\*\*:

1\. \*\*Top Bar\*\* — Active app/workspace context, clock, network/battery/tray overflow, quick toggles.

2\. \*\*Dock\*\* — Floating bottom pill with grouped apps, pins, drag-to-pin, and DWM live window previews (no inline search bar or tray clutter).

3\. \*\*Search (Spotlight)\*\* — Instant `Alt+Space` overlay over apps, `.lnk`/UWP items, math, system actions, and indexed files.

4\. \*\*App Launcher\*\* — Grid/drawer sharing the daemon's app index.

5\. \*\*Brightness \& Volume HUD\*\* — Minimal click-through overlay on audio/display changes.

6\. \*\*App Switcher (`Alt+Tab`)\*\* — Icon-only macOS-style app-grouped MRU switcher (optional `Alt+\\`` same-app cycle).



\## Design \& UX Constraints

\- \*\*Ergonomics:\*\* macOS/Linux hybrid (fast, modular, keyboard-first).

\- \*\*Visuals:\*\* Windows-native Fluent feel (Mica/Acrylic where supported, theme/accent sync, crisp geometry) — \*\*not\*\* a macOS skin clone.

\- \*\*Resource budget:\*\* Single Rust binary, event-driven hooks (`SetWinEventHook`, `RegisterHotKey`, `WH\_KEYBOARD\_LL` only where required), paused/throttled telemetry when hidden, zero WebView runtimes.



\## Locked Architectural Decisions

\- \*\*Process model:\*\* Single-process, multi-window with strict internal module boundaries (hooks, state, indexer, IPC/events, UI).

\- \*\*Taskbar strategy:\*\* Target `SHAppBarMessage` reservation + hidden stock taskbar + panic restore hotkey (`Ctrl+Alt+Shift+R`). \*\*\[DEV GATE: Keep stock Windows taskbar on auto-hide until Phase 3+ stability sign-off.]\*\*

\- \*\*Monitors:\*\* Multi-monitor aware from Phase 1 (per-monitor DPI, active-monitor overlays, configurable per-edge bars/docks).

\- \*\*Search scope:\*\* Essentials + file search (background/incremental indexing + optional external index provider fallback; cap UI result rendering).

\- \*\*Config \& Settings:\*\* `config.toml` (hot-reloadable, atomic writes). Settings UI is \*\*on-demand / lazy-allocated\*\* (destroyed or unloaded on close so it adds \~0 MB idle RAM).

\- \*\*Volume \& Brightness:\*\* `IAudioEndpointVolume` + WMI/Monitor brightness + guarded DDC-CI (async, timeout-bounded, per-display opt-out).



\## Module Layout

hazeldeck/

├── PLAN.md

├── .antigravityrules

├── Cargo.toml

├── config.example.toml

└── src/

&#x20;   ├── main.rs              # Single-process bootstrap, panic/recovery guard

&#x20;   ├── config/              # TOML schema, validation, hot-reload watcher

&#x20;   ├── platform/            # Win32 hooks, AppBar, DPI/monitors, taskbar guard

&#x20;   ├── state/               # Window/app MRU tracker, icon cache, theme sync

&#x20;   ├── index/               # App index + incremental/provider file search

&#x20;   ├── media\_hw/            # Audio endpoint + display brightness/DDC-CI

&#x20;   ├── ipc/                 # Internal typed event bus (and optional local control socket)

&#x20;   └── ui/

&#x20;       ├── theme.rs         # Fluent tokens + DWM backdrop helpers

&#x20;       ├── topbar.rs

&#x20;       ├── dock.rs

&#x20;       ├── search.rs

&#x20;       ├── launcher.rs

&#x20;       ├── hud.rs

&#x20;       ├── switcher.rs

&#x20;       └── settings.rs      # Lazy-spawned only when opened



\## Phased Milestones

\- \*\*Phase 0 (Foundation):\*\* Workspace, `config.toml` loader, recovery hotkey, monitor/DPI enumeration, Windows dark/light \& accent sync.

\- \*\*Phase 1 (Core State \& HUD):\*\* `SetWinEventHook` tracker, MRU app grouping, icon cache, Volume/Brightness HUD + native controls.

\- \*\*Phase 2 (Top Bar \& Dock):\*\* Multi-monitor Top Bar \& Dock (with dev-gate auto-hide taskbar), DWM hover thumbnails.

\- \*\*Phase 3 (Keyboard Flows):\*\* Pre-warmed Search (`Alt+Space` with essentials + file search) + icon-only `Alt+Tab` switcher.

\- \*\*Phase 4 (Launcher \& Cutover):\*\* App Launcher grid, lazy Settings UI writing `config.toml`, stability soak test, then enable taskbar hide + AppBar cutover.

\- \*\*Phase 5 (Polish):\*\* Guarded DDC-CI tuning, memory/CPU profiling, edge-case hardening (fullscreen games, UAC/RDP, GPU resets).

