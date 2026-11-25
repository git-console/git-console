//! Popups over a view (NEX-135): a list with a chosen row, and for the
//! help (`?`) and the diff's files pane (`/`) a line that filters it.
//! The reviewer picker uses the chosen row only. One type keeps the keys,
//! the clamp and the scroll the same in each.
//!
//! A popup opened again starts on the row it last had chosen (NEX-246):
//! its owner keeps a [`Memory`] (or [`Memories`], per scope) and opens
//! with [`Memory::find`]. The row is found by its key (a path, a value,
//! an action), never by its place: the list can change between openings.
//! The typed text does not come back. A popup whose rows write or copy
//! opens with [`Memory::find_key`] only: a row in the gone one's place
//! is another action, and Enter must never run it unasked.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::input::{LineInput, Outcome};
use crate::theme::Theme;

/// Rows PgUp and PgDn move in a popup list.
const PAGE: usize = 10;

/// The chosen row of a list. It stays on a row that exists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Choice(usize);

impl Choice {
    /// Row `row`; a list with fewer rows clamps it.
    pub fn at(row: usize) -> Self {
        Self(row)
    }

    pub fn get(self) -> usize {
        self.0
    }

    /// The next row, in a list of `rows`.
    pub fn down(&mut self, rows: usize) {
        self.0 = (self.0 + 1).min(rows.saturating_sub(1));
    }

    pub fn up(&mut self) {
        self.0 = self.0.saturating_sub(1);
    }

    /// A key that moves the choice in a list of `rows` (NEX-278): the
    /// same in every popup. `j` `k` and the arrows a row, `g` `G` and
    /// Home End to the ends, PgUp PgDn a page. Returns whether it is one.
    pub fn key(&mut self, key: &KeyEvent, rows: usize) -> bool {
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let last = rows.saturating_sub(1);
        match key.code {
            KeyCode::Down | KeyCode::Char('j') => self.down(rows),
            KeyCode::Up | KeyCode::Char('k') => self.up(),
            KeyCode::Home | KeyCode::Char('g') => self.0 = 0,
            KeyCode::End | KeyCode::Char('G') => self.0 = last,
            KeyCode::PageDown => self.0 = (self.0 + PAGE).min(last),
            KeyCode::PageUp => self.0 = self.0.saturating_sub(PAGE),
            _ => return false,
        }
        true
    }

    /// The chosen row, if the list has `rows` rows.
    pub fn of(self, rows: usize) -> Option<usize> {
        (rows > 0).then(|| self.0.min(rows - 1))
    }

    fn clamp(&mut self, rows: usize) {
        self.0 = self.0.min(rows.saturating_sub(1));
    }
}

/// Where a popup was when it closed (NEX-246): the key of its chosen
/// row, and the row's place in its whole list for when the key is gone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Memory<K>(Option<(K, usize)>);

impl<K> Default for Memory<K> {
    fn default() -> Self {
        Self(None)
    }
}

impl<K> Memory<K> {
    /// The popup closed on row `row` of its whole list (not filtered),
    /// whose key is `key`.
    pub fn keep(&mut self, key: K, row: usize) {
        self.0 = Some((key, row));
    }

    /// The row to open on, in a list whose rows have `keys`, in order:
    /// the row with the kept key; when it is gone, the kept place (the
    /// last row, if the list is now shorter). `None` when nothing is kept
    /// or the list is empty: the owner opens where it always did.
    pub fn find<Q>(&self, keys: impl IntoIterator<Item = Q>) -> Option<usize>
    where
        K: PartialEq<Q>,
    {
        let (key, row) = self.0.as_ref()?;
        let mut rows = 0;
        for (i, q) in keys.into_iter().enumerate() {
            if *key == q {
                return Some(i);
            }
            rows = i + 1;
        }
        (rows > 0).then(|| (*row).min(rows - 1))
    }

    /// The row with the kept key, or `None`: never another row in its
    /// place. For popups whose rows write or copy.
    pub fn find_key<Q>(&self, keys: impl IntoIterator<Item = Q>) -> Option<usize>
    where
        K: PartialEq<Q>,
    {
        let (key, _) = self.0.as_ref()?;
        keys.into_iter().position(|q| *key == q)
    }
}

