//! A one-line text input (NEX-41, ADR 0018): tui-input's editing core with
//! our own key map. tui-input's crossterm map binds Alt only as META, which
//! crossterm does not report for Alt, and its Ctrl-W stops at punctuation;
//! readline users expect otherwise (`docs/research/engineering/17-...`).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use tui_input::{Input, InputRequest};

use super::text::width;

/// Longest text a paste may leave in the input. Host text reaches the input
/// only through completion, and only text that cleaning leaves as it is
/// (NEX-179); a huge paste would still be slow and pointless here.
pub const MAX_CHARS: usize = 1_024;

/// What a key did to the input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The text changed.
    Changed,
    /// Only the cursor moved, or nothing happened.
    Moved,
    /// Enter.
    Submit,
    /// Esc or Ctrl-C.
    Cancel,
    /// A key the input does not use (Up, Down, Tab): the owner decides.
    Other,
}

#[derive(Debug, Default, Clone)]
pub struct LineInput {
    inner: Input,
}

impl LineInput {
    pub fn with_value(text: &str) -> Self {
        let mut input = Self::default();
        input.insert(text);
        input
    }

    pub fn value(&self) -> &str {
        self.inner.value()
    }

    /// Replace the text; the cursor goes to the end.
    pub fn set(&mut self, text: &str) {
        *self = Self::with_value(text);
    }

    /// Replace the text; the cursor goes after `cursor` characters.
    pub fn set_at(&mut self, text: &str, cursor: usize) {
        self.set(text);
        self.inner = std::mem::take(&mut self.inner).with_cursor(cursor);
    }

    /// The text before the cursor.
    pub fn before_cursor(&self) -> &str {
        let at = self
            .value()
            .char_indices()
            .nth(self.inner.cursor())
            .map_or(self.value().len(), |(i, _)| i);
        &self.value()[..at]
    }

