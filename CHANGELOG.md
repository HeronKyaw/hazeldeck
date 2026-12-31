# Changelog

All notable changes to **HazelDeck** are documented in this file.

## [1.1.1] - 2026-12-31

### Changed
- **Independent Per-Toast Fluent Windows**: Reworked native floating toast notifications (`src/ui/toast.rs`) from a single shared container window into up to 5 independent Acrylic glass pill windows with per-toast slide-in animations, subtle hover lift, and no nested card borders.
- **Multi-Line & Expandable Long Notifications**: Added DirectWrite word-wrapping with ellipsis truncation for long titles and bodies, plus a **"Show more" / "Show less"** pill toggle (and right-click toggle) that expands notifications up to 360 DIP tall, pauses auto-dismiss while expanded, and supports mouse-wheel scrolling with a slim scrollbar for very long messages.
- **Smoother Top Bar Flyout Open Animation**: Scaled flyout drop-in slide distance proportionally to flyout height (`14–22 DIP`, respecting Reduced Motion) over a `200 ms` ease-out tween, and synced the initial paint (`UpdateWindow`) before starting the animation clock so heavier flyouts like Calendar animate smoothly from frame one.

## [1.1.0] - 2026-12-30

### Added
- **GUI Hotkey Recorder & Conflict Detection**: Interactive click-to-record shortcut pills in Settings → Search & Overlays with live conflict checks, unbind (`Backspace` / `×`), and instant hot-re-registration without restarting.
- **Window Snapping v2**: DPI- and DWM-border-aware snapping with halves, repeated-press cycling through two-thirds & thirds, quarters (`Ctrl+Alt+U / I / J / K`), pre-snap restore (`Ctrl+Alt+Backspace`), cross-monitor throw (`Ctrl+Alt+Shift+Left / Right`), configurable gap, and zero-hook drag-to-edge/corner snap zones.
- **Control Center Audio & Mic Polish**: Quick microphone input device switching (`eCapture`), default mic mute toggle, active capture app detection, and a live amber/red macOS-style microphone privacy dot in the Top Bar.
- **Notification Center History & Focus Sync**: In-session notification history cache (up to 60 items so expired toasts remain reviewable), Windows Focus Assist / Presentation Mode DND sync (`SHQueryUserNotificationState`), and clickable per-app filter pills.
- **Richer Spotlight & Clipboard**: Image (`CF_DIB`) clipboard history alongside text, `Ctrl+P` pin/unpin support, built-in Emoji & Symbol picker (`:<query>` / `emoji`), and direct open-window switching (inline or `w <query>`).
- **Accessibility & Reduced Motion**: Honors Windows "Show animations" (`SPI_GETCLIENTAREAANIMATION`) with a `System / Always / Off` override in Settings → General, plus `Tab` / Arrow / `Home` / `End` / `Enter` / `Space` keyboard navigation and Fluent focus rings across Top Bar flyouts and Dock menus.
- **Calendar To-Do List & Spotlight Quick-Add**: Native Fluent To-Do List (`todos.toml`) integrated into the Calendar flyout alongside Daily Log, with priority cycling (`Low` / `Normal` / `High`), `All / Active / Done` filters, Clear Done, and instant Spotlight quick-add (`todo <task>` or `t <task>`).
- **Daily Log**: Integrated daily work log panel alongside the Calendar flyout with time-range & duration modes and configurable working-hours goal.
- **Quick Markup Additions**: Added **Freehand Pen**, **Blur**, **Numbered Callout Badges (`1, 2, 3...`)**, and **Text** annotations with lossless baking.
- **Screen Recording System Audio**: Optional WASAPI loopback AAC audio capture muxed into native H.264 MP4 screen recordings (`screenshot.record_system_audio`).
- **Update Checker, Diagnostics & Onboarding**: GitHub Releases update checker, sanitized Diagnostics Bundle exporter, Config backup & Reset All in Settings → General, and a lazy-allocated First-Run Welcome & Shortcuts Guide.
- **CI & Packaging**: Added `cargo clippy` check, Windows ARM64 (`aarch64-pc-windows-msvc`) release build, tag-driven Inno Setup version injection, and Scoop / Winget manifest templates.

### Changed
- **Unified Spotlight Search (Removed App Launcher)**: Removed the standalone App Launcher grid surface (`launcher.rs`) and consolidated app launching into Spotlight Search (`Alt+Space` or solo `Win` key tap), reducing idle memory footprint and simplifying Settings and Top Bar menus. Legacy `[launcher]` config sections remain safely ignored for backward compatibility.

## [1.0.0] - 2026-12-29

### Added
- **HazelDeck Brand & Native Windows Packaging**:
  - Embedded `assets/hazeldeck.ico`, `assets/hazeldeck.manifest` (`PerMonitorV2` DPI, Win10/11 `supportedOS`, `asInvoker`), and `VERSIONINFO` via `build.rs`.
  - Added Inno Setup installer (`installer/hazeldeck.iss`) with automatic taskbar-restore Start Menu shortcut and clean uninstall recovery.
  - Added GitHub Actions CI & Release workflow (`.github/workflows/release.yml`).
- **macOS-Style Screenshot & Quick Markup Suite**:
  - `Win+Shift+3` instant full-screen capture, `Win+Shift+4` frozen-screen selection & `Space`-to-Window capture with soft macOS-style drop shadow, and `Win+Shift+5` floating glass toolbar with delay timer (`0s` / `3s` / `5s` / `10s`) and quick toggles.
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