/// A [`Memory`] per scope (a PR, a kind of view), for the newest `cap`
/// scopes: a popup whose rows depend on what it opens over.
#[derive(Debug, Clone)]
pub struct Memories<S, K> {
    cap: usize,
    /// The oldest first.
    list: Vec<(S, Memory<K>)>,
}

impl<S: PartialEq, K> Memories<S, K> {
    pub fn new(cap: usize) -> Self {
        Self {
            cap,
            list: Vec::new(),
        }
    }

    /// [`Memory::keep`] for `scope`; it becomes the newest.
    pub fn keep(&mut self, scope: S, key: K, row: usize) {
        self.list.retain(|(s, _)| *s != scope);
        let mut memory = Memory::default();
        memory.keep(key, row);
        self.list.push((scope, memory));
        if self.list.len() > self.cap {
            self.list.remove(0);
        }
    }

    /// [`Memory::find`] for `scope`; `None` for a scope with no memory.
    pub fn find<Q>(&self, scope: &S, keys: impl IntoIterator<Item = Q>) -> Option<usize>
    where
        K: PartialEq<Q>,
    {
        self.get(scope)?.find(keys)
    }

    /// [`Memory::find_key`] for `scope`.
    pub fn find_key<Q>(&self, scope: &S, keys: impl IntoIterator<Item = Q>) -> Option<usize>
    where
        K: PartialEq<Q>,
    {
        self.get(scope)?.find_key(keys)
    }

    fn get(&self, scope: &S) -> Option<&Memory<K>> {
        self.list.iter().find(|(s, _)| s == scope).map(|(_, m)| m)
    }

    pub fn clear(&mut self) {
        self.list.clear();
    }
}

/// PRs whose popups the app keeps a memory for (NEX-246): the diff's
/// files pane and the reviewer picker.
pub const PRS_KEPT: usize = 50;

/// Lines to skip so that `line` shows in `height` rows.
pub fn skip_to(line: usize, height: usize) -> usize {
    line.saturating_sub(height.saturating_sub(1))
}

/// A box of `width` by `height` in the middle of `area`.
pub fn centred(area: Rect, width: u16, height: u16) -> Rect {
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}

/// What a key did to a [`Filter`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// It stays open.
    Open,
    /// Esc: it closes on this row, but does nothing with it. The owner
    /// keeps the row for the next opening (NEX-246).
    Closed(Option<usize>),
    /// Enter: it closes on this row, or on none when nothing matches.
    Chosen(Option<usize>),
}

/// Dim the whole frame drawn so far, before a popup draws over it: the
/// view stays where it was, behind (design.md: "a box over a statically
/// dimmed view", NEX-259). The theme picker does not: it previews.
pub fn backdrop(frame: &mut Frame) {
    let area = frame.area();
    frame
        .buffer_mut()
        .set_style(area, Style::new().add_modifier(Modifier::DIM));
}

/// `line` with the cursor in its first cell, in the accent, when that
/// cell is a space: the chosen row of a popup's list, as in the views.
pub fn with_cursor(line: Line<'static>, t: &Theme) -> Line<'static> {
    let mut spans = line.spans;
    let Some(first) = spans.first_mut() else {
        return Line::from(spans).style(line.style);
    };
    let Some(rest) = first.content.strip_prefix(' ').map(str::to_owned) else {
        return Line::from(spans).style(line.style);
    };
    let style = first.style;
    *first = Span::styled(rest, style);
    spans.insert(0, Span::styled(t.icons.cursor, t.accent));
    Line::from(spans).style(line.style)
}

/// How a [`Filter`] looks.
pub struct Look<'a> {
    /// The title on its frame: what it lists.
    pub title: &'a str,
    /// Its keys, on the bottom border (`Theme::popup`).
    pub keys: &'a [(&'a str, &'a str)],
    /// Before the typed text: the key that opened it.
    pub prefix: &'static str,
    pub max_width: u16,
    /// The most list rows it grows to.
    pub max_rows: usize,
    /// What it says when nothing matches.
    pub empty: &'static str,
    /// The width of one column, when the list may flow into up to three
    /// side by side (the `?` help, NEX-257); 0 keeps one column.
    pub column: u16,
}

