//! The `:` command bar (NEX-42). What a person types here is the CLI's
//! grammar (brief, "Command grammar"); `App` runs it.
//!
//! Keys (research note 17, section 3; fish and Codex patterns; NEX-153):
//! - ↑ and ↓, or Ctrl-P and Ctrl-N, choose a row of the popup. An empty
//!   line lists the recent lines first, then the commands. A typed word
//!   lists its completions, then the recent lines that start with the
//!   typed text.
//! - Tab, or → and Ctrl-F at the end, accept the chosen row. The ghost
//!   text after the cursor shows it.
//! - Enter runs the line as typed; after ↑ or ↓ it runs the chosen row.
//!   An error shows under the line; the text stays. Esc or Ctrl-C closes
//!   the bar.
//! - With no popup, ↑ and ↓ walk the history, only through lines that
//!   start with the text typed before the first ↑.
//! - PgUp and PgDn scroll `--help` text.
//!
//! The palette (NEX-257, founder 2026-10-31): while the line holds no
//! more than a first word, the popup also lists the actions of the view
//! on top and the global ones, each with its key, so the palette teaches
//! the keys. Enter on an action presses its key. A word and a space
//! switch to the grammar, as above.

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::complete::{self, Completion, Context};
use gic_core::grammar::{self, PrTarget};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Clear;

use super::completion::Completer;
use super::input::{LineInput, Outcome};
use super::text::{clean, fit, line_width, width, wrap};
use crate::keys;
use crate::theme::Theme;

pub use super::completion::POPUP_ROWS;

/// What the bar shows under the line instead of completions.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Note {
    None,
    Error(String),
    /// `--help` output.
    Help(String),
    /// A `pr show` lookup that has not answered yet.
    Finding(PrTarget),
}

/// What a key asks the app to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BarEvent {
    None,
    Close,
    Run(String),
    /// Close the bar and press this key: a palette action (NEX-257).
    Key(KeyEvent),
    /// Close the bar and show the PR list filtered to this repo
    /// (`@repo`, founder 2026-11-01).
    Repo(String),
}

/// An action the palette offers (NEX-257): an entry of the top view's or
/// the global key table that works now, and the key that runs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub label: String,
    pub hint: String,
    pub key: KeyEvent,
    /// A global key (go to a view, back, help), not the view's own.
    pub global: bool,
    /// It acts on the thing under the cursor, in every view (go to).
    pub row: bool,
    /// A fact from stored data beside it: why a merge waits.
    pub note: Option<super::ActionNote>,
}

/// What the palette lists besides the grammar: the name of the view on
/// top and the actions that work there now.
#[derive(Debug, Clone, Copy, Default)]
pub struct Palette<'a> {
    pub view: &'a str,
    pub actions: &'a [Action],
    /// Cached PRs as `owner/name#123` with their titles (host text), the
    /// ones opened last first: `#123` and RECENT PRS.
    pub prs: &'a [(String, String)],
    /// Repos the cache knows: `@repo`.
    pub repos: &'a [String],
}

/// PRs RECENT PRS lists on an empty line.
const RECENT_PRS: usize = 5;

/// Rows of the palette at most: more than a completion popup, as it
/// lists every action (the mockup shows 14).
const PALETTE_ROWS: usize = 16;

/// The box's width at most, as in the round 2 mockup: the keys at its
/// right edge stay near their names.
const BOX_W: u16 = 80;

/// One row of the popup: a section's head, an action, or a candidate of
/// the grammar (an index into `Completion::candidates`), each with how
/// well the typed word names it (`keys::rank`, 0 is best).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Head(String),
    Act(usize, u8),
    Cand(usize, u8),
    /// A cached PR (an index into `Palette::prs`): Enter opens it.
    Pr(usize, u8),
    /// A repo (an index into `Palette::repos`): Enter filters the list.
    Repo(usize, u8),
}

/// The row ↑ or ↓ chose, by what it is, not where it is: rows come and
/// go as the view's actions change, and the choice must not move to
/// another action under the user (review of #330).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Act(String, KeyEvent),
    Cand(String, bool),
    Pr(String),
    Repo(String),
}

pub struct CommandBar {
    input: LineInput,
    /// The chosen row and the popup's scroll; ↑ or ↓ since the last edit
    /// makes Enter run the chosen row.
    completer: Completer,
    note: Note,
    /// History walk: the text typed before the first ↑, and how many
    /// matching lines back the walk is (1 is the newest).
    walk: Option<(String, usize)>,
    /// The row ↑ or ↓ chose since the last edit; else the best row is
    /// chosen, and Enter runs the typed line or the best action.
    pick: Option<Pick>,
    /// Help rows scrolled off the top.
    scroll: usize,
    /// Help rows the last frame showed, and how far they could scroll.
    help_rows: Cell<(usize, usize)>,
}

impl CommandBar {
    pub fn new() -> Self {
        Self {
            input: LineInput::default(),
            completer: Completer::default(),
            note: Note::None,
            walk: None,
            pick: None,
            scroll: 0,
            help_rows: Cell::new((0, 0)),
        }
    }

    pub fn value(&self) -> &str {
        self.input.value()
    }

    pub fn completion(&self, ctx: Context<'_>) -> Completion {
        // Completion follows the cursor at the end of the line, or at the
        // end of a word in it (NEX-179).
        let at_end = self.input.at_end();
        if !(at_end || self.input.at_word_end()) || self.note != Note::None {
            return Completion::default();
        }
        let mut c = complete::complete(self.input.before_cursor(), ctx);
        // A recent line replaces the whole line: only at its end.
        if !at_end {
            c.candidates.retain(|k| !k.whole_line);
        }
        c
    }