    /// The cursor ends a word: a character that is not a space before it,
    /// and a space or the end after it (NEX-179).
    pub fn at_word_end(&self) -> bool {
        let before = self.before_cursor();
        let after = &self.value()[before.len()..];
        before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace())
            && after.chars().next().is_none_or(char::is_whitespace)
    }

    /// The cursor is after the last character.
    pub fn at_end(&self) -> bool {
        self.inner.cursor() == self.value().chars().count()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> Outcome {
        let m = key.modifiers;
        let ctrl = m.contains(KeyModifiers::CONTROL);
        // Alt arrives as ALT (ESC prefix, kitty) or, rarely, as META.
        let alt = m.intersects(KeyModifiers::ALT | KeyModifiers::META);
        // Cmd on macOS, with the kitty keyboard protocol only
        // (`docs/specs/terminals.md`, NEX-153).
        let sup = m.contains(KeyModifiers::SUPER);
        let req = match key.code {
            KeyCode::Enter => return Outcome::Submit,
            KeyCode::Esc => return Outcome::Cancel,
            KeyCode::Char('c') if ctrl => return Outcome::Cancel,
            KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::BackTab => {
                return Outcome::Other;
            }
            KeyCode::Char('w') if ctrl => return self.delete_to_space(),
            KeyCode::Left if sup => InputRequest::GoToStart,
            KeyCode::Right if sup => InputRequest::GoToEnd,
            KeyCode::Backspace if sup => InputRequest::DeleteFromStart,
            KeyCode::Delete if sup => InputRequest::DeleteTillEnd,
            KeyCode::Home => InputRequest::GoToStart,
            KeyCode::Char('a') if ctrl => InputRequest::GoToStart,
            KeyCode::End => InputRequest::GoToEnd,
            KeyCode::Char('e') if ctrl => InputRequest::GoToEnd,
            KeyCode::Left if ctrl || alt => InputRequest::GoToPrevWord,
            KeyCode::Right if ctrl || alt => InputRequest::GoToNextWord,
            KeyCode::Char('b') if alt => InputRequest::GoToPrevWord,
            KeyCode::Char('f') if alt => InputRequest::GoToNextWord,
            KeyCode::Left => InputRequest::GoToPrevChar,
            KeyCode::Char('b') if ctrl => InputRequest::GoToPrevChar,
            KeyCode::Right => InputRequest::GoToNextChar,
            KeyCode::Char('f') if ctrl => InputRequest::GoToNextChar,
            KeyCode::Backspace if ctrl || alt => InputRequest::DeletePrevWord,
            // Ctrl-H is Backspace in legacy terminals; Shift-Backspace too.
            KeyCode::Backspace => InputRequest::DeletePrevChar,
            KeyCode::Char('h') if ctrl => InputRequest::DeletePrevChar,
            KeyCode::Delete if ctrl || alt => InputRequest::DeleteNextWord,
            KeyCode::Char('d') if alt => InputRequest::DeleteNextWord,
            KeyCode::Delete => InputRequest::DeleteNextChar,
            KeyCode::Char('d') if ctrl => InputRequest::DeleteNextChar,
            KeyCode::Char('u') if ctrl => InputRequest::DeleteFromStart,
            KeyCode::Char('k') if ctrl => InputRequest::DeleteTillEnd,
            KeyCode::Char('y') if ctrl => InputRequest::Yank,
            KeyCode::Char(c) if !ctrl && !alt && !c.is_control() => {
                if self.value().chars().count() >= MAX_CHARS {
                    return Outcome::Moved;
                }
                InputRequest::InsertChar(c)
            }
            _ => return Outcome::Moved,
        };
        match self.inner.handle(req) {
            Some(changed) if changed.value => Outcome::Changed,
            _ => Outcome::Moved,
        }
    }

    /// Bracketed paste: one line, control characters as spaces, capped. A
    /// paste never submits.
    pub fn paste(&mut self, text: &str) -> Outcome {
        let before = self.value().to_owned();
        self.insert(text);
        if self.value() == before {
            Outcome::Moved
        } else {
            Outcome::Changed
        }
    }

    fn insert(&mut self, text: &str) {
        let room = MAX_CHARS.saturating_sub(self.value().chars().count());
        for c in text.chars().take(room) {
            let c = if c.is_control() { ' ' } else { c };
            self.inner.handle(InputRequest::InsertChar(c));
        }
    }

    /// Readline's Ctrl-W: delete back over spaces, then to the previous
    /// space, so `repo:org/name` goes as one word.
    fn delete_to_space(&mut self) -> Outcome {
        let before: Vec<char> = self.value().chars().take(self.inner.cursor()).collect();
        let spaces = before
            .iter()
            .rev()
            .take_while(|c| c.is_whitespace())
            .count();
        let word = before
            .iter()
            .rev()
            .skip(spaces)
            .take_while(|c| !c.is_whitespace())
            .count();
        for _ in 0..spaces + word {
            self.inner.handle(InputRequest::DeletePrevChar);
        }
        if spaces + word > 0 {
            Outcome::Changed
        } else {
            Outcome::Moved
        }
    }

    /// Draw `prefix` and the text into one row, scrolled so the cursor is
    /// visible, and place the terminal's own cursor there (IME input appears
    /// at the real cursor).
    pub fn render(&self, frame: &mut Frame, area: Rect, prefix: Span<'static>, style: Style) {
        self.render_with_ghost(frame, area, prefix, style, None);
    }

    /// The same, with `ghost` text after the end of the text, where it fits
    /// (a completion the user can accept).
    pub fn render_with_ghost(
        &self,
        frame: &mut Frame,
        area: Rect,
        prefix: Span<'static>,
        style: Style,
        ghost: Option<Span<'static>>,
    ) {
        let prefix_cells = width(&prefix.content);
        let room = usize::from(area.width).saturating_sub(prefix_cells + 1);
        let scroll = self.inner.visual_scroll(room);
        let mut shown = String::new();
        let mut cells = 0;
        let mut skipped = 0;
        for c in self.value().chars() {
            let w = width(&c.to_string());
            if skipped < scroll {
                skipped += w;
                continue;
            }
            if cells + w > room {
                break;
            }
            cells += w;
            shown.push(c);
        }
        let mut spans = vec![prefix, Span::styled(shown, style)];
        if let Some(ghost) = ghost.filter(|_| self.at_end()) {
            let fitted = super::text::fit(&ghost.content, room.saturating_sub(cells), "");
            let text = fitted.trim_end().to_owned();
            spans.push(Span::styled(text, ghost.style));
        }
        frame.render_widget(crate::components::text::Row(Line::from(spans)), area);
        let x = prefix_cells + self.inner.visual_cursor().saturating_sub(scroll);
        frame.set_cursor_position(Position::new(
            area.x
                + u16::try_from(x)
                    .unwrap_or(area.width)
                    .min(area.width.saturating_sub(1)),
            area.y,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    fn typed(text: &str) -> LineInput {
        let mut i = LineInput::default();
        for c in text.chars() {
            i.handle_key(key(KeyCode::Char(c), KeyModifiers::NONE));
        }
        i
    }

    #[test]
    fn ctrl_w_deletes_back_to_the_previous_space() {
        let mut i = typed("label:bug repo:org/name  ");
        assert_eq!(
            i.handle_key(key(KeyCode::Char('w'), KeyModifiers::CONTROL)),
            Outcome::Changed
        );
        assert_eq!(i.value(), "label:bug ");
    }

    /// Alt arrives as ALT; tui-input's own map only knows META.
    #[test]
    fn alt_word_motions_work_with_alt_and_meta() {
        for alt in [KeyModifiers::ALT, KeyModifiers::META] {
            let mut i = typed("one two three");
            i.handle_key(key(KeyCode::Char('b'), alt));
            i.handle_key(key(KeyCode::Char('d'), alt));
            assert_eq!(i.value(), "one two ", "{alt:?}");
        }
    }

    #[test]
    fn readline_keys() {
        let mut i = typed("hello world");
        i.handle_key(key(KeyCode::Char('a'), KeyModifiers::CONTROL));
        i.handle_key(key(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(i.value(), "");
        i.handle_key(key(KeyCode::Char('y'), KeyModifiers::CONTROL));
        assert_eq!(i.value(), "hello world", "Ctrl-Y puts back what was cut");
        i.handle_key(key(KeyCode::Char('h'), KeyModifiers::CONTROL));
        i.handle_key(key(KeyCode::Backspace, KeyModifiers::SHIFT));
        assert_eq!(i.value(), "hello wor");
        i.handle_key(key(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(i.value(), "");
    }

    /// NEX-153: Cmd+Backspace and Cmd+Delete delete to the start and the
    /// end of the line, Cmd+Left and Cmd+Right go there (kitty protocol).
    #[test]
    fn super_keys_work_on_the_whole_line() {
        let sup = KeyModifiers::SUPER;
        let mut i = typed("one two three");
        for _ in 0..6 {
            i.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        }
        assert_eq!(i.handle_key(key(KeyCode::Backspace, sup)), Outcome::Changed);
        assert_eq!(i.value(), " three");
        i.handle_key(key(KeyCode::Right, sup));
        assert!(i.at_end());
        i.handle_key(key(KeyCode::Left, sup));
        i.handle_key(key(KeyCode::Right, KeyModifiers::NONE));
        assert_eq!(i.handle_key(key(KeyCode::Delete, sup)), Outcome::Changed);
        assert_eq!(i.value(), " ");
    }

    #[test]
    fn control_keys_never_insert_text() {
        let mut i = LineInput::default();
        for c in ['x', 'z', 'j'] {
            i.handle_key(key(KeyCode::Char(c), KeyModifiers::CONTROL));
        }
        assert_eq!(i.value(), "");
        assert_eq!(
            i.handle_key(key(KeyCode::Enter, KeyModifiers::NONE)),
            Outcome::Submit
        );
        assert_eq!(
            i.handle_key(key(KeyCode::Esc, KeyModifiers::NONE)),
            Outcome::Cancel
        );
        assert_eq!(
            i.handle_key(key(KeyCode::Up, KeyModifiers::NONE)),
            Outcome::Other
        );
    }

    /// A paste with newlines is one line and never submits; it is capped.
    #[test]
    fn a_paste_is_one_clean_line() {
        let mut i = LineInput::default();
        assert_eq!(i.paste("a\nb\u{1b}[2Jc\r"), Outcome::Changed);
        assert_eq!(i.value(), "a b [2Jc ");
        i.paste(&"x".repeat(5_000));
        assert_eq!(i.value().chars().count(), MAX_CHARS);
    }
}
