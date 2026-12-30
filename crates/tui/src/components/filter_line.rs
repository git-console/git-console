//! The `/` filter of a list (NEX-41, NEX-159): the text being typed, the
//! last filter that parsed, and how it shows. The PR list and the feeds
//! (activity, landed, `:next`, `:ci`) share it, so the keys, the error and
//! the count of hidden rows are the same in each. The grammar is
//! `gic_core::filter`; each kind of row names its own fields.
//!
//! After a field's token (`repo:`, `@`, `is:`, …) a popup above the
//! line offers values, from the lists the session sent (NEX-179). It
//! works as in the `:` bar: ↑ and ↓ (or Ctrl-P and Ctrl-N) choose while
//! it shows, Tab, or → and Ctrl-F at the end, accept the ghost text, and
//! Enter after ↑ or ↓ accepts the chosen row. With no popup, ↑ and ↓
//! move the list.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::complete::{Completion, Values};
use gic_core::filter::{Fields, Query, shown_words};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::completion::{Completer, draw_panel};
use super::input::{LineInput, Outcome};
use super::text::{clean, fit, line_width, span_width, width};
use crate::theme::Theme;

/// What a key did to the filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The applied filter changed: filter the rows again.
    Changed,
    /// Nothing for the rows: the text has an error, the cursor moved, or
    /// Enter left the input.
    Kept,
    /// Esc, or Enter on an empty line: no filter.
    Cleared,
    /// Up or Down: the owner moves its selection.
    Move(KeyCode),
}

/// A key the input takes, for the hint line only: its keys are handled
/// by the input, not by `keys::dispatch`.
pub(crate) const fn typing_key(hint: &'static str, label: &'static str) -> crate::keys::Entry {
    crate::keys::Entry {
        keys: &[],
        hint,
        label,
        priority: 1,
        group: crate::keys::Group::Navigate,
        short: label,
    }
}

const ENTER: crate::keys::Entry = typing_key("enter", "apply");
const TAB: crate::keys::Entry = typing_key("tab", "complete");
/// A new filter: Esc clears it.
pub(crate) const TYPING_NEW: [crate::keys::Entry; 3] = [ENTER, typing_key("esc", "clear"), TAB];
/// A filter being refined: Esc puts it back (NEX-271).
pub(crate) const TYPING_REFINE: [crate::keys::Entry; 3] = [ENTER, typing_key("esc", "undo"), TAB];
/// The same for a literal text (the diff's `/`, NEX-296): nothing to
/// complete.
const LITERAL_NEW: [crate::keys::Entry; 2] = [ENTER, typing_key("esc", "clear")];
const LITERAL_REFINE: [crate::keys::Entry; 2] = [ENTER, typing_key("esc", "undo")];

pub struct FilterLine<R: ?Sized> {
    input: LineInput,
    /// The error of the current text, if it does not parse.
    error: Option<String>,
    /// The last filter that parsed; the list shows its result.
    applied: Query<R>,
    /// The input has focus: keys type into it.
    editing: bool,
    /// The value completion's chosen row (NEX-179).
    completer: Completer,
    /// The applied text when `/` reopened the input: Esc puts it back
    /// and leaves the input, and only a second Esc clears the filter
    /// (NEX-271, founder 2026-11-01). `None` for a new filter.
    before_edit: Option<String>,
}

/// The `/` of a view whose rows have no fields (NEX-389): the checks, the
/// path view and the x-ray tree.
pub type Literal = FilterLine<gic_core::filter::Shown<'static>>;

/// The literal filter `line` applies, for rows that borrow `'a`; `None`
/// with no text, when every row passes. Cast once per layout, not per
/// row. A view tests the texts it shows, cleaned, so hidden characters
/// never match (NEX-243).
pub fn literal<'a>(line: Option<&Literal>) -> Option<Query<gic_core::filter::Shown<'a>>> {
    line.map(FilterLine::applied)
        .filter(|q| !q.is_empty())
        .map(Query::cast)
}

