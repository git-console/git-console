//! Popups over a view (NEX-135): a list with a chosen row, and for the
//! help (`?`) and the diff's file picker (`f`) a line that filters it.
//! The reviewer picker uses the chosen row only. One type keeps the keys,
//! the clamp and the scroll the same in each.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::input::{LineInput, Outcome};
use crate::theme::Theme;

/// The chosen row of a list. It stays on a row that exists.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Choice(usize);

impl Choice {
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

    /// The chosen row, if the list has `rows` rows.
    pub fn of(self, rows: usize) -> Option<usize> {
        (rows > 0).then(|| self.0.min(rows - 1))
    }

    fn clamp(&mut self, rows: usize) {
        self.0 = self.0.min(rows.saturating_sub(1));
    }
}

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
    /// Esc: it closes, nothing chosen.
    Closed,
    /// Enter: it closes on this row, or on none when nothing matches.
    Chosen(Option<usize>),
}

/// How a [`Filter`] looks.
pub struct Look<'a> {
    /// The title on its frame: what it lists and its keys.
    pub title: &'a str,
    /// Before the typed text: the key that opened it.
    pub prefix: &'static str,
    pub max_width: u16,
    /// The most list rows it grows to.
    pub max_rows: usize,
    /// What it says when nothing matches.
    pub empty: &'static str,
}

/// A list to filter by typing: Up and Down choose, Enter picks, Esc
/// closes.
#[derive(Debug, Default)]
pub struct Filter {
    input: LineInput,
    choice: Choice,
}

impl Filter {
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

    /// A key; `rows` counts the rows that match a text.
    pub fn key(&mut self, key: KeyEvent, rows: impl Fn(&str) -> usize) -> Step {
        match self.input.handle_key(key) {
            Outcome::Changed => self.choice = Choice::default(),
            Outcome::Cancel => return Step::Closed,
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
            lines.push((Line::styled(look.empty, t.dim), None));
        }
        let width = area.width.saturating_sub(4).min(look.max_width);
        let height = u16::try_from(lines.len().min(look.max_rows) + 4)
            .unwrap_or(u16::MAX)
            .min(area.height.saturating_sub(2));
        let rect = centred(area, width, height);
        frame.render_widget(Clear, rect);
        let block = t.block(look.title);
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
        let chosen = Some(self.choice.get());
        let line = lines.iter().position(|(_, n)| *n == chosen).unwrap_or(0);
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(skip_to(line, usize::from(list.height)))
            .map(|(line, n)| {
                if n == chosen {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(shown), list);
    }
}
