//! The `:` command bar (NEX-42). What a person types here is the CLI's
//! grammar (brief, "Command grammar"); `App` runs it.
//!
//! Keys (research note 17, section 3; fish and Codex patterns):
//! - Tab, or → and Ctrl-F at the end, accept the chosen completion. The
//!   ghost text after the cursor shows it.
//! - Ctrl-N and Ctrl-P choose another completion from the popup.
//! - ↑ and ↓ walk the history, only through lines that start with the text
//!   typed before the first ↑.
//! - Enter runs the line as typed. An error shows under the line; the text
//!   stays. Esc or Ctrl-C closes the bar.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::complete::{self, Completion, Context};
use ngt_core::grammar::PrTarget;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use super::input::{LineInput, Outcome};
use super::text::{clean, fit, width};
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
    note: Note,
    /// History walk: the text typed before the first ↑, and how many
    /// matching lines back the walk is (1 is the newest).
    walk: Option<(String, usize)>,
}

impl CommandBar {
    pub fn new() -> Self {
        Self {
            input: LineInput::default(),
            chosen: 0,
            note: Note::None,
            walk: None,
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
        let cand = &c.candidates.get(self.chosen)?.text;
        let raw = &self.input.value()[c.start..];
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
        let Some(cand) = c.candidates.get(self.chosen) else {
            return false;
        };
        let line = format!("{}{} ", &self.input.value()[..c.start], cand.text);
        self.input.set(&line);
        self.edited();
        true
    }

    fn edited(&mut self) {
        self.chosen = 0;
        self.note = Note::None;
        self.walk = None;
    }

    pub fn show_error(&mut self, message: String) {
        self.note = Note::Error(message);
    }

    pub fn show_help(&mut self, text: String) {
        self.note = Note::Help(text);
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
            KeyCode::Char('n') if ctrl => {
                if n > 0 {
                    self.chosen = (self.chosen + 1) % n;
                }
                return BarEvent::None;
            }
            KeyCode::Char('p') if ctrl => {
                if n > 0 {
                    self.chosen = (self.chosen + n - 1) % n;
                }
                return BarEvent::None;
            }
            KeyCode::Up => {
                self.walk(true, ctx.history);
                return BarEvent::None;
            }
            KeyCode::Down => {
                self.walk(false, ctx.history);
                return BarEvent::None;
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
        let rows: Vec<Line<'static>> = match &self.note {
            Note::Error(e) => wrap(&clean(e), room)
                .into_iter()
                .map(|l| Line::styled(format!(" {l}"), theme.alert))
                .collect(),
            Note::Help(text) => text
                .lines()
                .flat_map(|l| wrap(&clean(l), room))
                .map(|l| Line::raw(format!(" {l}")))
                .collect(),
            Note::Finding(t) => vec![Line::styled(
                format!(" Looking up {} {}", target_text(t), theme.icons.ellipsis),
                theme.dim,
            )],
            Note::None => {
                let name_w = c
                    .candidates
                    .iter()
                    .take(POPUP_ROWS)
                    .map(|k| width(&k.text))
                    .max()
                    .unwrap_or(0);
                c.candidates
                    .iter()
                    .enumerate()
                    .skip(self.chosen.saturating_sub(POPUP_ROWS - 1))
                    .take(POPUP_ROWS)
                    .map(|(i, k)| {
                        let row = Line::from(vec![
                            Span::styled(format!(" {}", fit(&k.text, name_w, "")), theme.key),
                            Span::styled(format!("  {}", clean(&k.help)), theme.dim),
                        ]);
                        if i == self.chosen {
                            row.style(theme.selected)
                        } else {
                            row
                        }
                    })
                    .collect()
            }
        };
        if rows.is_empty() {
            return;
        }
        // One row more for the top border.
        let height = u16::try_from(rows.len() + 1)
            .unwrap_or(u16::MAX)
            .min(area.height - 1);
        let panel = Rect {
            y: line.y - height,
            height,
            ..area
        };
        frame.render_widget(Clear, panel);
        let title = match self.note {
            Note::None => "tab accepts · ctrl-n/p choose",
            Note::Error(_) => "error · esc closes",
            Note::Help(_) => "help · esc closes",
            Note::Finding(_) => "esc cancels",
        };
        let block = Block::new()
            .borders(Borders::TOP)
            .border_set(theme.icons.border)
            .title(Line::styled(format!(" {title} "), theme.title));
        frame.render_widget(Paragraph::new(rows).block(block), panel);
    }
}

impl Default for CommandBar {
    fn default() -> Self {
        Self::new()
    }
}

/// `text` in lines of at most `room` cells, broken at spaces where it can.
/// Leading spaces stay (help text is indented).
fn wrap(text: &str, room: usize) -> Vec<String> {
    let room = room.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_inclusive(' ') {
        if width(&line) + width(word.trim_end()) > room && !line.trim().is_empty() {
            lines.push(line.trim_end().to_owned());
            line.clear();
        }
        line.push_str(word);
        while width(&line) > room {
            // One word longer than the row: cut it.
            let cut: String = line.chars().take(room).collect();
            line = line[cut.len()..].to_owned();
            lines.push(cut);
        }
    }
    lines.push(line.trim_end().to_owned());
    lines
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
    }

    impl World {
        fn new(history: &[&str]) -> Self {
            Self {
                aliases: BTreeMap::new(),
                sections: vec!["My PRs".into(), "Involved".into()],
                history: history.iter().map(|s| (*s).to_owned()).collect(),
            }
        }

        fn ctx(&self) -> Context<'_> {
            Context {
                aliases: &self.aliases,
                sections: &self.sections,
                history: &self.history,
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

    /// ↑ walks only lines that start with what was typed; ↓ comes back to it.
    #[test]
    fn history_walks_by_prefix() {
        let w = World::new(&["pr show o/r#2", "sync", "pr list", "pr show o/r#1"]);
        let mut bar = CommandBar::new();
        typed(&mut bar, &w, "pr s");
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