#[cfg(test)]
thread_local! {
    /// How many `Searched` this thread made: a test checks that a key
    /// makes none (review of #557).
    static MADE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many `Searched` this thread made.
#[cfg(test)]
pub(crate) fn made() -> usize {
    MADE.with(std::cell::Cell::get)
}

/// Texts cleaned as a view shows them, and in lower case, made when the
/// rows change: a key then only compares (NEX-389).
#[derive(Debug, Clone, Default)]
pub struct Searched {
    texts: Vec<String>,
    lower: Vec<String>,
}

impl Searched {
    /// `texts` as shown (cleaned by the caller).
    pub fn new(texts: Vec<String>) -> Self {
        #[cfg(test)]
        MADE.with(|m| m.set(m.get() + 1));
        let lower = texts
            .iter()
            .map(|t| {
                if t.is_ascii() {
                    t.to_ascii_lowercase()
                } else {
                    t.to_lowercase()
                }
            })
            .collect();
        Self { texts, lower }
    }

    /// Whether `q` (from `literal`) keeps the row; with no filter, yes.
    pub fn passes<'a>(&'a self, q: Option<&Query<gic_core::filter::Shown<'a>>>) -> bool {
        q.is_none_or(|q| {
            q.matches(
                &gic_core::filter::Shown::lowered(&self.texts, &self.lower),
                0,
            )
        })
    }
}

/// Add or remove a facet in the same input that `/` edits.
pub fn toggle<R: Fields + ?Sized>(line: &mut Option<FilterLine<R>>, word: &str) -> Step {
    let filter = line.get_or_insert_with(FilterLine::new);
    let text = gic_core::filter::toggle_word(filter.text(), word);
    let changed = filter.set_text(&text);
    filter.stop_editing();
    if text.is_empty() {
        Step::Cleared
    } else if changed {
        Step::Changed
    } else {
        Step::Kept
    }
}

impl<R: Fields + ?Sized> Default for FilterLine<R> {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: Fields + ?Sized> FilterLine<R> {
    /// An empty filter with the keys, as `/` opens it.
    pub fn new() -> Self {
        Self {
            input: LineInput::default(),
            error: None,
            applied: Query::default(),
            editing: true,
            completer: Completer::default(),
            before_edit: None,
        }
    }

    pub fn applied(&self) -> &Query<R> {
        &self.applied
    }

    pub fn text(&self) -> &str {
        self.input.value()
    }

    pub fn editing(&self) -> bool {
        self.editing
    }

    /// The keys the input takes, for the hint line while the user types
    /// (NEX-259, founder 2026-11-02): Esc puts back the filter being
    /// refined, else clears it.
    pub fn typing_hints(&self) -> &'static [crate::keys::Entry] {
        match (self.before_edit.is_some(), R::LITERAL) {
            (true, false) => &TYPING_REFINE,
            (false, false) => &TYPING_NEW,
            (true, true) => &LITERAL_REFINE,
            (false, true) => &LITERAL_NEW,
        }
    }

    /// `/` again: the keys go back to the input, and the filter as it is
    /// applied now is kept for Esc.
    pub fn edit(&mut self) {
        if !self.editing && !self.input.value().is_empty() {
            self.before_edit = Some(self.input.value().to_owned());
        }
        self.editing = true;
    }

    /// The list takes the keys again; the filter stays.
    pub fn stop_editing(&mut self) {
        self.editing = false;
        self.before_edit = None;
    }

    /// Replace the text (a facet chosen, NEX-159). `true` when the applied
    /// filter changed.
    pub fn set_text(&mut self, text: &str) -> bool {
        self.input.set(text);
        self.completer.reset();
        self.parse()
    }

    /// The values for the word before the cursor: only while typing, with
    /// the cursor at the end of the line or of a word, as in the bar.
    fn completion(&self, values: &Values) -> Completion {
        if !self.editing || !(self.input.at_end() || self.input.at_word_end()) {
            return Completion::default();
        }
        gic_core::filter::complete::<R>(self.input.before_cursor(), values)
    }

    /// Put the chosen value in the line, in place of the word before the
    /// cursor; the rest of the line stays.
    fn accept(&mut self, c: &Completion) -> Step {
        let before = self.input.before_cursor();
        let after = &self.input.value()[before.len()..];
        let Some((line, cursor)) = self.completer.accepted(before, after, c) else {
            return Step::Kept;
        };
        self.input.set_at(&line, cursor);
        self.completer.reset();
        if self.parse() {
            Step::Changed
        } else {
            Step::Kept
        }
    }

    /// Parse the text; on success it is the filter.
    fn parse(&mut self) -> bool {
        match Query::parse(self.input.value()) {
            Ok(parsed) => {
                self.error = None;
                let changed = parsed != self.applied;
                self.applied = parsed;
                changed
            }
            // Keep showing the last good result; the line shows the error.
            Err(e) => {
                self.error = Some(e);
                false
            }
        }
    }