    /// The palette shows: the line holds a first word at most, and the
    /// cursor is at its end (NEX-257).
    fn at_root(&self) -> bool {
        self.note == Note::None
            && self.input.at_end()
            && !self
                .input
                .value()
                .trim_start()
                .contains(char::is_whitespace)
    }

    /// The popup's rows: past the first word, the grammar's candidates;
    /// before it, the palette's sections, each with a head: this view's
    /// actions, what acts on the row, the global ones, the commands, the recent lines. Actions
    /// and commands rank by how well the typed word names them
    /// (`keys::rank`); the best row is chosen until ↑ or ↓.
    fn rows(&self, c: &Completion, p: Palette<'_>) -> Vec<Row> {
        if !self.at_root() {
            return (0..c.candidates.len()).map(|j| Row::Cand(j, 0)).collect();
        }
        let word = self.input.value().trim();
        // `#123`: cached PRs whose number starts with the digits, from
        // the cache only (no read from the host).
        if let Some(digits) = word.strip_prefix('#') {
            let prs: Vec<Row> = p
                .prs
                .iter()
                .enumerate()
                .filter(|(_, (r, _))| number(r).is_some_and(|n| n.starts_with(digits)))
                .map(|(j, (r, _))| Row::Pr(j, u8::from(number(r) != Some(digits))))
                .collect();
            return headed("pull requests · from the cache", prs);
        }
        // `@repo`: repos whose name holds the word.
        if let Some(name) = word.strip_prefix('@') {
            let mut repos: Vec<(u8, usize)> = p
                .repos
                .iter()
                .enumerate()
                .filter_map(|(j, r)| {
                    let short = r.rsplit('/').next().unwrap_or(r);
                    keys::rank(short, name)
                        .filter(|k| *k < 3)
                        .or_else(|| r.to_lowercase().contains(&name.to_lowercase()).then_some(3))
                        .map(|k| (k, j))
                })
                .collect();
            repos.sort_unstable();
            let repos = repos.into_iter().map(|(k, j)| Row::Repo(j, k)).collect();
            return headed("repos · show their PRs in the list", repos);
        }
        let mut acts: Vec<(u8, usize)> = p
            .actions
            .iter()
            .enumerate()
            .filter_map(|(i, a)| keys::rank(&a.label, word).map(|r| (r, i)))
            .collect();
        acts.sort_unstable();
        let mut rows = Vec::new();
        let mut section = |head: String, items: Vec<Row>| {
            if !items.is_empty() {
                rows.push(Row::Head(head));
                rows.extend(items);
            }
        };
        let of = |of: fn(&Action) -> bool| -> Vec<Row> {
            acts.iter()
                .filter(|(_, i)| of(&p.actions[*i]))
                .map(|(r, i)| Row::Act(*i, *r))
                .collect()
        };
        section(
            format!("this view · {}", p.view.to_lowercase()),
            of(|a| !a.global && !a.row),
        );
        section("this row".into(), of(|a| a.row));
        section("go to".into(), of(|a| a.global));
        // The PRs opened last, on an empty line (the round 2 mockup).
        if word.is_empty() {
            let recent = (0..p.prs.len().min(RECENT_PRS))
                .map(|j| Row::Pr(j, 0))
                .collect();
            section("recent prs".into(), recent);
        }
        // A command an action already offers (`activity`, `landed`) shows
        // once: as the action, with its key. The queue's command is
        // `next`: it shows where the action does not answer the word.
        // Core lists the commands that hold the word; their rank says how
        // well.
        let queue = (acts.iter()).any(|(_, i)| {
            let a = &p.actions[*i];
            a.global && a.label == "queue"
        });
        let commands = c
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, k)| !k.whole_line)
            .filter(|(_, k)| !p.actions.iter().any(|a| a.global && a.label == k.text))
            .filter(|(_, k)| !(queue && k.text == "next"))
            .map(|(j, k)| Row::Cand(j, keys::rank(&k.text, word).unwrap_or(3)))
            .collect();
        section("commands".into(), commands);
        // A recent line is never the best guess for a word.
        let recent = c
            .candidates
            .iter()
            .enumerate()
            .filter(|(_, k)| k.whole_line)
            .map(|(j, _)| Row::Cand(j, if word.is_empty() { 0 } else { 4 }))
            .collect();
        section("recent lines".into(), recent);
        rows
    }

    /// What a row is, to keep the choice when rows change.
    fn pick_of(row: &Row, c: &Completion, p: Palette<'_>) -> Option<Pick> {
        match row {
            Row::Act(i, _) => p.actions.get(*i).map(|a| Pick::Act(a.label.clone(), a.key)),
            Row::Cand(j, _) => c
                .candidates
                .get(*j)
                .map(|k| Pick::Cand(k.text.clone(), k.whole_line)),
            Row::Pr(j, _) => p.prs.get(*j).map(|(r, _)| Pick::Pr(r.clone())),
            Row::Repo(j, _) => p.repos.get(*j).map(|r| Pick::Repo(r.clone())),
            Row::Head(_) => None,
        }
    }

    /// The rows ↑ and ↓ choose among, as indexes into `rows`: every row
    /// but the heads.
    fn picks(rows: &[Row]) -> Vec<usize> {
        (0..rows.len())
            .filter(|i| !matches!(rows[*i], Row::Head(_)))
            .collect()
    }

    /// The chosen row's index in `rows`, and whether ↑ or ↓ chose it:
    /// the row picked, while it is there; else the best row, the first
    /// of the best rank.
    fn chosen_at(&self, rows: &[Row], c: &Completion, p: Palette<'_>) -> Option<(usize, bool)> {
        let picks = Self::picks(rows);
        if let Some(pick) = &self.pick
            && let Some(i) = picks
                .iter()
                .find(|i| Self::pick_of(&rows[**i], c, p).as_ref() == Some(pick))
        {
            return Some((*i, true));
        }
        let rank = |r: &Row| match r {
            Row::Act(_, k) | Row::Cand(_, k) | Row::Pr(_, k) | Row::Repo(_, k) => *k,
            Row::Head(_) => u8::MAX,
        };
        picks
            .into_iter()
            .min_by_key(|i| (rank(&rows[*i]), *i))
            .map(|i| (i, false))
    }

    /// The chosen row, if any.
    fn chosen<'r>(&self, rows: &'r [Row], c: &Completion, p: Palette<'_>) -> Option<&'r Row> {
        self.chosen_at(rows, c, p).map(|(i, _)| &rows[i])
    }

    /// ↑ (`down` false) or ↓ among the rows, round at the ends.
    fn choose(&mut self, down: bool, rows: &[Row], c: &Completion, p: Palette<'_>) {
        let picks = Self::picks(rows);
        let n = picks.len();
        if n == 0 {
            return;
        }
        let at = self
            .chosen_at(rows, c, p)
            .and_then(|(i, _)| picks.iter().position(|j| *j == i))
            .unwrap_or(0);
        let next = if down { (at + 1) % n } else { (at + n - 1) % n };
        self.pick = Self::pick_of(&rows[picks[next]], c, p);
    }

    /// The rest of the chosen completion, shown as ghost text.
    fn ghost(&self, c: &Completion, rows: &[Row], p: Palette<'_>) -> Option<String> {
        match self.chosen(rows, c, p)? {
            Row::Cand(j, _) => self.completer.ghost_of(self.input.before_cursor(), c, *j),
            _ => None,
        }
    }

    /// Replace the word before the cursor with the chosen completion and
    /// a space; the rest of the line stays.
    fn accept(&mut self, c: &Completion, rows: &[Row], p: Palette<'_>) -> bool {
        let Some(Row::Cand(j, _)) = self.chosen(rows, c, p).cloned() else {
            return false;
        };
        let before = self.input.before_cursor();
        let after = &self.input.value()[before.len()..];
        let Some((line, cursor)) = self.completer.accepted_of(before, after, c, j) else {
            return false;
        };
        self.input.set_at(&line, cursor);
        self.edited();
        true
    }

    fn edited(&mut self) {
        self.completer.reset();
        self.pick = None;
        self.note = Note::None;
        self.walk = None;
    }

    /// Put `line` in the bar, as if typed: `pr` alone becomes `pr `, so
    /// the popup lists its subcommands (NEX-153).
    pub fn set_line(&mut self, line: &str) {
        self.input.set(line);
        self.edited();
    }

    pub fn show_error(&mut self, message: String) {
        self.note = Note::Error(message);
    }

    pub fn show_help(&mut self, text: String) {
        self.note = Note::Help(text);
        self.scroll = 0;
    }

    pub fn finding(&mut self, target: PrTarget) {
        self.note = Note::Finding(target);
    }

    /// The lookup the bar waits for, if any.
    pub fn waits_for(&self) -> Option<&PrTarget> {
        match &self.note {
            Note::Finding(t) => Some(t),
            _ => None,
        }
    }

    /// Walk the history: `older` is ↑.
    fn walk(&mut self, older: bool, history: &[String]) {
        let (typed, back) = match self.walk.take() {
            Some(w) => w,
            None if !older => return,
            None => (self.input.value().to_owned(), 0),
        };
        let matches: Vec<&String> = history.iter().filter(|l| l.starts_with(&typed)).collect();
        let back = if older {
            (back + 1).min(matches.len())
        } else {
            back.saturating_sub(1)
        };
        let text = match back {
            0 => typed.clone(),
            n => matches[n - 1].clone(),
        };
        self.input.set(&text);
        self.completer.first();
        self.pick = None;
        self.note = Note::None;
        if back > 0 || older {
            self.walk = Some((typed, back));
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: Context<'_>) -> BarEvent {
        self.handle_key_in(key, ctx, Palette::default())
    }

    /// `handle_key` with the palette's actions (NEX-257).
    pub fn handle_key_in(&mut self, key: KeyEvent, ctx: Context<'_>, p: Palette<'_>) -> BarEvent {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let c = self.completion(ctx);
        let rows = self.rows(&c, p);
        let n = Self::picks(&rows).len();
        let down = (plain && key.code == KeyCode::Down) || (ctrl && key.code == KeyCode::Char('n'));
        let up = (plain && key.code == KeyCode::Up) || (ctrl && key.code == KeyCode::Char('p'));
        // The popup takes ↑ and ↓ while it shows. A walk through the
        // history goes on until the next edit.
        if (up || down) && n > 0 && self.walk.is_none() {
            self.choose(down, &rows, &c, p);
            return BarEvent::None;
        }
        match key.code {
            KeyCode::Tab if plain => {
                self.accept(&c, &rows, p);
                return BarEvent::None;
            }
            KeyCode::Right | KeyCode::Char('f')
                if self.input.at_end()
                    && (key.code == KeyCode::Right || ctrl)
                    && self.ghost(&c, &rows, p).is_some() =>
            {
                self.accept(&c, &rows, p);
                return BarEvent::None;
            }
            KeyCode::Char('n' | 'p') if ctrl => return BarEvent::None,
            KeyCode::Up | KeyCode::Down if plain => {
                self.walk(up, ctx.history);
                return BarEvent::None;
            }
            KeyCode::PageUp | KeyCode::PageDown if matches!(self.note, Note::Help(_)) => {
                let (page, most) = self.help_rows.get();
                self.scroll = if key.code == KeyCode::PageDown {
                    (self.scroll + page.max(1)).min(most)
                } else {
                    self.scroll.saturating_sub(page.max(1))
                };
                return BarEvent::None;
            }
            // Enter runs the chosen row: what ↑ or ↓ chose, else the
            // best row when it is an action and the word is no command of
            // its own (NEX-257). The chosen row is the one marked, so
            // Enter never does something the screen does not show.
            KeyCode::Enter => {
                let chosen = self.chosen_at(&rows, &c, p);
                let moved = chosen.is_some_and(|(_, m)| m);
                if let Some((i, _)) = chosen
                    && let Row::Act(a, _) = rows[i]
                    && (moved || !runs_as_typed(self.input.value(), &c, ctx))
                {
                    return BarEvent::Key(p.actions[a].key);
                }
                // A PR opens; a repo filters the list. What `#` or `@`
                // asked for, so the marked row runs without ↑ or ↓.
                match chosen.map(|(i, _)| &rows[i]) {
                    Some(Row::Pr(j, _)) => {
                        return BarEvent::Run(format!("pr show {}", p.prs[*j].0));
                    }
                    Some(Row::Repo(j, _)) => return BarEvent::Repo(p.repos[*j].clone()),
                    // Nothing found: the note says so; never run `#…`.
                    _ if self.at_root() && self.input.value().trim().starts_with(['#', '@']) => {
                        return BarEvent::None;
                    }
                    _ => {}
                }
                if moved && self.accept(&c, &rows, p) {
                    return BarEvent::Run(self.input.value().to_owned());
                }
            }
            _ => {}
        }
        match self.input.handle_key(key) {
            Outcome::Changed => {
                self.edited();
                BarEvent::None
            }
            Outcome::Submit => BarEvent::Run(self.input.value().to_owned()),
            Outcome::Cancel => BarEvent::Close,
            Outcome::Moved | Outcome::Other => BarEvent::None,
        }
    }

    pub fn paste(&mut self, text: &str) {
        if self.input.paste(text) == Outcome::Changed {
            self.edited();
        }
    }

    /// Draw the bar: a box near the top of `area` with the line as its
    /// first row, and under it the palette, the completions, the error,
    /// the help or the lookup in progress (NEX-257).
    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme, ctx: Context<'_>) {
        self.render_in(frame, area, theme, ctx, Palette::default());
    }

    /// `render` with the palette's actions (NEX-257).
    pub fn render_in(
        &self,
        frame: &mut Frame,
        area: Rect,
        theme: &Theme,
        ctx: Context<'_>,
        p: Palette<'_>,
    ) {
        if area.height < 3 || area.width < 8 {
            return;
        }
        // A box near the top of the view (founder, 2026-11-01, the round 2
        // mockup): the line is its first row, the list under it. Its top
        // stays where it is while the list grows or shrinks, so the line
        // never moves under the cursor.
        let width = area
            .width
            .saturating_sub(4)
            .min(BOX_W)
            .max(area.width.min(20));
        let x = area.x + (area.width - width) / 2;
        let y = area.y + u16::from(area.height >= 12);
        let most = area.bottom() - y;
        // Inside the border: the line, then the rows.
        let room = usize::from(width).saturating_sub(3);
        let space = usize::from(most).saturating_sub(3);
        let c = self.completion(ctx);
        let rows = self.rows(&c, p);
        let chosen = self.chosen_at(&rows, &c, p).map(|(i, _)| i);
        let list = |space: usize| -> (String, Vec<Line<'static>>) {
            match &self.note {
                Note::Error(e) => (
                    "error · esc close".into(),
                    wrap(&clean(e), room)
                        .into_iter()
                        .map(|l| Line::styled(format!(" {l}"), theme.alert))
                        .collect(),
                ),
                Note::Help(text) => self.help(text, room, space),
                Note::Finding(t) => (
                    "looking up · esc cancel".into(),
                    vec![Line::styled(
                        format!(" Looking up {} {}", target_text(t), theme.icons.ellipsis),
                        theme.muted,
                    )],
                ),
                Note::None if self.at_root() => {
                    self.palette(&rows, chosen, &c, p, room, space, theme)
                }
                Note::None => self.completer.popup_at(
                    &c,
                    chosen.unwrap_or(0),
                    room,
                    space,
                    theme,
                    "up/down choose · tab accept · enter run · esc close",
                ),
            }
        };
        let (title, mut lines) = list(space);
        // The chosen row's help in full, wrapped, when its row cuts it:
        // `<PR>` says what it takes and what happens without one. The
        // list gives up rows for it first, so the chosen row stays on
        // screen (review of #330).
        if self.note == Note::None
            && let Some(Row::Cand(j, _)) = chosen.map(|i| &rows[i])
        {
            let help = clean(&c.candidates[*j].help);
            // The box clips a row wider than its inside (`room` and the
            // row's leading space).
            let shown = lines.iter().any(|l| {
                let text: String = l.spans.iter().map(|s| s.content.as_ref()).collect();
                text.contains(&help) && line_width(l) <= room + 1
            });
            if !help.is_empty() && !shown {
                let wrapped: Vec<Line<'static>> = wrap(&help, room)
                    .into_iter()
                    .take(3)
                    .map(|l| Line::styled(format!(" {l}"), theme.muted))
                    .collect();
                let keep = space.saturating_sub(wrapped.len() + 1);
                if keep > 0 {
                    (_, lines) = list(keep);
                    lines.push(Line::styled(
                        format!(" {}", theme.icons.rule.repeat(room.saturating_sub(1))),
                        theme.rule,
                    ));
                    lines.extend(wrapped);
                }
            }
        }
        lines.truncate(space);
        let height = u16::try_from(lines.len() + 3).unwrap_or(u16::MAX).min(most);
        let rect = Rect {
            x,
            y,
            width,
            height,
        };
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        // What the box shows in its title, its keys on the bottom border
        // (NEX-259, founder 2026-11-02).
        let (name, keys) = split_keys(&title);
        let name = if name.is_empty() {
            "command".to_owned()
        } else {
            name
        };
        let block = theme.popup(&name, &keys);
        let inner = block.inner(rect);
        frame.render_widget(block, rect);
        let line = Rect { height: 1, ..inner };
        let ghost = self
            .ghost(&c, &rows, p)
            .map(|g| Span::styled(clean(&g), theme.muted));
        self.input.render_with_ghost(
            frame,
            line,
            Span::styled(" :", theme.accent),
            Style::new(),
            ghost,
        );
        let below = Rect {
            y: inner.y + 1,
            height: inner.height.saturating_sub(1),
            ..inner
        };
        frame.render_widget(ratatui::widgets::Paragraph::new(lines), below);
    }

    /// The palette's title and the rows that fit in `space` (NEX-257):
    /// section heads in the faint tone, actions with their key at the
    /// right, commands with their help, recent lines. The chosen row
    /// stays on screen.
    #[allow(clippy::too_many_arguments)]
    fn palette(
        &self,
        rows: &[Row],
        chosen: Option<usize>,
        c: &Completion,
        p: Palette<'_>,
        room: usize,
        space: usize,
        t: &Theme,
    ) -> (String, Vec<Line<'static>>) {
        let word = self.input.value().trim();
        // `#` or `@` that finds nothing says so, and where else to look.
        if rows.is_empty() && space > 0 {
            let note = if let Some(n) = word.strip_prefix('#') {
                format!(
                    " No PR #{n} among the {} newest cached · :pr show owner/repo#{n} reads it",
                    p.prs.len()
                )
            } else if word.starts_with('@') {
                " No repo in the cache holds that name".to_owned()
            } else {
                format!(" No command or key of this view matches {word} · an empty line lists them")
            };
            let lines = wrap(&clean(&note), room)
                .into_iter()
                .map(|l| Line::styled(format!(" {}", l.trim_start()), t.muted))
                .collect();
            return ("esc close".into(), lines);
        }
        let shown = rows.len().min(PALETTE_ROWS).min(space);
        if shown == 0 {
            return (String::new(), Vec::new());
        }
        let picks = Self::picks(rows);
        let chosen = chosen.unwrap_or(0);
        let chosen_pick = picks.iter().position(|i| *i == chosen).unwrap_or(0);
        // Keep the chosen row in view, and its section's head with it
        // when the head is just above.
        let top_cell = self.completer.top();
        let mut top = top_cell.get().min(rows.len() - shown);
        let want = if chosen > 0 && matches!(rows[chosen - 1], Row::Head(_)) {
            chosen - 1
        } else {
            chosen
        };
        if want < top {
            top = want;
        } else if chosen >= top + shown {
            top = chosen + 1 - shown;
        }
        // A section's head never ends the page alone.
        let shown = if shown > 1
            && top + shown < rows.len()
            && matches!(rows[top + shown - 1], Row::Head(_))
            && chosen < top + shown - 1
        {
            shown - 1
        } else {
            shown
        };
        top_cell.set(top);
        // Columns: a name, then a key or a help.
        let name_w = rows
            .iter()
            .map(|r| match r {
                Row::Act(i, _) => width(&p.actions[*i].label),
                Row::Cand(j, _) => width(&c.candidates[*j].text),
                // A PR's columns are its own; a repo is its name.
                Row::Repo(j, _) => width(&p.repos[*j]),
                Row::Pr(..) | Row::Head(_) => 0,
            })
            .max()
            .unwrap_or(0)
            .min(room / 2);
        // PR rows: numbers line up; a repo name two owners share shows
        // its owner too (review of #331).
        let prs: Vec<&String> = rows
            .iter()
            .filter_map(|r| match r {
                Row::Pr(j, _) => Some(&p.prs[*j].0),
                _ => None,
            })
            .collect();
        let short = |r: &str| -> String {
            let repo = r.rsplit_once('#').map_or(r, |(repo, _)| repo);
            repo.rsplit('/').next().unwrap_or(repo).to_owned()
        };
        let num_w = prs
            .iter()
            .map(|r| number(r).map_or(0, str::len))
            .max()
            .unwrap_or(0);
        let lines = rows
            .iter()
            .enumerate()
            .skip(top)
            .take(shown)
            .map(|(i, r)| {
                let mark = if i == chosen { t.icons.cursor } else { " " };
                let line = match r {
                    Row::Head(h) => Line::styled(format!(" {}", h.to_uppercase()), t.head()),
                    Row::Act(a, _) => {
                        let a = &p.actions[*a];
                        // The key at the right edge, as the mockup has it;
                        // a note between, in its own tone with its glyph.
                        let mut spans = vec![
                            Span::styled(format!(" {mark} "), t.accent),
                            Span::styled(fit(&a.label, name_w, t.icons.ellipsis), t.body),
                        ];
                        let free = room.saturating_sub(3 + name_w + width(&a.hint) + 2);
                        let mut used = 0;
                        if let Some(n) = a.note.as_ref().filter(|_| free > 6) {
                            let (glyph, style) = match n.tone {
                                super::NoteTone::Good => (t.icons.ok, t.good),
                                super::NoteTone::Alert => (t.icons.bad, t.alert),
                                super::NoteTone::Pending => (t.icons.pending, t.pending),
                                super::NoteTone::Plain => ("", t.muted),
                            };
                            let text = format!("{glyph} {}", n.text);
                            let text = fit(text.trim_start(), free - 2, t.icons.ellipsis);
                            let text = text.trim_end().to_owned();
                            used = 2 + width(&text);
                            spans.push(Span::raw("  "));
                            spans.push(Span::styled(text, style));
                        }
                        let gap = room
                            .saturating_sub(3 + name_w + used + width(&a.hint))
                            .max(2);
                        spans.push(Span::raw(" ".repeat(gap)));
                        spans.push(Span::styled(a.hint.clone(), t.key));
                        Line::from(spans)
                    }
                    Row::Cand(j, _) => {
                        let k = &c.candidates[*j];
                        let style = if k.whole_line { t.muted } else { t.key };
                        let mut spans = vec![
                            Span::styled(format!(" {mark} "), t.accent),
                            Span::styled(fit(&clean(&k.text), name_w, t.icons.ellipsis), style),
                        ];
                        if !k.whole_line {
                            spans.push(Span::styled(format!("  {}", clean(&k.help)), t.muted));
                        }
                        Line::from(spans)
                    }
                    // `#4812  api-gateway  Fix token refresh race…`: the
                    // typed digits matched, the repo muted, the title.
                    Row::Pr(j, _) => {
                        let (r, title) = &p.prs[*j];
                        let (full, n) = r.rsplit_once('#').unwrap_or((r, ""));
                        let typed = word.strip_prefix('#').unwrap_or("");
                        let (hit, rest) = n.split_at(typed.len().min(n.len()));
                        let name = short(r);
                        let shared = prs.iter().filter(|o| short(o) == name).count() > 1;
                        let repo = if shared { full.to_owned() } else { name };
                        let rest = format!("{rest:<w$}", w = num_w - hit.len());
                        let repo = fit(&repo, if shared { 24 } else { 16 }, t.icons.ellipsis);
                        let used = 3 + 1 + num_w + 2 + width(&repo) + 2;
                        Line::from(vec![
                            Span::styled(format!(" {mark} "), t.accent),
                            Span::styled("#", t.muted),
                            Span::styled(hit.to_owned(), t.matched),
                            Span::styled(rest.to_owned(), t.muted),
                            Span::styled(format!("  {repo}  "), t.muted),
                            Span::styled(
                                fit(title, room.saturating_sub(used), t.icons.ellipsis)
                                    .trim_end()
                                    .to_owned(),
                                t.body,
                            ),
                        ])
                    }
                    Row::Repo(j, _) => Line::from(vec![
                        Span::styled(format!(" {mark} "), t.accent),
                        Span::styled(
                            fit(&p.repos[*j], room.saturating_sub(3), t.icons.ellipsis),
                            t.body,
                        ),
                    ]),
                };
                if i == chosen {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        // What `#` and `@` look in, and how many they found there.
        let title = if word.starts_with('#') {
            format!(
                "{} of the {} newest cached · enter open · esc close",
                picks.len(),
                p.prs.len()
            )
        } else if word.starts_with('@') {
            format!(
                "{} of {} repos · enter filter the list · esc close",
                picks.len(),
                p.repos.len()
            )
        } else {
            let keys = "up/down choose · enter run · tab complete · esc close";
            if shown < rows.len() {
                format!("{} of {} · {keys}", chosen_pick + 1, picks.len())
            } else {
                keys.to_owned()
            }
        };
        (title, lines)
    }

    /// The help's title and the rows that fit in `space`, from its scroll.
    /// A wrapped row starts under the text of its option (NEX-153).
    fn help(&self, text: &str, room: usize, space: usize) -> (String, Vec<Line<'static>>) {
        let all: Vec<String> = text
            .lines()
            .flat_map(|l| grammar::wrap_help_line(&clean(l), room, width))
            .collect();
        // No empty last row: clap ends its help with a newline.
        let total = all.iter().rposition(|l| !l.is_empty()).map_or(0, |i| i + 1);
        let shown = total.min(space);
        let most = total - shown;
        self.help_rows.set((shown, most));
        let from = self.scroll.min(most);
        let title = if shown < total {
            format!(
                "help {}-{} of {total} · pgup/pgdn scroll · esc close",
                from + 1,
                from + shown
            )
        } else {
            "help · esc close".into()
        };
        let rows = all[from..from + shown]
            .iter()
            .map(|l| Line::raw(format!(" {l}")))
            .collect();
        (title, rows)
    }
}

impl Default for CommandBar {
    fn default() -> Self {
        Self::new()
    }
}

/// The PR number of a ref `owner/name#123`.
fn number(r: &str) -> Option<&str> {
    r.rsplit_once('#').map(|(_, n)| n)
}

/// `rows` under one head; none at all when there are no rows.
fn headed(head: &str, rows: Vec<Row>) -> Vec<Row> {
    if rows.is_empty() {
        return rows;
    }
    std::iter::once(Row::Head(head.into()))
        .chain(rows)
        .collect()
}

/// The typed line is a command of its own: Enter runs it, even where an
/// action's name matches it too (`sync` is the command, not `r`).
fn runs_as_typed(line: &str, c: &Completion, ctx: Context<'_>) -> bool {
    let word = line.trim();
    word.is_empty()
        || word == "q"
        || ctx.aliases.contains_key(word)
        || complete::TUI_ONLY.iter().any(|(n, _)| *n == word)
        || c.candidates.iter().any(|k| !k.whole_line && k.text == word)
}

/// How a lookup is shown while it runs.
fn target_text(t: &PrTarget) -> String {
    match t {
        PrTarget::Id(id) => id.to_string(),
        PrTarget::Ref {
            full_name, number, ..
        } => format!("{full_name}#{number}"),
    }
}

/// The parts of a title (`3 of 9 · enter run · esc close`) that name a
/// key go on the box's bottom border; the rest is its title (NEX-259).
fn split_keys(title: &str) -> (String, Vec<(&str, &str)>) {
    const KEYS: &[&str] = &["esc", "enter", "tab", "up/down", "pgup/pgdn"];
    let mut name = Vec::new();
    let mut keys = Vec::new();
    for part in title.split(" · ") {
        match part.split_once(' ') {
            Some((key, does)) if KEYS.contains(&key) => keys.push((key, does)),
            _ => name.push(part),
        }
    }
    (name.join(" · "), keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::from(code)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    struct World {
        aliases: BTreeMap<String, String>,
        sections: Vec<String>,
        history: Vec<String>,
        values: gic_core::complete::Values,
    }

    impl World {
        fn new(history: &[&str]) -> Self {
            Self {
                aliases: BTreeMap::new(),
                sections: vec!["My PRs".into(), "Involved".into()],
                history: history.iter().map(|s| (*s).to_owned()).collect(),
                values: gic_core::complete::Values::default(),
            }
        }

        fn ctx(&self) -> Context<'_> {
            Context {
                aliases: &self.aliases,
                sections: &self.sections,
                history: &self.history,
                values: &self.values,
                chosen: None,
                scopes: &[],
                paths: None,
            }
        }
    }

    /// The chosen row's place among the rows ↑ and ↓ choose, with no
    /// palette actions.
    fn chosen_pick(bar: &CommandBar, w: &World) -> usize {
        let c = bar.completion(w.ctx());
        let rows = bar.rows(&c, Palette::default());
        let at = bar.chosen_at(&rows, &c, Palette::default()).unwrap().0;
        CommandBar::picks(&rows)
            .iter()
            .position(|i| *i == at)
            .unwrap()
    }

    /// The ghost text now, with no palette actions.
    fn ghost_now(bar: &CommandBar, w: &World) -> Option<String> {
        let c = bar.completion(w.ctx());
        let rows = bar.rows(&c, Palette::default());
        bar.ghost(&c, &rows, Palette::default())
    }

    fn typed(bar: &mut CommandBar, w: &World, text: &str) {
        for c in text.chars() {
            bar.handle_key(key(KeyCode::Char(c)), w.ctx());
        }
    }

    /// Acceptance 10: Tab accepts the ghost text; → and Ctrl-F at the end
    /// do too; Ctrl-N chooses the next completion.
    #[test]
    fn tab_accepts_and_ctrl_n_chooses() {
        let w = World::new(&[]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "p");
        assert_eq!(ghost_now(&bar, &w).as_deref(), Some("r"));
        bar.handle_key(key(KeyCode::Tab), w.ctx());
        assert_eq!(bar.value(), "pr ");
        bar.handle_key(ctrl('n'), w.ctx());
        assert_eq!(ghost_now(&bar, &w).as_deref(), Some("show"));
        bar.handle_key(key(KeyCode::Right), w.ctx());
        assert_eq!(bar.value(), "pr show ");

        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr list --section m");
        assert_eq!(ghost_now(&bar, &w).as_deref(), Some("y PRs'"));
        bar.handle_key(ctrl('f'), w.ctx());
        assert_eq!(bar.value(), "pr list --section 'My PRs' ");

        // Nothing typed yet: the ghost is the whole value, quotes and all.
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr list --section ");
        assert_eq!(ghost_now(&bar, &w).as_deref(), Some("'My PRs'"));
    }

    /// Without a ghost, → moves the cursor as usual.
    #[test]
    fn right_moves_the_cursor_when_there_is_nothing_to_accept() {
        let w = World::new(&[]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "zz");
        bar.handle_key(key(KeyCode::Left), w.ctx());
        bar.handle_key(key(KeyCode::Right), w.ctx());
        assert_eq!(bar.value(), "zz");
        assert!(bar.input.at_end());
    }

    /// NEX-153: the history by prefix is in the popup, below the word's
    /// completions: the ghost text and Tab still complete the word, ↑
    /// reaches the oldest matching line, and Enter runs it.
    #[test]
    fn the_popup_offers_the_history_by_prefix() {
        let w = World::new(&["pr show o/r#2", "sync", "pr list", "pr show o/r#1"]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr s");
        assert_eq!(ghost_now(&bar, &w).as_deref(), Some("how"));
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(
            bar.handle_key(key(KeyCode::Enter), w.ctx()),
            BarEvent::Run("pr show o/r#1 ".into())
        );
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr s");
        bar.handle_key(key(KeyCode::Tab), w.ctx());
        assert_eq!(bar.value(), "pr show ", "Tab completes the word");
    }

    /// With no popup (here under an error), ↑ walks only lines that start
    /// with what was typed; ↓ comes back to it.
    #[test]
    fn history_walks_by_prefix() {
        let w = World::new(&["pr show o/r#2", "sync", "pr list", "pr show o/r#1"]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr s");
        bar.show_error("an error".into());
        assert!(bar.completion(w.ctx()).candidates.is_empty());
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(bar.value(), "pr show o/r#2");
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(bar.value(), "pr show o/r#1");
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(bar.value(), "pr show o/r#1", "stops at the oldest");
        bar.handle_key(key(KeyCode::Down), w.ctx());
        bar.handle_key(key(KeyCode::Down), w.ctx());
        assert_eq!(bar.value(), "pr s", "back to the typed text");
    }

    /// NEX-153: ↑ and ↓ (and Ctrl-P and Ctrl-N) choose in the popup and
    /// wrap around; on an empty line the recent lines come first. Enter
    /// runs the chosen row, but only after ↑ or ↓: else the typed line.
    #[test]
    fn up_and_down_choose_and_enter_runs_the_row() {
        let w = World::new(&["pr show o/r#1", "next"]);
        let mut bar = CommandBar::new();
        let rows = bar.completion(w.ctx()).candidates;
        assert_eq!(rows[0].text, "pr show o/r#1");
        assert_eq!(rows[0].help, "recent");
        bar.handle_key(key(KeyCode::Down), w.ctx());
        assert_eq!(chosen_pick(&bar, &w), 1);
        bar.handle_key(key(KeyCode::Up), w.ctx());
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(
            chosen_pick(&bar, &w),
            rows.len() - 1,
            "wraps to the last row"
        );
        bar.handle_key(ctrl('n'), w.ctx());
        bar.handle_key(ctrl('n'), w.ctx());
        bar.handle_key(ctrl('p'), w.ctx());
        assert_eq!(chosen_pick(&bar, &w), 0);
        bar.handle_key(key(KeyCode::Down), w.ctx());
        assert_eq!(bar.value(), "", "choosing changes no text");
        assert_eq!(
            bar.handle_key(key(KeyCode::Enter), w.ctx()),
            BarEvent::Run("next ".into())
        );

        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "s");
        assert_eq!(
            bar.handle_key(key(KeyCode::Enter), w.ctx()),
            BarEvent::Run("s".into()),
            "no row chosen: the line as typed"
        );
    }

    /// Review of #330: the chosen action stays chosen when the view's
    /// actions change under it (a PR's writes appear once it is read):
    /// Enter presses the key the user chose, not the row now in its place.
    #[test]
    fn the_choice_follows_the_action_not_its_place() {
        let w = World::new(&[]);
        let act = |label: &str, c: char| Action {
            label: label.into(),
            hint: c.to_string(),
            key: key(KeyCode::Char(c)),
            global: false,
            row: false,
            note: None,
        };
        let before = [act("open", 'o'), act("diff", 'd')];
        let after = [act("open", 'o'), act("approve", 'v'), act("diff", 'd')];
        let p = |a| Palette {
            view: "PR",
            actions: a,
            ..Palette::default()
        };
        let mut bar = CommandBar::new();
        bar.handle_key_in(key(KeyCode::Down), w.ctx(), p(&before));
        assert_eq!(
            bar.handle_key_in(key(KeyCode::Enter), w.ctx(), p(&after)),
            BarEvent::Key(key(KeyCode::Char('d')))
        );
    }

    /// NEX-153: PgDn and PgUp scroll the help by what shows; they stop at
    /// its ends.
    #[test]
    fn page_keys_scroll_the_help() {
        let w = World::new(&[]);
        let mut bar = CommandBar::new();
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        bar.show_help(text);
        let draw = |bar: &CommandBar| {
            let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 12)).unwrap();
            t.draw(|f| {
                bar.render(
                    f,
                    f.area(),
                    &Theme::new(gic_core::config::IconSet::Unicode, false),
                    w.ctx(),
                )
            })
            .unwrap();
            t.backend().to_string()
        };
        let first = draw(&bar);
        assert!(first.contains("help 1-8 of 30"), "{first}");
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        let last = draw(&bar);
        assert!(
            last.contains("help 23-30 of 30") && last.contains("line 30"),
            "{last}"
        );
        bar.handle_key(key(KeyCode::PageUp), w.ctx());
        assert!(draw(&bar).contains("help 15-22 of 30"));
    }

    /// Acceptance 9 (bar part): an error keeps the text; typing clears it.
    #[test]
    fn an_error_keeps_the_text_until_the_next_edit() {
        let w = World::new(&[]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr lst");
        assert_eq!(
            bar.handle_key(key(KeyCode::Enter), w.ctx()),
            BarEvent::Run("pr lst".into())
        );
        bar.show_error("unrecognized subcommand 'lst'".into());
        assert_eq!(bar.value(), "pr lst");
        assert!(bar.completion(w.ctx()).candidates.is_empty());
        bar.handle_key(key(KeyCode::Backspace), w.ctx());
        assert_eq!(bar.note, Note::None);
        assert_eq!(bar.handle_key(key(KeyCode::Esc), w.ctx()), BarEvent::Close);
    }

    #[test]
    fn long_errors_wrap_at_spaces() {
        assert_eq!(
            wrap("unrecognized subcommand 'lst'; tip: a similar one", 20),
            ["unrecognized", "subcommand 'lst';", "tip: a similar one"]
        );
        assert_eq!(wrap("  --section <TITLE>", 40), ["  --section <TITLE>"]);
        assert_eq!(wrap("abcdefgh", 3), ["abc", "def", "gh"]);
    }

    /// Acceptance 7: a paste is one clean line and never runs.
    #[test]
    fn a_paste_never_runs() {
        let mut bar = CommandBar::new();
        bar.paste("sync\npr list\r");
        assert_eq!(bar.value(), "sync pr list ");
    }
}
