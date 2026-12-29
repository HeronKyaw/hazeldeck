use windows::Win32::Foundation::BOOL;
use windows::Win32::Graphics::Direct2D::Common::{D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
    ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_HIT_TEST_METRICS, IDWriteTextFormat, IDWriteTextLayout,
};

use super::draw_text;
use crate::ui::d2d::D2dContext;

pub(super) const TEXT_FIELD_PAD_LEFT: f32 = 9.0;
pub(super) const TEXT_FIELD_PAD_RIGHT: f32 = 8.0;

/// Reusable single-line text field state with full cursor movement, selection,
/// word navigation, and clipboard support (UTF-8 char-index safe).
#[derive(Debug, Clone, Default)]
pub(super) struct TextFieldState {
    pub text: String,
    /// Caret position in Unicode scalar (`char`) indices (`0..=char_len`).
    pub cursor: usize,
    /// Selection anchor in Unicode scalar (`char`) indices. Equal to `cursor` when no selection.
    pub anchor: usize,
    /// Horizontal scroll offset in DIPs for keeping the caret visible in narrow boxes.
    pub scroll_x: f32,
}

impl TextFieldState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn char_len(&self) -> usize {
        self.text.chars().count()
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.anchor = 0;
        self.scroll_x = 0.0;
    }

    pub fn set_text(&mut self, value: String) {
        self.text = value;
        let len = self.char_len();
        self.cursor = len;
        self.anchor = len;
        self.scroll_x = 0.0;
    }

    fn clamp_indices(&mut self) {
        let len = self.char_len();
        self.cursor = self.cursor.min(len);
        self.anchor = self.anchor.min(len);
    }

    /// Returns `Some((start_char, end_char))` with `start < end` when text is selected.
    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let len = self.char_len();
        let a = self.anchor.min(len);
        let c = self.cursor.min(len);
        if a == c {
            None
        } else if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    pub fn selected_text(&self) -> String {
        let Some((s, e)) = self.selection_range() else {
            return String::new();
        };
        let bs = char_to_byte_idx(&self.text, s);
        let be = char_to_byte_idx(&self.text, e);
        self.text[bs..be].to_string()
    }

    pub fn select_all(&mut self) {
        let len = self.char_len();
        self.anchor = 0;
        self.cursor = len;
    }

    pub fn move_to(&mut self, char_idx: usize, extend_selection: bool) {
        let pos = char_idx.min(self.char_len());
        self.cursor = pos;
        if !extend_selection {
            self.anchor = pos;
        }
    }

    pub fn move_left(&mut self, ctrl: bool, shift: bool) {
        self.clamp_indices();
        if !shift {
            if let Some((start, _)) = self.selection_range() {
                self.cursor = start;
                self.anchor = start;
                return;
            }
        }
        let target = if ctrl {
            prev_word_boundary(&self.text, self.cursor)
        } else {
            self.cursor.saturating_sub(1)
        };
        self.move_to(target, shift);
    }

    pub fn move_right(&mut self, ctrl: bool, shift: bool) {
        self.clamp_indices();
        let len = self.char_len();
        if !shift {
            if let Some((_, end)) = self.selection_range() {
                self.cursor = end;
                self.anchor = end;
                return;
            }
        }
        let target = if ctrl {
            next_word_boundary(&self.text, self.cursor)
        } else {
            (self.cursor + 1).min(len)
        };
        self.move_to(target, shift);
    }

    pub fn move_home(&mut self, shift: bool) {
        self.clamp_indices();
        self.move_to(0, shift);
    }

    pub fn move_end(&mut self, shift: bool) {
        self.clamp_indices();
        let len = self.char_len();
        self.move_to(len, shift);
    }

    fn delete_selection(&mut self) -> bool {
        let Some((s, e)) = self.selection_range() else {
            return false;
        };
        let bs = char_to_byte_idx(&self.text, s);
        let be = char_to_byte_idx(&self.text, e);
        self.text.replace_range(bs..be, "");
        self.cursor = s;
        self.anchor = s;
        true
    }

    pub fn insert_char(&mut self, ch: char, max_chars: usize) -> bool {
        self.clamp_indices();
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        self.insert_str(s, max_chars)
    }

    pub fn insert_str(&mut self, raw: &str, max_chars: usize) -> bool {
        self.clamp_indices();
        let clean: String = raw.chars().filter(|c| !c.is_control()).collect();
        if clean.is_empty() {
            return false;
        }
        let sel_len = self
            .selection_range()
            .map(|(s, e)| e - s)
            .unwrap_or(0);
        let remaining = max_chars.saturating_sub(self.char_len().saturating_sub(sel_len));
        if remaining == 0 {
            return false;
        }
        let to_insert: String = clean.chars().take(remaining).collect();
        if to_insert.is_empty() {
            return false;
        }
        self.delete_selection();
        let byte_pos = char_to_byte_idx(&self.text, self.cursor);
        let inserted_chars = to_insert.chars().count();
        self.text.insert_str(byte_pos, &to_insert);
        self.cursor += inserted_chars;
        self.anchor = self.cursor;
        true
    }

    pub fn backspace(&mut self, ctrl: bool) -> bool {
        self.clamp_indices();
        if self.delete_selection() {
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let start = if ctrl {
            prev_word_boundary(&self.text, self.cursor)
        } else {
            self.cursor - 1
        };
        let bs = char_to_byte_idx(&self.text, start);
        let be = char_to_byte_idx(&self.text, self.cursor);
        self.text.replace_range(bs..be, "");
        self.cursor = start;
        self.anchor = start;
        true
    }

    pub fn delete(&mut self, ctrl: bool) -> bool {
        self.clamp_indices();
        if self.delete_selection() {
            return true;
        }
        let len = self.char_len();
        if self.cursor >= len {
            return false;
        }
        let end = if ctrl {
            next_word_boundary(&self.text, self.cursor)
        } else {
            self.cursor + 1
        };
        let bs = char_to_byte_idx(&self.text, self.cursor);
        let be = char_to_byte_idx(&self.text, end);
        self.text.replace_range(bs..be, "");
        self.anchor = self.cursor;
        true
    }

    pub fn cut(&mut self) -> Option<String> {
        let selected = self.selected_text();
        if selected.is_empty() {
            return None;
        }
        self.delete_selection();
        Some(selected)
    }
}

