//! `:search <q>` (NEX-32, founder's choice): the cached PRs whose title or
//! body holds every term, best first. The query sits in an input at the
//! top; typing refines it and the results follow. Each query goes to the
//! session with a number, and only the answer to the newest one shows.
//! Only the cache: each row says when ngt last read that PR.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::search::{Field, Found, Hit};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::input::{LineInput, Outcome};
use super::text::{clean, fit, width};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

pub const NAME: &str = "Search";

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 1,
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open",
        priority: 1,
    },
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "change the search",
        priority: 2,
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
    },
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const EDIT: usize = 2;
const ENDS: usize = 3;
const BROWSE: usize = 4;

/// Lines each hit takes: the PR, then where the terms show.
const HIT_LINES: usize = 2;

pub struct SearchView {
    input: LineInput,
    /// The input has the keys.
    editing: bool,
    /// The number of the last query sent; answers to older ones are late.
    sent: Cell<u64>,
    /// The query the results are for.
    shown: String,
    found: Option<Arc<Found>>,
    error: Option<String>,
    sel: usize,
    top: Cell<usize>,
}

impl SearchView {
    /// The view for `query`, with the input focused. Pushed, it asks for
    /// the query through `reopen`.
    pub fn new(query: &str) -> Self {
        Self {
            input: LineInput::with_value(query),
            editing: true,
            sent: Cell::new(0),
            shown: String::new(),
            found: None,
            error: None,
            sel: 0,
            top: Cell::new(0),
        }
    }

    /// The search for the text in the input, with the next number.
    fn ask(&self) -> Option<Command> {
        let query = self.input.value().trim().to_owned();
        if query.is_empty() {
            return None;
        }
        self.sent.set(self.sent.get() + 1);
        Some(Command::Search {
            seq: self.sent.get(),
            query,
        })
    }

    fn hits(&self) -> &[Hit] {
        self.found.as_deref().map_or(&[], |f| f.hits.as_slice())
    }

    fn chosen(&self) -> Option<&Hit> {
        self.hits().get(self.sel)
    }

    fn open(&self) -> Action {
        self.chosen()
            .map_or(Action::Consumed, |h| Action::Open(Box::new(h.pr.clone())))
    }

    /// The input changed: an empty query shows nothing; otherwise ask.
    fn changed(&mut self) -> Action {
        match self.ask() {
            Some(cmd) => Action::Send(cmd),
            None => {
                self.found = None;
                self.shown.clear();
                self.error = None;
                self.sel = 0;
                Action::Consumed
            }
        }
    }

    fn input_key(&mut self, key: KeyEvent) -> Action {
        match self.input.handle_key(key) {
            Outcome::Changed => return self.changed(),
            Outcome::Submit => return self.open(),
            Outcome::Cancel => self.editing = false,
            Outcome::Other => match key.code {
                KeyCode::Down => self.sel = (self.sel + 1).min(self.hits().len().saturating_sub(1)),
                KeyCode::Up => self.sel = self.sel.saturating_sub(1),
                _ => {}
            },
            Outcome::Moved => {}
        }
        Action::Consumed
    }