    /// A key while the input has focus; `values` complete a token.
    pub fn key(&mut self, key: KeyEvent, values: &Values) -> Step {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let c = self.completion(values);
        let n = c.candidates.len();
        let down = (plain && key.code == KeyCode::Down) || (ctrl && key.code == KeyCode::Char('n'));
        let up = (plain && key.code == KeyCode::Up) || (ctrl && key.code == KeyCode::Char('p'));
        // The popup takes ↑ and ↓ while it shows (founder, NEX-179).
        if (up || down) && n > 0 {
            self.completer.choose(down, n);
            return Step::Kept;
        }
        match key.code {
            KeyCode::Tab if plain => return self.accept(&c),
            KeyCode::Right | KeyCode::Char('f')
                if self.input.at_end()
                    && (key.code == KeyCode::Right || ctrl)
                    && self
                        .completer
                        .ghost(self.input.before_cursor(), &c)
                        .is_some() =>
            {
                return self.accept(&c);
            }
            KeyCode::Enter if self.completer.moved() && n > 0 => return self.accept(&c),
            _ => {}
        }
        let outcome = self.input.handle_key(key);
        if outcome == Outcome::Changed {
            self.completer.reset();
        }
        match outcome {
            Outcome::Changed if self.parse() => Step::Changed,
            Outcome::Changed | Outcome::Moved => Step::Kept,
            Outcome::Submit if self.input.value().trim().is_empty() => Step::Cleared,
            Outcome::Submit => {
                if self.error.is_none() {
                    self.stop_editing();
                }
                Step::Kept
            }
            // Esc while refining: the filter as it was, and the list takes
            // the keys again.
            Outcome::Cancel => match self.before_edit.take() {
                Some(text) => {
                    let changed = self.set_text(&text);
                    self.stop_editing();
                    if changed { Step::Changed } else { Step::Kept }
                }
                None => Step::Cleared,
            },
            Outcome::Other => match key.code {
                KeyCode::Up | KeyCode::Down => Step::Move(key.code),
                _ => Step::Kept,
            },
        }
    }

    /// Pasted text while the input has focus.
    pub fn paste(&mut self, text: &str) -> Step {
        if self.input.paste(text) != Outcome::Changed {
            return Step::Kept;
        }
        self.completer.reset();
        if self.parse() {
            Step::Changed
        } else {
            Step::Kept
        }
    }

    /// Something to show: a filter, or the input.
    pub fn shown(&self) -> bool {
        self.editing || !self.applied.is_empty()
    }

