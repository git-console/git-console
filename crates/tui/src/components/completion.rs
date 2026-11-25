//! Completion under a line input: the chosen row, the ghost text after the
//! cursor and the popup above the line (NEX-42, NEX-153). The `:` bar and
//! the `/` filter (NEX-179) share it, so Tab, → and the popup work the
//! same in both. What to offer comes from core (`complete::complete`,
//! `filter::complete`).

use std::cell::Cell;

use ngt_core::complete::{Candidate, Completion};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::text::{clean, fit, width};
use crate::theme::Theme;

/// Rows of completions the popup shows at most.
pub const POPUP_ROWS: usize = 8;

#[derive(Debug, Default)]
pub struct Completer {
    /// The chosen completion; 0 is the best.
    chosen: usize,
    /// ↑ or ↓ chose the row since the last edit: Enter takes it.
    moved: bool,
    /// The first popup row on screen. The frame moves it so that the
    /// chosen row shows.
    top: Cell<usize>,
}

impl Completer {
    /// The text changed: the best row again, at the top.
    pub fn reset(&mut self) {
        self.chosen = 0;
        self.moved = false;
        self.top.set(0);
    }

    /// Choose the best row again, without scrolling the popup.
    pub fn first(&mut self) {
        self.chosen = 0;
    }

    /// The chosen row, as an index into the candidates.
    pub fn chosen(&self) -> usize {
        self.chosen
    }

    pub fn moved(&self) -> bool {
        self.moved
    }

    /// The first row on screen, which the frame moves to keep the chosen
    /// row in view (the palette draws its own rows, NEX-257).
    pub fn top(&self) -> &Cell<usize> {
        &self.top
    }

    /// ↑ (`down` false) or ↓ among `n` rows, round at the ends.
    pub fn choose(&mut self, down: bool, n: usize) {
        if n == 0 {
            return;
        }
        let at = self.chosen.min(n - 1);
        self.chosen = if down { (at + 1) % n } else { (at + n - 1) % n };
        self.moved = true;
    }

    /// The rest of the chosen completion, if the typed word is its start:
    /// shown as ghost text. A quoted value matches with or without its
    /// opening quote typed; accepting adds the quote.
    pub fn ghost(&self, line: &str, c: &Completion) -> Option<String> {
        self.ghost_of(line, c, self.chosen)
    }

    /// `ghost` for candidate `at`: the palette (NEX-257) mixes candidates
    /// with actions, so its chosen row is not an index into them.
    pub fn ghost_of(&self, line: &str, c: &Completion, at: usize) -> Option<String> {
        let cand = c.candidates.get(at).filter(|k| !k.placeholder)?;
        let raw = &line[start(c, cand)..];
        let cand = &cand.text;
        let rest = |text: &str| {
            let n = raw.chars().count();
            let head: String = text.chars().take(n).collect();
            (text.chars().count() > n && head.to_lowercase() == raw.to_lowercase())
                .then(|| text.chars().skip(n).collect::<String>())
        };
        rest(cand).or_else(|| {
            cand.strip_prefix(['\'', '"'])
                .filter(|_| !raw.is_empty())
                .and_then(rest)
        })
    }

    /// The line with the word before the cursor replaced by the chosen
    /// completion and a space, and where the cursor goes (in characters,
    /// after that space); `None` when there is none to take. `before` is
    /// the text before the cursor, which `c` completes, and `after` the
    /// rest, which stays (NEX-179). An argument's name only says what to
    /// type (NEX-153).
    pub fn accepted(&self, before: &str, after: &str, c: &Completion) -> Option<(String, usize)> {
        self.accepted_of(before, after, c, self.chosen)
    }

    /// `accepted` for candidate `at` (NEX-257).
    pub fn accepted_of(
        &self,
        before: &str,
        after: &str,
        c: &Completion,
        at: usize,
    ) -> Option<(String, usize)> {
        let cand = c.candidates.get(at).filter(|k| !k.placeholder)?;
        let head = format!("{}{}", &before[..start(c, cand)], cand.text);
        // A folder takes no space: the next completion lists what it
        // holds (NEX-352).
        let space = if cand.goes_on || after.starts_with(char::is_whitespace) {
            ""
        } else {
            " "
        };
        let cursor = head.chars().count() + usize::from(!cand.goes_on);
        Some((format!("{head}{space}{after}"), cursor))
    }

