# HazelDeck Agent Rules

## Architecture & Platform
- Follow `PLAN.md` strictly. Keep everything inside one Rust binary with clear internal module boundaries.
- Never introduce WebView/Electron/Tauri, Node, or heavy background polling loops. Prefer Win32 event hooks and on-demand work.
- Do not hide the stock Windows taskbar permanently in early phases; respect the `DEV GATE` (auto-hide fallback + `Ctrl+Alt+Shift+R` recovery).
- Treat multi-monitor DPI scaling and fullscreen-app bypass as first-class requirements on every overlay.
- Keep `config.toml` as the single config format. Any Settings UI must be lazy-created and torn down on close.
- Bound external/hardware calls (especially DDC-CI and file indexing) with timeouts, cancellation, and per-display/per-path ignore rules so the UI thread never stalls.
- Cache icons and thumbnails by key; never decode icons or scan directories inside `WM_PAINT` or `WH_KEYBOARD_LL` callbacks.
- Surface Win32/COM/DDC errors with context and safe fallbacks rather than panicking the shell.

## UI Text Fields (Mandatory Standard)
Every text input added or modified anywhere in the UI (flyouts, overlays, settings, search, dialogs) MUST support full native-feeling editing and selection parity — never implement a bare `String` + `draw_text` box:

1. **Reuse shared primitives**:
   - In flyouts, always use `TextFieldState`, `paint_text_field`, and `hit_test_field_char_idx` from `src/ui/flyouts/text_field.rs`.
   - Keep `TEXT_FIELD_PAD_LEFT` consistent between painting and hit-testing so click coordinates always map accurately to characters.
2. **Keyboard editing (`WM_KEYDOWN` + `WM_CHAR`)**:
   - Caret movement: `Left`, `Right`, `Home`, `End`, and word navigation `Ctrl+Left`, `Ctrl+Right`.
   - Selection: `Shift+Left`, `Shift+Right`, `Ctrl+Shift+Left`, `Ctrl+Shift+Right`, `Shift+Home`, `Shift+End`, and `Ctrl+A` (select all).
   - Deletion: `Backspace`, `Ctrl+Backspace` (delete previous word), `Delete`, `Ctrl+Delete` (delete next word), and deleting active selection on Backspace/Delete/typing/paste.
   - Clipboard: `Ctrl+C` (copy), `Ctrl+X` (cut), `Ctrl+V` (paste, stripping control characters and respecting max length).
   - In `WM_CHAR`, ignore control characters (`ch < 32 || ch == 127`) so `Ctrl+Backspace` (`0x7F`) and `Ctrl+A/C/X/V` are handled exclusively in `WM_KEYDOWN`.
   - Handle `Tab` / `Escape` / `Enter` scoped to the active tab or panel so shortcuts never leak into hidden tabs.
3. **Mouse selection & cursor**:
   - Left-click focuses the field and places the caret via DirectWrite hit-testing (`hit_test_field_char_idx`).
   - `Shift+Click` while focused extends the selection from the anchor.
   - Click-and-drag selects text smoothly using mouse capture (`SetCapture` on `WM_LBUTTONDOWN`, selection updates in `WM_MOUSEMOVE`, `ReleaseCapture` on `WM_LBUTTONUP`).
   - Show the `IDC_IBEAM` cursor in `WM_SETCURSOR` when hovering or dragging inside any text field.
4. **Rendering**:
   - Render the selection highlight rectangle behind selected text when focused.
   - Render the vertical caret at the exact DirectWrite text layout X offset.
   - Support horizontal scrolling (`scroll_x`) with `PushAxisAlignedClip` so long text scrolls smoothly instead of clipping or ellipsizing while editing.