fn char_to_byte_idx(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(s.len())
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Finds the previous word boundary for `Ctrl+Left` / `Ctrl+Backspace`.
/// Handles both prose (`"fix bug"`) and time strings (`"09:15"` -> jumps across `15`, `:`, `09`).
fn prev_word_boundary(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let mut i = cursor.min(chars.len());
    if i == 0 {
        return 0;
    }
    while i > 0 && chars[i - 1].is_whitespace() {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    if is_word_char(chars[i - 1]) {
        while i > 0 && is_word_char(chars[i - 1]) {
            i -= 1;
        }
    } else {
        while i > 0 && !chars[i - 1].is_whitespace() && !is_word_char(chars[i - 1]) {
            i -= 1;
        }
    }
    i
}

/// Finds the next word boundary for `Ctrl+Right` / `Ctrl+Delete`.
fn next_word_boundary(s: &str, cursor: usize) -> usize {
    let chars: Vec<char> = s.chars().collect();
    let len = chars.len();
    let mut i = cursor.min(len);
    if i >= len {
        return len;
    }
    if is_word_char(chars[i]) {
        while i < len && is_word_char(chars[i]) {
            i += 1;
        }
    } else if !chars[i].is_whitespace() {
        while i < len && !chars[i].is_whitespace() && !is_word_char(chars[i]) {
            i += 1;
        }
    }
    while i < len && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

pub(super) fn char_idx_to_utf16(s: &str, char_idx: usize) -> u32 {
    s.chars()
        .take(char_idx)
        .map(|c| c.len_utf16() as u32)
        .sum()
}

pub(super) fn utf16_to_char_idx(s: &str, utf16_pos: u32) -> usize {
    let mut u16_acc = 0u32;
    for (ci, c) in s.chars().enumerate() {
        if u16_acc >= utf16_pos {
            return ci;
        }
        u16_acc += c.len_utf16() as u32;
    }
    s.chars().count()
}

pub(super) fn create_single_line_layout(
    d2d: &D2dContext,
    fmt: &IDWriteTextFormat,
    text: &str,
    height_dip: f32,
) -> Option<IDWriteTextLayout> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    // Large max width so single-line text never wraps and HitTestTextPosition stays accurate.
    unsafe {
        d2d.dwrite_factory
            .CreateTextLayout(&wide, fmt, 4096.0, height_dip.max(16.0))
            .ok()
    }
}

pub(super) fn layout_x_for_char_idx(layout: &IDWriteTextLayout, text: &str, char_idx: usize) -> f32 {
    let pos = char_idx_to_utf16(text, char_idx);
    let mut px = 0.0f32;
    let mut py = 0.0f32;
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    if unsafe { layout.HitTestTextPosition(pos, false, &mut px, &mut py, &mut metrics) }.is_ok() {
        px
    } else {
        0.0
    }
}

pub(super) fn hit_test_field_char_idx(
    d2d: &D2dContext,
    fmt: &IDWriteTextFormat,
    field: &TextFieldState,
    rect: (f32, f32, f32, f32),
    x_dip: f32,
) -> usize {
    if field.is_empty() {
        return 0;
    }
    let text_left = rect.0 + TEXT_FIELD_PAD_LEFT;
    let h = (rect.3 - rect.1).max(16.0);
    let Some(layout) = create_single_line_layout(d2d, fmt, field.as_str(), h) else {
        return field.char_len();
    };
    let rel_x = (x_dip - text_left + field.scroll_x).max(0.0);
    let mut is_trailing = BOOL::from(false);
    let mut is_inside = BOOL::from(false);
    let mut metrics = DWRITE_HIT_TEST_METRICS::default();
    if unsafe {
        layout.HitTestPoint(rel_x, h * 0.5, &mut is_trailing, &mut is_inside, &mut metrics)
    }
    .is_ok()
    {
        let u16_pos = metrics.textPosition + if is_trailing.as_bool() { metrics.length } else { 0 };
        utf16_to_char_idx(field.as_str(), u16_pos)
    } else {
        field.char_len()
    }
}

pub(super) struct TextFieldPaintBrushes<'a> {
    pub bg: Option<&'a ID2D1SolidColorBrush>,
    pub border: Option<&'a ID2D1SolidColorBrush>,
    pub hover_border: Option<&'a ID2D1SolidColorBrush>,
    pub focus_border: Option<&'a ID2D1SolidColorBrush>,
    pub text: Option<&'a ID2D1SolidColorBrush>,
    pub placeholder: Option<&'a ID2D1SolidColorBrush>,
    pub selection: Option<&'a ID2D1SolidColorBrush>,
    pub caret: Option<&'a ID2D1SolidColorBrush>,
}

/// Shared single-line text field painter with consistent padding, horizontal scroll,
/// selection highlight, clipping, placeholder, and caret rendering.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn paint_text_field(
    rt: &ID2D1HwndRenderTarget,
    d2d: &D2dContext,
    fmt: &IDWriteTextFormat,
    rect: (f32, f32, f32, f32),
    radius: f32,
    field: &mut TextFieldState,
    placeholder: &str,
    focused: bool,
    hovered: bool,
    brushes: &TextFieldPaintBrushes<'_>,
) {
    let d2d_r = D2D_RECT_F {
        left: rect.0,
        top: rect.1,
        right: rect.2,
        bottom: rect.3,
    };
    let rr = D2D1_ROUNDED_RECT {
        rect: d2d_r,
        radiusX: radius,
        radiusY: radius,
    };
    if let Some(bg) = brushes.bg {
        unsafe {
            rt.FillRoundedRectangle(&rr, bg);
        }
    }
    let border_brush = if focused {
        brushes.focus_border.or(brushes.border)
    } else if hovered {
        brushes.hover_border.or(brushes.border)
    } else {
        brushes.border
    };
    if let Some(bd) = border_brush {
        unsafe {
            rt.DrawRoundedRectangle(&rr, bd, if focused { 1.3 } else { 0.85 }, None);
        }
    }

    let text_left = rect.0 + TEXT_FIELD_PAD_LEFT;
    let text_right = (rect.2 - TEXT_FIELD_PAD_RIGHT).max(text_left + 8.0);
    let avail_w = text_right - text_left;
    let box_h = (rect.3 - rect.1).max(16.0);
    let text_rect = D2D_RECT_F {
        left: text_left,
        top: rect.1,
        right: text_right,
        bottom: rect.3,
    };

    if field.is_empty() {
        field.scroll_x = 0.0;
        if let Some(ph) = brushes.placeholder {
            unsafe {
                draw_text(rt, placeholder, fmt, ph, text_rect);
            }
        }
        if focused {
            if let Some(cb) = brushes.caret.or(brushes.text) {
                unsafe {
                    rt.DrawLine(
                        D2D_POINT_2F {
                            x: text_left,
                            y: rect.1 + 6.0,
                        },
                        D2D_POINT_2F {
                            x: text_left,
                            y: rect.3 - 6.0,
                        },
                        cb,
                        1.4,
                        None,
                    );
                }
            }
        }
        return;
    }

    let layout = create_single_line_layout(d2d, fmt, field.as_str(), box_h);
    let caret_raw_x = if let Some(ref lay) = layout {
        layout_x_for_char_idx(lay, field.as_str(), field.cursor)
    } else {
        0.0
    };

    // Keep caret inside the visible inner text rect when typing/navigating long text.
    if focused {
        if caret_raw_x - field.scroll_x > avail_w - 2.0 {
            field.scroll_x = (caret_raw_x - (avail_w - 2.0)).max(0.0);
        } else if caret_raw_x < field.scroll_x {
            field.scroll_x = caret_raw_x.max(0.0);
        }
    } else {
        field.scroll_x = 0.0;
    }

    let clip_rect = D2D_RECT_F {
        left: text_left - 1.0,
        top: rect.1 + 1.0,
        right: text_right + 1.0,
        bottom: rect.3 - 1.0,
    };
    unsafe {
        rt.PushAxisAlignedClip(&clip_rect, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
    }

    if let Some(ref lay) = layout {
        // Selection highlight rectangle behind selected text
        if focused {
            if let Some((sel_s, sel_e)) = field.selection_range() {
                let sx0 = text_left - field.scroll_x
                    + layout_x_for_char_idx(lay, field.as_str(), sel_s);
                let sx1 = text_left - field.scroll_x
                    + layout_x_for_char_idx(lay, field.as_str(), sel_e);
                if let Some(sb) = brushes.selection {
                    unsafe {
                        rt.FillRoundedRectangle(
                            &D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: sx0.min(sx1),
                                    top: rect.1 + 5.0,
                                    right: sx0.max(sx1).max(sx0.min(sx1) + 2.0),
                                    bottom: rect.3 - 5.0,
                                },
                                radiusX: 3.0,
                                radiusY: 3.0,
                            },
                            sb,
                        );
                    }
                }
            }
        }

        if let Some(pb) = brushes.text {
            unsafe {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        x: text_left - field.scroll_x,
                        y: rect.1,
                    },
                    lay,
                    pb,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    } else if let Some(pb) = brushes.text {
        unsafe {
            draw_text(rt, field.as_str(), fmt, pb, text_rect);
        }
    }

    // Crisp vertical caret line at the exact cursor X position
    if focused {
        let cx = (text_left - field.scroll_x + caret_raw_x).clamp(text_left, text_right);
        if let Some(cb) = brushes.caret.or(brushes.text) {
            unsafe {
                rt.DrawLine(
                    D2D_POINT_2F {
                        x: cx,
                        y: rect.1 + 6.0,
                    },
                    D2D_POINT_2F {
                        x: cx,
                        y: rect.3 - 6.0,
                    },
                    cb,
                    1.4,
                    None,
                );
            }
        }
    }

    unsafe {
        rt.PopAxisAlignedClip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_selection_and_word_navigation_in_time_field() {
        let mut f = TextFieldState::new();
        f.set_text("09:15".to_string());
        assert_eq!(f.cursor, 5);
        assert_eq!(f.selection_range(), None);

        // Ctrl+Shift+Left selects "15"
        f.move_left(true, true);
        assert_eq!(f.selection_range(), Some((3, 5)));
        assert_eq!(f.selected_text(), "15");

        // Typing replaces selection
        assert!(f.insert_str("45", 12));
        assert_eq!(f.as_str(), "09:45");
        assert_eq!(f.cursor, 5);
        assert_eq!(f.selection_range(), None);

        // Ctrl+A selects all
        f.select_all();
        assert_eq!(f.selection_range(), Some((0, 5)));
        assert_eq!(f.selected_text(), "09:45");

        // Left without shift collapses to start
        f.move_left(false, false);
        assert_eq!(f.cursor, 0);
        assert_eq!(f.selection_range(), None);

        // Ctrl+Shift+Right selects "09"
        f.move_right(true, true);
        assert_eq!(f.selected_text(), "09");

        // Cut removes selection and returns it
        assert_eq!(f.cut(), Some("09".to_string()));
        assert_eq!(f.as_str(), ":45");
        assert_eq!(f.cursor, 0);
    }

    #[test]
    fn home_end_delete_and_ctrl_backspace() {
        let mut f = TextFieldState::new();
        f.set_text("hello world".to_string());

        f.move_home(false);
        assert_eq!(f.cursor, 0);
        assert!(f.delete(true));
        assert_eq!(f.as_str(), "world");

        f.move_end(true);
        assert_eq!(f.selected_text(), "world");
        assert!(f.backspace(false));
        assert_eq!(f.as_str(), "");
    }
}
