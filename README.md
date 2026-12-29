<p align="center">
  <img src="assets/hazeldeck.png" alt="HazelDeck Logo" width="128" height="128" />
</p>

<h1 align="center">HazelDeck</h1>

<p align="center">
  <strong>A near-zero-idle-overhead, native Windows 11 desktop shell with macOS/Linux ergonomics and Fluent glass polish.</strong>
</p>

<p align="center">
  Single native Rust · Win32 · Direct2D binary — zero Electron, zero WebView2, event-driven hooks.
</p>

---

## Highlights

- **Floating Dock** — Bottom, Left, or Right edge anchoring, smooth hover magnification, live DWM window previews, drag-to-pin & drag-file-onto-app launch, pinned Folder Stacks, unread notification badges, progress strips, Recycle Bin integration, and Smart Auto-Hide (Intellihide).
- **Top Bar** — Active app context, clickable & scrollable Windows Virtual Desktops (plus live **GlazeWM** / **Komorebi** workspace bridge), interactive Media / SMTC flyout with lyrics, unified **Calendar + Daily Log + To-Do List** flyout, **Notification Center** with in-session history, Focus Assist / DND sync, and per-app filter pills, Wi-Fi / VPN / Bluetooth / Audio Output & **Microphone Input + Mute** Control Center with a live Top Bar **mic-in-use privacy dot**, live UIA System Tray, and opt-in CPU / RAM / Network / Weather pills (strictly paused when hidden or fullscreen).
- **Spotlight Search (`Alt+Space` or solo `Win` key)** — Instant fuzzy search across installed `.lnk` & UWP apps, **open window switching** (inline or `w <query>`), background file index (with native **Voidtools Everything IPC** support), inline math + unit & currency conversion, **Text & Image Clipboard History** (`cb`, `Ctrl+P` to pin), **Emoji & Symbol Picker** (`:<query>`), Web Search (`g `, `yt `, `gh `, `ddg `), Shell Runner (`> `), Quick-Add To-Do (`todo <task>` / `t <task>`), and System Actions.
- **macOS-Style Screenshot, Screen Recording & Quick Markup (`Win+Shift+3 / 4 / 5`)** —
  - `Win+Shift+3` — Instant full-screen capture
  - `Win+Shift+4` — Frozen-screen selection & live mode-switcher bar; press **`Space`** to toggle **Window Capture** with soft macOS-style drop shadow & rounded transparent PNG
  - `Win+Shift+5` — Floating glass Toolbar with **native H.264 MP4 Screen Recording + WASAPI Loopback System Audio** (entire screen or selected area + pulsing live `REC` pill), `3s` / `5s` / `10s` delay timer, and cursor/shadow/clipboard toggles
  - **Floating bottom-right preview thumbnail** (auto-dismissing, pauses on hover, 2-step delete confirmation) + click to open the lazy-allocated **Quick Markup Editor** (Arrow, Box, Freehand Pen, Highlighter, Blur, Pixelate/Redact, Numbered Step Callouts, Text, Crop, Undo, Copy, Save)
- **Built-In Window Snapping v2** — DPI- and DWM-border-aware tiling with halves, repeated-press thirds (`Left / Right / Center`), quarters (`Ctrl+Alt+U/I/J/K`), pre-snap restore (`Ctrl+Alt+Backspace`), cross-monitor throw (`Ctrl+Alt+Shift+Left/Right`), configurable gap, and drag-to-edge/corner snap zones.
- **Window Overview / Mission Control (`Ctrl+Alt+Tab` or Hot Corner)** — Live DWM window tiles grouped by app with keyboard filter-to-focus.
- **Icon-Only App Switcher (`Alt+Tab` & `Alt+\``)** — Fast macOS-style app-grouped MRU switcher.
- **Volume & Brightness HUD** — Minimal click-through overlay with `IAudioEndpointVolume`, laptop backlight, and timeout-bounded external monitor **DDC/CI** control.
- **Lazy Settings UI, Hotkey Recorder & Accessibility** — Settings window is created on demand and torn down on close (0 MB idle RAM), featuring a live click-to-record Hotkey Recorder with conflict detection, Windows Reduced Motion sync (`SPI_GETCLIENTAREAANIMATION`), and full keyboard navigation across flyouts and menus.

---

## Default Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Alt + Space` / solo `Win` | Spotlight Search |
| `Ctrl + Alt + Tab` | Window Overview (Mission Control) |
| `Alt + Tab` / `Alt + \`` | App Switcher / Same-App Window Cycle |
| `Win + Shift + 3` | Screenshot Entire Screen |
| `Win + Shift + 4` | Screenshot Selection (press `Space` for Window Capture with shadow) |
| `Win + Shift + 5` | Interactive Screenshot & Screen Recording Toolbar |
| `Ctrl + Alt + Left / Right / Up / Down / C` | Snap Active Window (Left/Right cycle 1/2 → 2/3 → 1/3, Max, Bottom, Center) |
| `Ctrl + Alt + U / I / J / K` | Snap Active Window to Quarters (Top-Left, Top-Right, Bottom-Left, Bottom-Right) |
| `Ctrl + Alt + Backspace` | Restore Pre-Snap Window Size & Position |
| `Ctrl + Alt + Shift + Left / Right` | Throw Active Window to Previous / Next Monitor |
| `Ctrl + Alt + Shift + R` | **Emergency Recovery** — Restore stock Windows taskbar & reset AppBars |

---

## Safety & Taskbar Recovery

HazelDeck is designed to never strand your desktop:

1. **Instant Recovery Hotkey:** Press `Ctrl+Alt+Shift+R` at any time to immediately restore the stock Windows taskbar.
2. **Clean Exit, Logoff & Panic Hooks:** Closing HazelDeck, signing out of Windows (`WM_ENDSESSION`), or an unexpected panic automatically restores the Windows taskbar and releases AppBar reservations.
3. **Standalone Recovery CLI:** Run `hazeldeck.exe --restore-taskbar` (or launch **"HazelDeck — Restore Windows Taskbar"** from the Start Menu) to force-restore the taskbar even if HazelDeck isn't running.

---

## Configuration

On first launch, HazelDeck creates `%APPDATA%\HazelDeck\config.toml` (see [config.example.toml](config.example.toml) for all options). Edits are hot-reloaded automatically on save; invalid edits are safely ignored while keeping the last valid config active.

Logs are written with automatic 5 MB size rotation to `%LOCALAPPDATA%\HazelDeck\logs\hazeldeck.log`.

---

## Building from Source

Requires Windows 10/11, Rust (edition 2024), and Visual Studio Build Tools (MSVC + Windows 10/11 SDK).

```powershell
# Run unit tests
cargo test

# Build optimized release binary (embeds icon, manifest & version info via build.rs)
cargo build --release
```

To build the Windows installer, open `installer/hazeldeck.iss` with [Inno Setup 6](https://jrsoftware.org/isinfo.php) (or run `iscc installer\hazeldeck.iss`).

---

## License

MIT License — see [LICENSE](LICENSE).
