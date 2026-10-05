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

use std::cell::Cell;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::complete::{self, Completion, Context};
use ngt_core::grammar::{self, PrTarget};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::input::{LineInput, Outcome};
use super::text::{clean, fit, width, wrap};
use crate::theme::Theme;

/// Rows of completions the popup shows at most.
pub const POPUP_ROWS: usize = 8;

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
}

pub struct CommandBar {
    input: LineInput,
    /// The chosen completion; 0 is the best.
    chosen: usize,
    /// ↑ or ↓ chose the row since the last edit: Enter runs it.
    moved: bool,
    /// The first popup row on screen. The frame moves it so that the
    /// chosen row shows.
    top: Cell<usize>,
    note: Note,
    /// History walk: the text typed before the first ↑, and how many
    /// matching lines back the walk is (1 is the newest).
    walk: Option<(String, usize)>,
    /// Help rows scrolled off the top.
    scroll: usize,
    /// Help rows the last frame showed, and how far they could scroll.
    help_rows: Cell<(usize, usize)>,
}

impl CommandBar {
    pub fn new() -> Self {
        Self {
            input: LineInput::default(),
            chosen: 0,
            moved: false,
            top: Cell::new(0),
            note: Note::None,
            walk: None,
            scroll: 0,
            help_rows: Cell::new((0, 0)),
        }
    }

    pub fn value(&self) -> &str {
        self.input.value()
    }

    pub fn completion(&self, ctx: Context<'_>) -> Completion {
        // Completion follows the cursor only at the end, as in fish.
        if !self.input.at_end() || self.note != Note::None {
            return Completion::default();
        }
        complete::complete(self.input.value(), ctx)
    }

    /// The rest of the chosen completion, if the typed word is its start:
    /// shown as ghost text. A quoted value matches with or without its
    /// opening quote typed; accepting adds the quote.
    fn ghost(&self, c: &Completion) -> Option<String> {
        let cand = c.candidates.get(self.chosen).filter(|k| !k.placeholder)?;
        let raw = &self.input.value()[start(c, cand)..];
        let cand = &cand.text;
        let rest = |text: &str| {
            let n = raw.chars().count();
            let head: String = text.chars().take(n).collect();
            (text.chars().count() > n && head.to_lowercase() == raw.to_lowercase())
                .then(|| text.chars().skip(n).collect::<String>())
        };
        rest(cand).or_else(|| {
            cand.strip_prefix('\'')
                .filter(|_| !raw.is_empty())
                .and_then(rest)
        })
    }

    /// Replace the word with the chosen completion and a space.
    fn accept(&mut self, c: &Completion) -> bool {
        // An argument's name only says what to type (NEX-153).
        let Some(cand) = c.candidates.get(self.chosen).filter(|k| !k.placeholder) else {
            return false;
        };
        let line = format!("{}{} ", &self.input.value()[..start(c, cand)], cand.text);
        self.input.set(&line);
        self.edited();
        true
    }

    fn edited(&mut self) {
        self.chosen = 0;
        self.moved = false;
        self.top.set(0);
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
        self.chosen = 0;
        self.note = Note::None;
        if back > 0 || older {
            self.walk = Some((typed, back));
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent, ctx: Context<'_>) -> BarEvent {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let c = self.completion(ctx);
        let n = c.candidates.len();
        let down = (plain && key.code == KeyCode::Down) || (ctrl && key.code == KeyCode::Char('n'));
        let up = (plain && key.code == KeyCode::Up) || (ctrl && key.code == KeyCode::Char('p'));
        // The popup takes ↑ and ↓ while it shows. A walk through the
        // history goes on until the next edit.
        if (up || down) && n > 0 && self.walk.is_none() {
            let at = self.chosen.min(n - 1);
            self.chosen = if down { (at + 1) % n } else { (at + n - 1) % n };
            self.moved = true;
            return BarEvent::None;
        }
        match key.code {
            KeyCode::Tab if plain => {
                self.accept(&c);
                return BarEvent::None;
            }
            KeyCode::Right | KeyCode::Char('f')
                if self.input.at_end()
                    && (key.code == KeyCode::Right || ctrl)
                    && self.ghost(&c).is_some() =>
            {
                self.accept(&c);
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
            // Enter on a row chosen with ↑ or ↓ runs that row.
            KeyCode::Enter if self.moved && self.accept(&c) => {
                return BarEvent::Run(self.input.value().to_owned());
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

    /// Draw the line on the last row of `area`, and above it the
    /// completions, the error, the help or the lookup in progress.
    pub fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme, ctx: Context<'_>) {
        if area.height == 0 {
            return;
        }
        let line = Rect {
            y: area.bottom() - 1,
            height: 1,
            ..area
        };
        frame.render_widget(Clear, line);
        let c = self.completion(ctx);
        let ghost = self.ghost(&c).map(|g| Span::styled(g, theme.dim));
        self.input.render_with_ghost(
            frame,
            line,
            Span::styled(" :", theme.key),
            Style::new(),
            ghost,
        );

        let room = usize::from(area.width).saturating_sub(2);
        // Rows the panel has for text: one more row is its top border.
        let space = usize::from(area.height).saturating_sub(2);
        let (title, mut rows): (String, Vec<Line<'static>>) = match &self.note {
            Note::Error(e) => (
                "error · esc closes".into(),
                wrap(&clean(e), room)
                    .into_iter()
                    .map(|l| Line::styled(format!(" {l}"), theme.alert))
                    .collect(),
            ),
            Note::Help(text) => self.help(text, room, space),
            Note::Finding(t) => (
                "esc cancels".into(),
                vec![Line::styled(
                    format!(" Looking up {} {}", target_text(t), theme.icons.ellipsis),
                    theme.dim,
                )],
            ),
            Note::None => self.popup(&c, room, space, theme),
        };
        rows.truncate(space);
        if rows.is_empty() {
            return;
        }
        let height = u16::try_from(rows.len() + 1).unwrap_or(u16::MAX);
        let panel = Rect {
            y: line.y - height,
            height,
            ..area
        };
        frame.render_widget(Clear, panel);
        let block = Block::new()
            .borders(Borders::TOP)
            .border_set(theme.icons.border)
            .title(Line::styled(format!(" {title} "), theme.title));
        frame.render_widget(Paragraph::new(rows).block(block), panel);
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
                "help {}-{} of {total} · pgup/pgdn scroll · esc closes",
                from + 1,
                from + shown
            )
        } else {
            "help · esc closes".into()
        };
        let rows = all[from..from + shown]
            .iter()
            .map(|l| Line::raw(format!(" {l}")))
            .collect();
        (title, rows)
    }

    /// The popup's title and rows. The chosen row has the cursor glyph,
    /// not only a colour; "n of m" says where it is when rows are hidden.
    fn popup(
        &self,
        c: &Completion,
        room: usize,
        space: usize,
        theme: &Theme,
    ) -> (String, Vec<Line<'static>>) {
        let n = c.candidates.len();
        let shown = n.min(POPUP_ROWS).min(space);
        if shown == 0 {
            return (String::new(), Vec::new());
        }
        let chosen = self.chosen.min(n - 1);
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
                let name = if k.placeholder { theme.dim } else { theme.key };
                let mut spans = vec![
                    Span::styled(format!(" {mark} "), theme.key),
                    Span::styled(fit(&k.text, name_w, theme.icons.ellipsis), name),
                ];
                if tag_w > 0 {
                    let tag = k.tag.unwrap_or("");
                    spans.push(Span::styled(format!("  {tag:<tag_w$}"), theme.warn));
                }
                spans.push(Span::styled(format!("  {}", clean(&k.help)), theme.dim));
                let row = Line::from(spans);
                if i == chosen {
                    row.style(theme.selected)
                } else {
                    row
                }
            })
            .collect();
        let keys = "up/down choose · tab accepts · enter runs · esc closes";
        let title = if shown < n {
            format!("{} of {n} · {keys}", chosen + 1)
        } else {
            keys.to_owned()
        };
        (title, rows)
    }
}

