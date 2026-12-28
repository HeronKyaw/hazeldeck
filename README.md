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
- **Top Bar** — Active app context, clickable & scrollable Windows Virtual Desktops (plus live **GlazeWM** / **Komorebi** workspace bridge), interactive Media / SMTC flyout with lyrics, iCal / Google / Outlook / Apple Calendar flyout, Wi-Fi / VPN / Bluetooth / Audio Mixer Control Center, live UIA System Tray, and opt-in CPU / RAM / Network / Weather pills (strictly paused when hidden or fullscreen).
- **Spotlight Search (`Alt+Space`)** — Instant fuzzy search across installed `.lnk` & UWP apps, background file index (with native **Voidtools Everything IPC** support), inline math + unit & currency conversion, Clipboard History (`cb`), Web Search (`g `, `yt `, `gh `, `ddg `), Shell Runner (`> `), and System Actions.
- **macOS-Style Screenshot, Screen Recording & Quick Markup (`Ctrl+Shift+3 / 4 / 5`)** —
  - `Ctrl+Shift+3` — Instant full-screen capture
  - `Ctrl+Shift+4` — Frozen-screen selection & live mode-switcher bar; press **`Space`** to toggle **Window Capture** with soft macOS-style drop shadow & rounded transparent PNG
  - `Ctrl+Shift+5` — Floating glass Toolbar with **native H.264 MP4 Screen Recording** (entire screen or selected area + pulsing live `REC` pill), `3s` / `5s` / `10s` delay timer, and cursor/shadow/clipboard toggles
  - **Floating bottom-right preview thumbnail** (auto-dismissing, pauses on hover, 2-step delete confirmation) + click to open the lazy-allocated **Quick Markup Editor** (Arrow, Box, Highlighter, Pixelate/Redact, Crop, Undo, Copy, Save)
- **App Launcher (`Ctrl+Alt+Space` or solo `Win` key)** — Fullscreen or floating app grid with folders and hidden-app controls.
- **Window Overview / Mission Control (`Ctrl+Alt+Tab` or Hot Corner)** — Live DWM window tiles grouped by app with keyboard filter-to-focus.
- **Icon-Only App Switcher (`Alt+Tab` & `Alt+\``)** — Fast macOS-style app-grouped MRU switcher.
- **Volume & Brightness HUD** — Minimal click-through overlay with `IAudioEndpointVolume`, laptop backlight, and timeout-bounded external monitor **DDC/CI** control.
- **Lazy Settings UI & Hot-Reload `config.toml`** — Settings window is created on demand and torn down on close (0 MB idle RAM).

---

## Default Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Alt + Space` | Spotlight Search |
| `Ctrl + Alt + Space` / solo `Win` | App Launcher |
| `Ctrl + Alt + Tab` | Window Overview (Mission Control) |
| `Alt + Tab` / `Alt + \`` | App Switcher / Same-App Window Cycle |
| `Ctrl + Shift + 3` | Screenshot Entire Screen |
| `Ctrl + Shift + 4` | Screenshot Selection (press `Space` for Window Capture with shadow) |
| `Ctrl + Shift + 5` | Interactive Screenshot Toolbar & Delay Timer |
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
