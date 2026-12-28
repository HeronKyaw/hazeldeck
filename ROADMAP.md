# HazelDeck — Competitive Feature Roadmap

This roadmap plans the next set of features to close the highest-value gaps against leading Windows docks, top bars, and shell replacements (**WacOS**, **MyDockFinder**, **Seelen UI**, **Winstep Nexus**, **YASB Reborn**, **Zebar**, and **PowerToys**) while preserving HazelDeck's core differentiator: **a single native Rust/Win32/Direct2D binary with near-zero idle CPU/RAM and zero WebView overhead**.

---

## Recently Completed

- **Core Architecture & Polish**
  - Replaced `rundll32.exe` calls with native Win32 `LockWorkStation()`, `SetSuspendState()` (genuine Sleep + Hibernate), `ExitWindowsEx(EWX_LOGOFF)`, COM-safe `SHEmptyRecycleBinW`, plus `Restart`, `Shutdown`, and `OpenRecycleBin`.
  - Replaced the continuous 1.5s `FULLSCREEN_CHECK_TIMER_ID` polling timer with an event-driven check + 200ms one-shot debounce (zero idle wakeups).
  - Split the 8,492-line `src/ui/flyouts.rs` monolith into 7 focused submodules under `src/ui/flyouts/`.
  - Synced `config.example.toml` with `src/config/schema.rs` and added load-time warnings for unimplemented options (`dock_edge != bottom`, `windows_search`).
  - Separated open Recycle Bin windows from File Explorer in the Dock so the active dot, preview, and focus/minimize toggle attach to the Recycle Bin icon, and ensured **Empty Recycle Bin…** is always available in its right-click menu.
- **High-Impact Features Shipped**
  - **Dock Smart Auto-Hide (Intellihide) & Edge-Reveal Auto-Hide** (`dock.smart_auto_hide` + Dock right-click toggle): hides when a window overlaps the Dock, reveals on bottom-edge hover with zero global mouse hooks.
  - **Native Everything IPC Search Provider** (`src/index/everything.rs`): zero-dependency `WM_COPYDATA` client (150ms bounded timeout) with automatic fallback to the built-in indexer.
  - **Start with Windows** (`general.start_with_windows`, `src/platform/startup.rs`): syncs `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.

---

## Phase A — Taskbar Parity & Daily-Driver Essentials (Completed)

Goal: Make `taskbar.mode = "hidden_with_appbar"` effortless for full-time daily use without missing anything from the native Windows 11 taskbar or Winstep Nexus / MyDockFinder.

| Feature | Inspired By | Scope & Technical Approach |
| :--- | :--- | :--- |
| **1. Windows Virtual Desktops Widget (Top Bar)** | YASB, Zebar, Seelen UI | Show numbered/named desktop pills on the left/center of Top Bar; click or scroll to switch desktops. Use Win32 `IVirtualDesktopManager` + registry desktop names (`HKCU\...\VirtualDesktops`) + `Win+Ctrl+Left/Right` fallback so it never breaks across Windows 11 builds. |
| **2. Dock Folder Stacks & Pinned Folders** | macOS, MyDockFinder, Winstep Nexus | Allow pinning folders (e.g., `Downloads`, `Documents`) to the right side of the Dock. Clicking opens a Fluent grid/list popover showing recent files (sorted by modified date), drag-out support, and "Open in Explorer". |
| **3. Drag-File-Onto-App-Icon & Spring-Load** | macOS, Winstep Nexus | In `WM_DROPFILES` / `IDropTarget`, if a file is dropped directly onto a pinned/running app icon, launch/pass the file path as an argument to that app (instead of pinning the file). Hovering while dragging brings the app's window to front. |
| **4. Dock Progress Bars & Unread Badges** | Windows Taskbar, MyDockFinder, Seelen UI | Render thin Fluent progress strips under icons (mirroring active copy/download progress where exposed) and unread notification count badges on matching app icons (reusing HazelDeck's existing `NotificationService` sender-to-app matching). |
| **5. Left / Right Dock Edges** | Winstep Nexus, Seelen UI, macOS | Implement vertical layout, vertical magnification, and `ABE_LEFT` / `ABE_RIGHT` AppBar reservations in `src/ui/dock.rs` so `monitors.dock_edge` works on all three edges. |

---

## Phase B — Power-User Productivity (Top Bar & Spotlight) (Completed)

Goal: Match the speed and utility of **YASB**, **Zebar**, **PowerToys Command Palette**, and **Raycast-like** launchers.

| Feature | Inspired By | Scope & Technical Approach |
| :--- | :--- | :--- |
| **6. Opt-In Top Bar Telemetry Pills** | YASB, TopBar, Droptop Four | Optional right-cluster items (`cpu`, `ram`, `net_speed`, `weather`) using lightweight Win32 `GetSystemTimes` / `GlobalMemoryStatusEx` / `GetIfTable2`—strictly paused when the Top Bar is hidden or fullscreen-bypassed. |
| **7. Spotlight Power Extensions** | PowerToys, Seelen UI, WacOS | Add built-in zero-dependency plugins to `SearchSurface`: **Clipboard History** (via `AddClipboardFormatListener`), **Web Search & URL launch** (`g `, `yt `, `https://`), **Unit & Currency Conversion** (extend `src/index/math.rs`), and **Shell Command Runner** (`> `). |
| **8. UI Automation Live System Tray** | YASB Reborn, WacOS | Upgrade `src/platform/tray.rs` to inspect Explorer's live notification area / overflow via Windows UI Automation (`IUIAutomation`) so dynamically launched tray apps, live tooltip updates, and native right-click menus work reliably. |
| **9. Settings UI Controls for New Features** | Seelen UI, Winstep Nexus | Split `src/ui/settings.rs` (4,974 lines) into per-tab modules and add toggles for **Start with Windows**, **Smart Auto-Hide (Intellihide)**, **Everything IPC status indicator**, and **Theme Presets**. |