/// A list to filter by typing: Up and Down choose, Enter picks, Esc
/// closes.
#[derive(Debug, Default)]
pub struct Filter {
    input: LineInput,
    choice: Choice,
    /// Where its box first drew in an area: typing that narrows the list
    /// keeps the top there, so the line typed into never jumps (NEX-278).
    top: std::cell::Cell<Option<(Rect, u16)>>,
}

impl Filter {
    /// Open on `choice`, with no text typed (NEX-246).
    pub fn at(choice: Choice) -> Self {
        Self {
            choice,
            ..Self::default()
        }
    }

    /// The box of `width` by `height` in `area`: centred when it first
    /// draws there, then at the same top while it fits below it.
    fn placed(&self, area: Rect, width: u16, height: u16) -> Rect {
        let mut rect = centred(area, width, height);
        match self.top.get() {
            Some((was, y)) if was == area && y + height <= area.bottom() => rect.y = y,
            _ => self.top.set(Some((area, rect.y))),
        }
        rect
    }

    pub fn query(&self) -> &str {
        self.input.value()
    }

    /// Keep the chosen row inside a list that now has `rows` rows: its
    /// rows changed under it (NEX-181).
    pub fn clamp(&mut self, rows: usize) {
        self.choice.clamp(rows);
    }

    /// The chosen row. `render` shows rows less than `Look::max_rows`
    /// from it, so a long list needs to build only those (NEX-146).
    pub fn chosen(&self) -> usize {
        self.choice.get()
    }

    pub fn select(&mut self, row: usize) {
        self.choice = Choice::at(row);
    }

    /// A key that moves the chosen row, for an owner that keeps the
    /// letters for its own keys while no text is typed (NEX-298).
    pub fn step(&mut self, key: &KeyEvent, rows: usize) {
        self.choice.key(key, rows);
    }

    /// The typed line alone, for an owner that draws its own rows.
    pub fn render_input(&self, frame: &mut Frame, area: Rect, prefix: Span<'static>) {
        self.input.render(frame, area, prefix, Style::new());
    }

    /// Replace the typed text, the cursor at its end, on the first row:
    /// a completion put in the line.
    pub fn set(&mut self, text: &str) {
        self.input.set(text);
        self.choice = Choice::default();
    }

    /// Clear the typed text; the caller chooses the row again.
    pub fn clear(&mut self) {
        self.input.set("");
    }

    /// A key; `rows` counts the rows that match a text.
    pub fn key(&mut self, key: KeyEvent, rows: impl Fn(&str) -> usize) -> Step {
        // Letters, Home and End belong to the text; the arrows and PgUp
        // PgDn move (NEX-278).
        if matches!(key.code, KeyCode::PageDown | KeyCode::PageUp) {
            self.choice.key(&key, rows(self.query()));
            return Step::Open;
        }
        match self.input.handle_key(key) {
            Outcome::Changed => self.choice = Choice::default(),
            Outcome::Cancel => return Step::Closed(self.choice.of(rows(self.query()))),
            Outcome::Submit => return Step::Chosen(self.choice.of(rows(self.query()))),
            Outcome::Other => match key.code {
                KeyCode::Down => self.choice.down(rows(self.query())),
                KeyCode::Up => self.choice.up(),
                _ => {}
            },
            Outcome::Moved => {}
        }
        self.choice.clamp(rows(self.query()));
        Step::Open
    }

    pub fn paste(&mut self, text: &str) {
        if self.input.paste(text) == Outcome::Changed {
            self.choice = Choice::default();
        }
    }