    /// `/[repo:x] fix (12 of 347) `: each field term a chip, then how many
    /// rows pass of how many there are, so hidden rows are always counted.
    /// While the text does not parse, the count is the last good
    /// filter's, and says so (NEX-55).
    pub fn chips(&self, t: &Theme, shown: usize, total: usize) -> Vec<Span<'static>> {
        self.chips_with(t, &format!("{shown} of {total}"))
    }

    /// `chips` with the view's own words for what passes (the diff's
    /// `3 matches in 1 of 3 hunks, 1 of 7 files`, NEX-296).
    pub fn chips_with(&self, t: &Theme, count: &str) -> Vec<Span<'static>> {
        // Chips need the surface tone; without it, brackets (NEX-254).
        let colour = t.toned();
        let mut spans = vec![Span::styled("/", if colour { t.accent } else { t.key })];
        for (i, w) in shown_words::<R>(self.input.value()).into_iter().enumerate() {
            if i > 0 || colour {
                spans.push(Span::raw(" "));
            }
            let text = clean(&w.text);
            if colour {
                // A chip on the surface tone (NEX-254).
                spans.push(Span::styled(format!(" {text} "), t.surface.patch(t.body)));
            } else if w.field {
                // Brackets mark a chip without colour (ADR 0005).
                spans.push(Span::styled(format!("[{text}]"), t.key));
            } else {
                spans.push(Span::styled(text, t.key));
            }
        }
        let last_good = if self.error.is_some() {
            "last good filter: "
        } else {
            ""
        };
        // The narrowed count in warn: a filtered list never looks like the
        // whole set (NEX-254, ku).
        let count = if colour {
            Span::styled(format!("  {last_good}{count} "), t.warn)
        } else {
            Span::styled(format!(" ({last_good}{count}) "), t.key)
        };
        spans.push(count);
        spans
    }

    /// The input on one row, with the error after it, and the ghost text
    /// of a value from `values`.
    pub fn render_input(&self, frame: &mut Frame, area: Rect, t: &Theme, values: &Values) {
        self.render_counted(frame, area, t, values, None);
    }

    /// The input, with what passes at the right end: what the filter hides
    /// is counted while it is typed, also by a filter that has an error.
    fn render_counted(
        &self,
        frame: &mut Frame,
        area: Rect,
        t: &Theme,
        values: &Values,
        passing: Option<(usize, usize)>,
    ) {
        let count = passing.filter(|_| !self.input.value().trim().is_empty());
        let count = count.map(|(shown, total)| match &self.error {
            // The rows are those of the filter before.
            Some(_) => format!("last good filter · {shown} of {total} "),
            None => format!("{shown} of {total} "),
        });
        let count_w = count.as_deref().map_or(0, |c| width(c) + 2);
        // Both the error and what hides the rows; short of room, the count
        // stays whole and the error is cut.
        let typed = 2 + width(self.input.value()) + 2;
        let room = usize::from(area.width).saturating_sub(typed.max(12));
        let err = (self.error.as_deref())
            .map(|e| fit(e, room.saturating_sub(count_w + 2), t.icons.ellipsis))
            .map(|e| e.trim_end().to_owned())
            .filter(|e| !e.is_empty() && e != t.icons.ellipsis);
        let mut spans = Vec::new();
        if let Some(e) = err {
            spans.push(Span::styled(format!("  {e}"), t.alert));
        }
        if let Some(c) = count {
            let sep = if spans.is_empty() { "  " } else { " · " };
            spans.push(Span::styled(format!("{sep}{c}"), t.warn));
        }
        let cells: usize = spans.iter().map(span_width).sum();
        let [field, note] = Layout::horizontal([
            Constraint::Fill(1),
            Constraint::Length(u16::try_from(cells).unwrap_or(0)),
        ])
        .areas(area);
        let c = self.completion(values);
        let ghost = self
            .completer
            .ghost(self.input.before_cursor(), &c)
            .map(|g| Span::styled(clean(&g), t.muted));
        self.input
            .render_with_ghost(frame, field, Span::styled(" /", t.key), Style::new(), ghost);
        frame.render_widget(crate::components::text::Row(Line::from(spans)), note);
    }

    /// `/… (12 of 347) `: the count alone, where the words do not fit.
    fn count_only(&self, t: &Theme, shown: usize, total: usize) -> [Span<'static>; 1] {
        let last_good = if self.error.is_some() {
            "last good filter: "
        } else {
            ""
        };
        [Span::styled(
            format!("/{} ({last_good}{shown} of {total}) ", t.icons.ellipsis),
            t.key,
        )]
    }

    /// The row a view gives its filter (NEX-159): the input while typing,
    /// else the chips and the count, and how to clear it. The cells it
    /// used.
    pub fn render_row(
        &self,
        frame: &mut Frame,
        area: Rect,
        t: &Theme,
        values: &Values,
        (shown, total): (usize, usize),
    ) -> usize {
        if self.editing {
            self.render_counted(frame, area, t, values, Some((shown, total)));
            return usize::from(area.width);
        }
        let mut spans = vec![Span::raw(" ")];
        spans.extend(self.chips(t, shown, total));
        // Narrow: the count stays, the words go.
        if spans.iter().map(span_width).sum::<usize>() > usize::from(area.width) {
            spans.truncate(1);
            spans.extend(self.count_only(t, shown, total));
        }
        spans.push(Span::styled("· esc clears", t.muted));
        let line = Line::from(spans);
        let used = line_width(&line);
        frame.render_widget(crate::components::text::Row(line), area);
        used
    }

    /// `render_row` while the rows are not known: no count (NEX-304).
    pub fn render_row_uncounted(&self, frame: &mut Frame, area: Rect, t: &Theme, values: &Values) {
        if self.editing {
            return self.render_input(frame, area, t, values);
        }
        let mut spans = vec![Span::raw(" ")];
        spans.extend(self.chips(t, 0, 0));
        // The count is the last one.
        spans.pop();
        spans.push(Span::styled(" · esc clears", t.muted));
        frame.render_widget(crate::components::text::Row(Line::from(spans)), area);
    }

    /// The values offered for the token at the cursor, in a popup at the
    /// bottom of `area` (the rows above the input). Draw it after the
    /// rows, so it covers them.
    pub fn render_popup(&self, frame: &mut Frame, area: Rect, t: &Theme, values: &Values) {
        let c = self.completion(values);
        let room = usize::from(area.width).saturating_sub(2);
        let space = usize::from(area.height).saturating_sub(1);
        let (title, rows) = self.completer.popup(
            &c,
            room,
            space,
            t,
            "up/down choose · tab accepts · esc clears",
        );
        draw_panel(frame, area, &title, rows, t);
    }
}