impl Default for CommandBar {
    fn default() -> Self {
        Self::new()
    }
}

/// Where a candidate goes in the line: a recent line replaces all of it.
fn start(c: &Completion, cand: &complete::Candidate) -> usize {
    if cand.whole_line { 0 } else { c.start }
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
        values: ngt_core::complete::Values,
    }

    impl World {
        fn new(history: &[&str]) -> Self {
            Self {
                aliases: BTreeMap::new(),
                sections: vec!["My PRs".into(), "Involved".into()],
                history: history.iter().map(|s| (*s).to_owned()).collect(),
                values: ngt_core::complete::Values::default(),
            }
        }

        fn ctx(&self) -> Context<'_> {
            Context {
                aliases: &self.aliases,
                sections: &self.sections,
                history: &self.history,
                values: &self.values,
                chosen: None,
            }
        }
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
        assert_eq!(bar.ghost(&bar.completion(w.ctx())).as_deref(), Some("r"));
        bar.handle_key(key(KeyCode::Tab), w.ctx());
        assert_eq!(bar.value(), "pr ");
        bar.handle_key(ctrl('n'), w.ctx());
        assert_eq!(bar.ghost(&bar.completion(w.ctx())).as_deref(), Some("show"));
        bar.handle_key(key(KeyCode::Right), w.ctx());
        assert_eq!(bar.value(), "pr show ");

        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr list --section m");
        assert_eq!(
            bar.ghost(&bar.completion(w.ctx())).as_deref(),
            Some("y PRs'")
        );
        bar.handle_key(ctrl('f'), w.ctx());
        assert_eq!(bar.value(), "pr list --section 'My PRs' ");

        // Nothing typed yet: the ghost is the whole value, quotes and all.
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr list --section ");
        assert_eq!(
            bar.ghost(&bar.completion(w.ctx())).as_deref(),
            Some("'My PRs'")
        );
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
        assert_eq!(bar.ghost(&bar.completion(w.ctx())).as_deref(), Some("how"));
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
        assert_eq!(bar.chosen, 1);
        bar.handle_key(key(KeyCode::Up), w.ctx());
        bar.handle_key(key(KeyCode::Up), w.ctx());
        assert_eq!(bar.chosen, rows.len() - 1, "wraps to the last row");
        bar.handle_key(ctrl('n'), w.ctx());
        bar.handle_key(ctrl('n'), w.ctx());
        bar.handle_key(ctrl('p'), w.ctx());
        assert_eq!(bar.chosen, 0);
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
                    &Theme::new(ngt_core::config::IconSet::Unicode, false),
                    w.ctx(),
                )
            })
            .unwrap();
            t.backend().to_string()
        };
        let first = draw(&bar);
        assert!(first.contains("help 1-10 of 30"), "{first}");
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        bar.handle_key(key(KeyCode::PageDown), w.ctx());
        let last = draw(&bar);
        assert!(
            last.contains("help 21-30 of 30") && last.contains("line 30"),
            "{last}"
        );
        bar.handle_key(key(KeyCode::PageUp), w.ctx());
        assert!(draw(&bar).contains("help 11-20 of 30"));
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