    /// Draw it over `area`: the typed line, then `lines`. A line with
    /// `Some(n)` is row `n` of the list; `None` is a heading or a gap.
    pub fn render(
        &self,
        frame: &mut Frame,
        area: Rect,
        t: &Theme,
        look: &Look<'_>,
        mut lines: Vec<(Line<'static>, Option<usize>)>,
    ) {
        if lines.is_empty() {
            lines.push((Line::styled(look.empty, t.muted), None));
        }
        let chosen = Some(self.choice.get());
        // Side by side when every line fits at once, as k9s's help does.
        let most = area.width.saturating_sub(4);
        let room = usize::from(area.height.saturating_sub(6));
        let n = most.checked_div(look.column).map_or(1, |n| n.clamp(1, 3));
        if n > 1
            && let Some(columns) = flow(&lines, usize::from(n), room)
        {
            let tall = columns.iter().map(Vec::len).max().unwrap_or(0);
            // As wide as the columns it fills: one row needs one.
            let width = u16::try_from(columns.len()).unwrap_or(1) * look.column + 2;
            let height = u16::try_from(tall + 4).unwrap_or(u16::MAX);
            let rect = self.placed(area, width, height);
            backdrop(frame);
            frame.render_widget(Clear, rect);
            let block = t.popup(look.title, look.keys);
            let inner = block.inner(rect);
            frame.render_widget(block, rect);
            let field = Rect { height: 1, ..inner };
            self.input
                .render(frame, field, Span::styled(look.prefix, t.key), Style::new());
            let mut lines: Vec<Option<(Line<'static>, Option<usize>)>> =
                lines.into_iter().map(Some).collect();
            for (c, column) in columns.iter().enumerate() {
                let x = inner.x + u16::try_from(c).unwrap_or(0) * look.column;
                let rect = Rect {
                    x,
                    y: inner.y + 2,
                    width: look.column.min(inner.right().saturating_sub(x)),
                    height: inner.height.saturating_sub(2),
                };
                let shown: Vec<Line> = column
                    .iter()
                    .filter_map(|i| lines[*i].take())
                    // A line wider than its column ends in an ellipsis.
                    .map(|(line, n)| {
                        let line = super::status::fit_line(
                            line,
                            usize::from(look.column).saturating_sub(1),
                            t.icons.ellipsis,
                        );
                        if n == chosen {
                            with_cursor(line, t).style(t.selected)
                        } else {
                            line
                        }
                    })
                    .collect();
                frame.render_widget(Paragraph::new(shown), rect);
            }
            return;
        }
        let width = area.width.saturating_sub(4).min(look.max_width);
        let height = u16::try_from(lines.len().min(look.max_rows) + 4)
            .unwrap_or(u16::MAX)
            .min(area.height.saturating_sub(2));
        let rect = self.placed(area, width, height);
        backdrop(frame);
        frame.render_widget(Clear, rect);
        let block = t.popup(look.title, look.keys);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        if inner.height < 2 {
            return;
        }
        let [field, _, list] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(inner);
        self.input
            .render(frame, field, Span::styled(look.prefix, t.key), Style::new());
        let line = lines.iter().position(|(_, n)| *n == chosen).unwrap_or(0);
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(skip_to(line, usize::from(list.height)))
            .map(|(line, n)| {
                // A line wider than the box ends in an ellipsis.
                let line = super::status::fit_line(
                    line,
                    usize::from(list.width).saturating_sub(1),
                    t.icons.ellipsis,
                );
                if n == chosen {
                    with_cursor(line, t).style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(shown), list);
    }
}

/// `lines` in up to `n` columns of at most `room` lines, as indexes,
/// or `None` when they do not fit. A section (lines between empty ones)
/// stays in one column; columns are as even as the sections allow.
fn flow(
    lines: &[(Line<'static>, Option<usize>)],
    n: usize,
    room: usize,
) -> Option<Vec<Vec<usize>>> {
    let gap = |i: usize| lines[i].1.is_none() && super::text::line_width(&lines[i].0) == 0;
    let mut sections: Vec<Vec<usize>> = vec![Vec::new()];
    for i in 0..lines.len() {
        if gap(i) {
            sections.push(Vec::new());
        } else if let Some(last) = sections.last_mut() {
            last.push(i);
        }
    }
    sections.retain(|s| !s.is_empty());
    let longest = sections.iter().map(Vec::len).max()?;
    let total: usize = sections.iter().map(Vec::len).sum::<usize>() + sections.len() - 1;
    // The shortest height at which the sections fill n columns or fewer.
    (longest.max(total.div_ceil(n))..=room).find_map(|height| {
        let mut columns: Vec<Vec<usize>> = vec![Vec::new()];
        for section in &sections {
            let column = columns.last_mut().expect("one column at least");
            let with_gap = column.len() + usize::from(!column.is_empty()) + section.len();
            if with_gap <= height {
                if !column.is_empty() {
                    // The gap between sections is an empty line again.
                    column.push(section[0].saturating_sub(1));
                }
                column.extend(section);
            } else {
                columns.push(section.clone());
            }
        }
        (columns.len() <= n).then_some(columns)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-278 (M2): the keys every popup list moves by; Ctrl and Alt
    /// leave the choice alone, and other keys are not taken.
    #[test]
    fn a_choice_moves_by_the_same_keys_everywhere() {
        use crossterm::event::KeyModifiers;
        let at = |start: usize, code: KeyCode| {
            let mut c = Choice::at(start);
            let took = c.key(&KeyEvent::from(code), 25);
            (took, c.get())
        };
        assert_eq!(at(3, KeyCode::Char('j')), (true, 4));
        assert_eq!(at(3, KeyCode::Up), (true, 2));
        assert_eq!(at(3, KeyCode::Char('G')), (true, 24));
        assert_eq!(at(3, KeyCode::End), (true, 24));
        assert_eq!(at(20, KeyCode::Char('g')), (true, 0));
        assert_eq!(at(20, KeyCode::Home), (true, 0));
        assert_eq!(at(3, KeyCode::PageDown), (true, 13));
        assert_eq!(at(20, KeyCode::PageDown), (true, 24));
        assert_eq!(at(13, KeyCode::PageUp), (true, 3));
        assert_eq!(at(3, KeyCode::PageUp), (true, 0));
        assert_eq!(at(3, KeyCode::Char('x')), (false, 3));
        let mut c = Choice::at(3);
        let ctrl_g = KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL);
        assert!(!c.key(&ctrl_g, 25));
        assert_eq!(c.get(), 3);
        let mut empty = Choice::default();
        assert!(empty.key(&KeyEvent::from(KeyCode::End), 0));
        assert_eq!(empty.get(), 0);
    }

    /// NEX-278 (M2): a list with a filter line moves a page with PgUp
    /// and PgDn; letters, Home and End stay with the text.
    #[test]
    fn a_filter_pages_and_keeps_letters_as_text() {
        let mut f = Filter::default();
        let _ = f.key(KeyEvent::from(KeyCode::PageDown), |_| 25);
        assert_eq!(f.chosen(), 10);
        let _ = f.key(KeyEvent::from(KeyCode::PageUp), |_| 25);
        assert_eq!(f.chosen(), 0);
        let _ = f.key(KeyEvent::from(KeyCode::Char('G')), |_| 25);
        assert_eq!((f.query(), f.chosen()), ("G", 0));
    }

    /// NEX-246: the kept key's row wherever it is now; when it is gone,
    /// the kept place, clamped; nothing for an empty list or no memory.
    #[test]
    fn a_memory_finds_its_row_by_key_then_by_place() {
        let mut m = Memory::<String>::default();
        assert_eq!(m.find(["a", "b"]), None, "nothing kept");
        m.keep("c".into(), 2);
        assert_eq!(m.find(["c", "a", "b"]), Some(0), "moved up");
        assert_eq!(m.find(["a", "b", "x", "y"]), Some(2), "gone: its place");
        assert_eq!(m.find(["a"]), Some(0), "gone: the last row");
        assert_eq!(m.find(Vec::<&str>::new()), None, "empty");
        // A write or a copy: its key only, never a row in its place.
        assert_eq!(m.find_key(["a", "c"]), Some(1));
        assert_eq!(m.find_key(["a", "b", "x"]), None, "gone");
    }

    /// Each scope keeps its own; the oldest goes past the cap.
    #[test]
    fn memories_keep_the_newest_scopes() {
        let mut m = Memories::<u8, &str>::new(2);
        m.keep(1, "a", 0);
        m.keep(2, "b", 1);
        assert_eq!(m.find(&1, ["x", "a"]), Some(1));
        assert_eq!(m.find(&3, ["a"]), None, "no memory for the scope");
        m.keep(1, "x", 0);
        m.keep(3, "c", 0);
        assert_eq!(m.find(&2, ["b"]), None, "the oldest went");
        assert_eq!(m.find(&1, ["a", "x"]), Some(1), "kept again: newest");
    }
}