---

## Phase C — Visual Polish, Window Overview & Ecosystem (Completed)

Goal: Deliver the visual delight and customization depth of **WacOS**, **MyDockFinder**, and **Seelen UI** without sacrificing native performance.

| Feature | Inspired By | Scope & Technical Approach |
| :--- | :--- | :--- |
| **10. Shareable Theme & Layout Presets** | Seelen UI, YASB, WacOS | Ship 3–4 built-in presets (*Fluent Native*, *macOS Floating Pill*, *Linux Slim Bar*, *High-Contrast Minimal*) and allow importing/exporting `.toml` theme packs (tint, opacity, corner radius, spacing, accent override). |
| **11. Custom Per-App Icons & Launch Args** | Winstep Nexus, MyDockFinder | Allow `[[dock.pin_overrides]]` in `config.toml` to specify custom `.ico`/`.png` paths, display labels, working directories, or CLI flags per pinned app. |
| **12. Window Overview (Mission Control)** | WacOS, MyDockFinder | Optional `Win+Tab` / hot-corner overlay using DWM `DwmRegisterThumbnail` live tiles grouped by app/monitor, with instant keyboard filter-to-focus. |
| **13. Tiling WM Workspace Bridge** | YASB, Zebar | Optional IPC listeners for **GlazeWM** and **Komorebi** workspaces in the Top Bar for Linux-style tiling users on Windows. |

---

## Suggested Implementation Order

```mermaid
flowchart LR
    A["Phase A: Taskbar Parity<br/>Virtual Desktops, Folder Stacks,<br/>Badges, Left/Right Dock"] --> B["Phase B: Power Productivity<br/>Telemetry Pills, Clipboard/Web Search,<br/>UIA Tray, Modular Settings"]
    B --> C["Phase C: Ecosystem & Polish<br/>Theme Presets, Custom Icons,<br/>Mission Control, Tiling WM Bridge"]
```