    /// `42 PRs` and how many the list shows, or why there are none.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        if let Some(e) = &self.error {
            return Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert);
        }
        let waiting = self.sent.get() > 0 && self.shown != self.input.value().trim();
        let Some(found) = &self.found else {
            return Line::styled(
                if waiting {
                    format!(" Searching{}", t.icons.ellipsis)
                } else {
                    " Type to search the titles and bodies of cached PRs.".into()
                },
                t.dim,
            );
        };
        let count = match (found.total, found.hits.len()) {
            (0, _) => "No cached PR matches.".to_owned(),
            (1, _) => "1 PR".to_owned(),
            (n, shown) if shown < n => format!("{n} PRs, the best {shown} shown"),
            (n, _) => format!("{n} PRs"),
        };
        let mut spans = vec![Span::raw(format!(" {count}"))];
        if found.total > 0 {
            spans.push(Span::styled(" · from the cache".to_owned(), t.dim));
        }
        if waiting {
            spans.push(Span::styled(
                format!(" · searching{}", t.icons.ellipsis),
                t.dim,
            ));
        }
        Line::from(spans)
    }

    fn pr_line(hit: &Hit, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let pr = &hit.pr;
        let state = if pr.is_draft && pr.state == ngt_proto::PrState::Open {
            "draft"
        } else {
            pr.state.as_str()
        };
        let pr_ref = pr.pr_ref.to_string();
        let age = format!("read {}", ago(ctx.now_ms, pr.fetched_at_ms));
        let fixed = 1 + width(&pr_ref) + 2 + 2 + 6 + 2 + width(&age) + 1;
        Line::from(vec![
            Span::raw(" "),
            Span::styled(pr_ref, t.title),
            Span::raw("  "),
            Span::raw(fit(&pr.title, cols.saturating_sub(fixed), t.icons.ellipsis)),
            Span::raw("  "),
            Span::styled(format!("{state:<6}"), t.dim),
            Span::styled(format!("  {age}"), t.dim),
        ])
    }

    /// Where the terms show, marked, cut to the width; empty when no
    /// term shows as typed.
    fn snippet_line(hit: &Hit, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let label = match hit.field {
            Some(Field::Title) => "title",
            Some(Field::Body) => "body ",
            None => return Line::default(),
        };
        let s = &hit.snippet;
        let mut runs: Vec<(String, bool)> = Vec::new();
        if s.cut_start {
            runs.push((t.icons.ellipsis.to_owned(), false));
        }
        runs.extend(s.parts.iter().map(|p| (clean(&p.text), p.hit)));
        if s.cut_end {
            runs.push((t.icons.ellipsis.to_owned(), false));
        }
        let lead = format!("     {label}  ");
        let mut room = cols.saturating_sub(width(&lead));
        // Too long for the row: keep room for an ellipsis at the end.
        let cut = runs.iter().map(|(text, _)| width(text)).sum::<usize>() > room;
        if cut {
            room = room.saturating_sub(width(t.icons.ellipsis));
        }
        let mut spans = vec![Span::styled(lead, t.dim)];
        for (text, hit) in runs {
            let kept: String = text
                .chars()
                .scan(0, |used, c| {
                    *used += width(c.encode_utf8(&mut [0; 4]));
                    (*used <= room).then_some(c)
                })
                .collect();
            room = room.saturating_sub(width(&kept));
            let whole = kept.len() == text.len();
            let style = if hit { t.matched } else { Style::new() };
            spans.push(Span::styled(kept, style));
            if !whole {
                break;
            }
        }
        if cut {
            spans.push(Span::raw(t.icons.ellipsis));
        }
        Line::from(spans)
    }
}

impl Component for SearchView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<String> {
        Some("search".into())
    }

    fn reopen(&self) -> Option<Command> {
        self.ask()
    }

    fn on_section_changed(&self) -> Option<Command> {
        // A sync or a stored detail can change what matches.
        self.ask()
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        index == EDIT || self.chosen().is_some()
    }

    fn typing(&self) -> bool {
        self.editing
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.editing {
            return self.input_key(key);
        }
        crate::keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if !self.editing {
            return Action::None;
        }
        match self.input.paste(text) {
            Outcome::Changed => self.changed(),
            _ => Action::Consumed,
        }
    }

    fn say(&mut self, text: String, _bad: bool) {
        self.error = Some(text);
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(self.hits().len().saturating_sub(1)),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = self.hits().len().saturating_sub(1),
            (OPEN, _) => return self.open(),
            (EDIT, _) => self.editing = true,
            (BROWSE, _) => {
                return self.chosen().map_or(Action::Consumed, |h| {
                    Action::Send(Command::Browse(Page::Pr {
                        repo: h.pr.pr_ref.full_name.clone(),
                        number: h.pr.pr_ref.number,
                        files: false,
                    }))
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            // Only the newest query's answer shows; an older one is late.
            Update::Searched { seq, found } if *seq == self.sent.get() => {
                let before = self.chosen().map(|h| h.pr.id.clone());
                self.found = Some(Arc::clone(found));
                self.shown = self.input.value().trim().to_owned();
                self.error = None;
                self.sel = before
                    .and_then(|id| found.hits.iter().position(|h| h.pr.id == id))
                    .unwrap_or(0);
            }
            Update::SearchFailed { seq, message } if *seq == self.sent.get() => {
                self.error = Some(message.clone());
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let cols = usize::from(area.width.max(1));
        let [query, status, _, body] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        let prefix = Span::styled(" search ", t.key);
        if self.editing {
            self.input.render(frame, query, prefix, Style::new());
        } else {
            frame.render_widget(
                Line::from(vec![prefix, Span::raw(clean(self.input.value()))]),
                query,
            );
        }
        frame.render_widget(self.status(ctx), status);
        let hits = self.hits();
        let height = usize::from(body.height);
        let fits = (height / HIT_LINES).max(1);
        // The chosen hit stays on screen; the list moves by as little as
        // it takes.
        let mut top = self.top.get();
        if self.sel < top {
            top = self.sel;
        } else if self.sel >= top + fits {
            top = self.sel + 1 - fits;
        }
        top = top.min(hits.len().saturating_sub(1));
        self.top.set(top);
        let lines: Vec<Line> = hits
            .iter()
            .enumerate()
            .skip(top)
            .take(fits)
            .flat_map(|(i, h)| {
                let line = Self::pr_line(h, cols, ctx);
                let line = if i == self.sel {
                    line.style(t.selected)
                } else {
                    line
                };
                [line, Self::snippet_line(h, cols, ctx)]
            })
            .take(height)
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
    }
}
