# Changelog

All notable changes to **HazelDeck** are documented in this file.

## [1.0.0] - 2026-12-29

### Added
- **HazelDeck Brand & Native Windows Packaging**:
  - Embedded `assets/hazeldeck.ico`, `assets/hazeldeck.manifest` (`PerMonitorV2` DPI, Win10/11 `supportedOS`, `asInvoker`), and `VERSIONINFO` via `build.rs`.
  - Added Inno Setup installer (`installer/hazeldeck.iss`) with automatic taskbar-restore Start Menu shortcut and clean uninstall recovery.
  - Added GitHub Actions CI & Release workflow (`.github/workflows/release.yml`).
- **macOS-Style Screenshot & Quick Markup Suite**:
  - `Ctrl+Shift+3` instant full-screen capture, `Ctrl+Shift+4` frozen-screen selection & `Space`-to-Window capture with soft macOS-style drop shadow, and `Ctrl+Shift+5` floating glass toolbar with delay timer (`0s` / `3s` / `5s` / `10s`) and quick toggles.
  - Floating bottom-right preview thumbnail with auto-dismiss (pauses on hover), instant clipboard `CF_DIB` copy, WIC PNG/JPEG saving, Explorer reveal, and delete.
  - Lazy-allocated Direct2D **Quick Markup Editor** (Arrow, Rectangle, Highlighter, Pixelate/Redact, Crop, 6 color swatches, Undo, Copy, Save) torn down on close.
  - Full `[screenshot]` settings section in Settings UI and Spotlight Search actions.
- **Lifecycle Hardening & Diagnostics**:
  - `WM_QUERYENDSESSION` / `WM_ENDSESSION` clean taskbar restoration on Windows sign-out/restart.
  - Standalone `--restore-taskbar` CLI flag.
  - Automatic 5 MB × 3 log file rotation in release builds.
  - About & Diagnostics section in Settings (`v1.0.0` readout, Open `config.toml`, Open Logs folder).
- **Complete Desktop Shell**:
  - Floating Dock (bottom/left/right, magnification, DWM previews, Folder Stacks, badges, progress strips, Intellihide), Top Bar (Virtual Desktops, GlazeWM/Komorebi bridge, SMTC Media + lyrics, Calendar/iCal, Control Center, UIA System Tray, opt-in telemetry), Spotlight Search (apps, files, Everything IPC, math/units/currency, clipboard history, web search, shell runner), App Launcher, Mission Control Overview, Icon-Only App Switcher, Volume/Brightness HUD (with guarded DDC/CI), and Fluent Notifications.