    /// The popup's rows that fit in `space`, with the title: `keys`, and
    /// "n of m" when rows are hidden. The chosen row has the cursor glyph,
    /// not only a colour.
    pub fn popup(
        &self,
        c: &Completion,
        room: usize,
        space: usize,
        theme: &Theme,
        keys: &str,
    ) -> (String, Vec<Line<'static>>) {
        self.popup_at(c, self.chosen, room, space, theme, keys)
    }

    /// `popup` with the chosen row given: the `:` bar keeps its choice by
    /// what the row is (NEX-257).
    pub fn popup_at(
        &self,
        c: &Completion,
        chosen: usize,
        room: usize,
        space: usize,
        theme: &Theme,
        keys: &str,
    ) -> (String, Vec<Line<'static>>) {
        let n = c.candidates.len();
        let shown = n.min(POPUP_ROWS).min(space);
        if shown == 0 {
            return (String::new(), Vec::new());
        }
        let chosen = chosen.min(n - 1);
        let mut top = self.top.get().min(n - shown);
        if chosen < top {
            top = chosen;
        } else if chosen >= top + shown {
            top = chosen + 1 - shown;
        }
        self.top.set(top);
        // A long recent line leaves room for the help column.
        let name_w = c
            .candidates
            .iter()
            .map(|k| width(&k.text))
            .max()
            .unwrap_or(0)
            .min(room / 2);
        // A tag column (`write`, NEX-153) when a row has one.
        let tag_w = c
            .candidates
            .iter()
            .filter_map(|k| k.tag.map(width))
            .max()
            .unwrap_or(0);
        let rows = c
            .candidates
            .iter()
            .enumerate()
            .skip(top)
            .take(shown)
            .map(|(i, k)| {
                let mark = if i == chosen { theme.icons.cursor } else { " " };
                let name = if k.placeholder {
                    theme.muted
                } else {
                    theme.key
                };
                let mut spans = vec![
                    Span::styled(format!(" {mark} "), theme.key),
                    Span::styled(fit(&clean(&k.text), name_w, theme.icons.ellipsis), name),
                ];
                if tag_w > 0 {
                    let tag = k.tag.unwrap_or("");
                    spans.push(Span::styled(format!("  {tag:<tag_w$}"), theme.warn));
                }
                spans.push(Span::styled(format!("  {}", clean(&k.help)), theme.muted));
                let row = Line::from(spans);
                if i == chosen {
                    row.style(theme.selected)
                } else {
                    row
                }
            })
            .collect();
        let title = if shown < n {
            format!("{} of {n} · {keys}", chosen + 1)
        } else {
            keys.to_owned()
        };
        (title, rows)
    }
}

/// Draw `rows` in a panel at the bottom of `area`, under a top border
/// with `title`: what shows above a line input. Rows that do not fit are
/// cut.
pub fn draw_panel(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    mut rows: Vec<Line<'static>>,
    theme: &Theme,
) {
    rows.truncate(usize::from(area.height).saturating_sub(1));
    if rows.is_empty() {
        return;
    }
    let height = u16::try_from(rows.len() + 1).unwrap_or(u16::MAX);
    let panel = Rect {
        y: area.bottom() - height,
        height,
        ..area
    };
    frame.render_widget(Clear, panel);
    let block = Block::new()
        .borders(Borders::TOP)
        .border_set(theme.icons.border)
        .title(Line::styled(crate::theme::block_title(title), theme.body));
    frame.render_widget(Paragraph::new(rows).block(block), panel);
}

/// Where a candidate goes in the line: a recent line replaces all of it.
fn start(c: &Completion, cand: &Candidate) -> usize {
    if cand.whole_line { 0 } else { c.start }
}
