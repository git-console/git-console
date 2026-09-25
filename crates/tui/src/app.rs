//! App state: the drill stack of views and the quit flag.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use ngt_core::session::{Command, Section, Update};
use tokio::sync::mpsc;

use crate::action::Action;
use crate::components::input::{LineInput, Outcome};
use crate::components::pr_detail::PrDetailView;
use crate::components::pr_list::PrListView;
use crate::components::{Component, Ctx};
use crate::event::AppEvent;
use crate::keys::{self, Entry, HELP_ONLY, Key};
use crate::theme::Theme;

/// Keys that work in every view (NEX-44). The index is the action in
/// `run_global`.
const GLOBAL: &[Entry] = &[
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "back",
        priority: 0,
    },
    Entry {
        keys: &[Key::char('?')],
        hint: "?",
        label: "help",
        priority: 0,
    },
    Entry {
        keys: &[Key::char('q')],
        hint: "q",
        label: "quit",
        priority: 0,
    },
    // Raw mode turns Ctrl-C and Ctrl-Z into keys; they are ours to handle.
    Entry {
        keys: &[Key::ctrl('c')],
        hint: "ctrl-c",
        label: "quit",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::ctrl('z')],
        hint: "ctrl-z",
        label: "suspend (fg to return)",
        priority: HELP_ONLY,
    },
];

const BACK: usize = 0;
const HELP: usize = 1;

/// The `?` overlay: a filter over every key that works now.
struct Help {
    input: LineInput,
    cursor: usize,
}

/// One row of the help: an entry of the top view's table or the global one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    View(usize),
    Global(usize),
}

pub struct App {
    /// The root view is at index 0 and is never popped.
    stack: Vec<Box<dyn Component>>,
    theme: Theme,
    quit: bool,
    /// Ctrl-Z was pressed; the main loop owns the terminal and acts on it.
    suspend: bool,
    /// `login@host` once the session knows it.
    account: Option<String>,
    /// The last session's account, when this session shows another one.
    previous_account: Option<String>,
    commands: mpsc::Sender<Command>,
    /// The time frames show. The main loop sets it before each draw and
    /// each key.
    now_ms: i64,
    /// When a key last told the session that the user is here.
    active_sent_ms: Option<i64>,
    help: Option<Help>,
}

/// A key tells the session "the user is here" at most this often: enough
/// for its 5-minute idle timer, cheap for the command queue.
const ACTIVE_EVERY_MS: i64 = 10_000;

impl App {
    /// `sections` in the order the session got them; the first is shown.
    pub fn new(theme: Theme, sections: Vec<Section>, commands: mpsc::Sender<Command>) -> Self {
        Self {
            stack: vec![Box::new(PrListView::new(sections))],
            theme,
            quit: false,
            suspend: false,
            account: None,
            previous_account: None,
            commands,
            now_ms: 0,
            active_sent_ms: None,
            help: None,
        }
    }

    pub fn set_now(&mut self, now_ms: i64) {
        self.now_ms = now_ms;
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// True once after Ctrl-Z: the main loop suspends the terminal.
    pub fn take_suspend(&mut self) -> bool {
        std::mem::take(&mut self.suspend)
    }

    /// The number of views on the drill stack, 1 on the root view.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The top view gets the key first. Keys it does not use fall through to
    /// the keys that work in every view.
    pub fn handle_key(&mut self, key: KeyEvent) {
        if self
            .active_sent_ms
            .is_none_or(|at| self.now_ms - at >= ACTIVE_EVERY_MS)
        {
            self.active_sent_ms = Some(self.now_ms);
            self.send(Command::Active);
        }
        if self.help.is_some() {
            return self.help_key(key);
        }
        let action = match self.top_mut().handle_key(key) {
            Action::None => match keys::find(GLOBAL, &key) {
                Some(i) if self.global_available(i) => self.run_global(i),
                _ => Action::None,
            },
            action => action,
        };
        self.handle_action(action);
    }

    /// Whether the help is open.
    pub fn help_open(&self) -> bool {
        self.help.is_some()
    }

    fn global_available(&self, index: usize) -> bool {
        index != BACK || self.stack.len() > 1
    }

    fn run_global(&mut self, index: usize) -> Action {
        match index {
            BACK => Action::Back,
            HELP => {
                self.help = Some(Help {
                    input: LineInput::default(),
                    cursor: 0,
                });
                Action::Consumed
            }
            4 => Action::Suspend,
            _ => Action::Quit,
        }
    }

    /// Every key that works now, filtered by the help's text: the top
    /// view's first, then the global ones.
    fn help_rows(&self, query: &str) -> Vec<Row> {
        let query = query.to_lowercase();
        let hit = |e: &Entry| {
            query.is_empty()
                || format!("{} {}", e.hint, e.label)
                    .to_lowercase()
                    .contains(&query)
        };
        let top = self.top();
        let own = top
            .keymap()
            .iter()
            .enumerate()
            .filter(|(i, e)| top.available(*i) && hit(e))
            .map(|(i, _)| Row::View(i));
        let global = GLOBAL
            .iter()
            .enumerate()
            .filter(|(i, e)| self.global_available(*i) && *i != HELP && hit(e))
            .map(|(i, _)| Row::Global(i));
        own.chain(global).collect()
    }

    /// Keys while the help is open: typing filters, Up/Down choose, Enter
    /// runs the chosen action, Esc closes.
    fn help_key(&mut self, key: KeyEvent) {
        let Some(help) = self.help.as_mut() else {
            return;
        };
        match help.input.handle_key(key) {
            Outcome::Changed => help.cursor = 0,
            Outcome::Cancel => self.help = None,
            Outcome::Other => match key.code {
                KeyCode::Down => help.cursor += 1,
                KeyCode::Up => help.cursor = help.cursor.saturating_sub(1),
                _ => {}
            },
            Outcome::Submit => {
                let query = help.input.value().to_owned();
                let cursor = help.cursor;
                let rows = self.help_rows(&query);
                self.help = None;
                let action = match rows.get(cursor.min(rows.len().saturating_sub(1))) {
                    Some(Row::View(i)) => {
                        let key = keys::event_of(&self.top().keymap()[*i]);
                        self.top_mut().run(*i, key)
                    }
                    Some(Row::Global(i)) => self.run_global(*i),
                    None => Action::None,
                };
                self.handle_action(action);
            }
            Outcome::Moved => {}
        }
        // Keep the choice on a row that exists.
        if let Some(query) = self.help.as_ref().map(|h| h.input.value().to_owned()) {
            let n = self.help_rows(&query).len();
            if let Some(help) = self.help.as_mut() {
                help.cursor = help.cursor.min(n.saturating_sub(1));
            }
        }
    }

    /// Pasted text goes to the top view (an input, if it has one).
    pub fn handle_paste(&mut self, text: &str) {
        let action = self.top_mut().handle_paste(text);
        self.handle_action(action);
    }

    pub fn handle_action(&mut self, action: Action) {
        match action {
            Action::None | Action::Consumed => {}
            Action::Quit => self.quit = true,
            Action::Push(view) => self.stack.push(view),
            Action::Back => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                    // Only the PR view is pushed today: stop its refresh.
                    self.send(Command::Close);
                }
            }
            Action::Open(pr) => {
                let id = pr.id.clone();
                self.stack.push(Box::new(PrDetailView::new(*pr)));
                self.send(Command::Open(id));
            }
            Action::Send(cmd) => self.send(cmd),
            Action::Suspend => self.suspend = true,
        }
    }

    /// The terminal gained or lost focus. The session polls slower while
    /// the terminal is unfocused and syncs old data when focus returns.
    pub fn focus(&mut self, on: bool) {
        self.send(Command::Focus(on));
    }

    /// Commands never block the UI. If the session is busy and its queue is
    /// full, the request is dropped and logged; the user can press again.
    fn send(&self, cmd: Command) {
        if let Err(e) = self.commands.try_send(cmd) {
            tracing::warn!("session did not take a command: {e}");
        }
    }

    /// Give a worker result to every view on the stack.
    pub fn update(&mut self, event: &AppEvent) {
        if let Update::Account { label, previous } = event {
            // Another account: close every view of the old one.
            if self.account.as_ref().is_some_and(|a| a != label) && self.stack.len() > 1 {
                self.stack.truncate(1);
                self.send(Command::Close);
            }
            self.account = Some(label.clone());
            self.previous_account = previous.clone();
        }
        for view in &mut self.stack {
            view.update(event);
        }
    }

    pub fn render(&self, frame: &mut Frame) {
        let [header, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(frame.area());
        self.render_header(frame, header);
        let ctx = Ctx {
            theme: &self.theme,
            now_ms: self.now_ms,
        };
        self.top().render(frame, body, &ctx);
        if let Some(help) = &self.help {
            self.render_help(frame, body, help);
        }
    }

    /// The `?` overlay over the view: a filter line, then the view's keys
    /// and the global ones, grouped.
    fn render_help(&self, frame: &mut Frame, area: Rect, help: &Help) {
        let t = &self.theme;
        let rows = self.help_rows(help.input.value());
        let mut lines: Vec<(Line<'static>, Option<usize>)> = Vec::new();
        let mut group = None;
        for (n, row) in rows.iter().enumerate() {
            let (name, e) = match row {
                Row::View(i) => (self.top().name(), &self.top().keymap()[*i]),
                Row::Global(i) => ("Everywhere", &GLOBAL[*i]),
            };
            if group != Some(name) {
                if group.is_some() {
                    lines.push((Line::raw(""), None));
                }
                lines.push((Line::styled(format!(" {name}"), t.title), None));
                group = Some(name);
            }
            let line = Line::from(vec![
                Span::styled(format!("   {:<10}", e.hint), t.key),
                Span::raw(format!(" {}", e.label)),
            ]);
            lines.push((line, Some(n)));
        }
        if rows.is_empty() {
            lines.push((Line::styled(" No key matches.", t.dim), None));
        }

        let width = area.width.saturating_sub(4).min(60);
        let height = u16::try_from(lines.len() + 4)
            .unwrap_or(u16::MAX)
            .min(area.height.saturating_sub(2));
        let rect = Rect {
            x: area.x + (area.width.saturating_sub(width)) / 2,
            y: area.y + (area.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        frame.render_widget(Clear, rect);
        let block = t.block("keys · type to filter · enter runs · esc closes");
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
        help.input.render(
            frame,
            field,
            Span::styled(" ? ", t.key),
            ratatui::style::Style::new(),
        );
        // Keep the chosen row in view.
        let chosen = lines
            .iter()
            .position(|(_, n)| *n == Some(help.cursor))
            .unwrap_or(0);
        let skip = chosen.saturating_sub(usize::from(list.height).saturating_sub(1));
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(skip)
            .map(|(line, n)| {
                if n == Some(help.cursor) {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(shown), list);
    }

    /// The title and the keys that work now (k9s pattern), from the key
    /// tables. It never wraps: the view's keys go first, from the lowest
    /// priority; `back`, `help` and `quit` always stay.
    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let fixed: Vec<&Entry> = GLOBAL
            .iter()
            .enumerate()
            .filter(|(i, e)| e.priority != HELP_ONLY && self.global_available(*i))
            .map(|(_, e)| e)
            .collect();

        let mut spans = vec![Span::styled(" ngt ", self.theme.title)];
        if let Some(account) = &self.account {
            spans.push(Span::raw(format!("· {account} ")));
            if let Some(previous) = &self.previous_account {
                spans.push(Span::styled(format!("(was {previous}) "), self.theme.warn));
            }
        }
        let cells = |e: &&Entry| 2 + e.hint.chars().count() + 3 + e.label.chars().count();
        let room = usize::from(area.width)
            .saturating_sub(spans.iter().map(|s| s.width()).sum::<usize>())
            .saturating_sub(fixed.iter().map(cells).sum::<usize>());
        let top = self.top();
        let mut own: Vec<&Entry> = top
            .keymap()
            .iter()
            .enumerate()
            .filter(|(i, e)| e.priority != HELP_ONLY && top.available(*i))
            .map(|(_, e)| e)
            .collect();
        own.sort_by_key(|e| e.priority);
        while own.iter().map(cells).sum::<usize>() > room && !own.is_empty() {
            own.pop();
        }
        for e in own.into_iter().chain(fixed) {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(format!("<{}>", e.hint), self.theme.key));
            spans.push(Span::raw(format!(" {}", e.label)));
        }
        frame.render_widget(Line::from(spans), area);
    }

    fn top(&self) -> &dyn Component {
        self.stack
            .last()
            .expect("the root view is never popped")
            .as_ref()
    }

    fn top_mut(&mut self) -> &mut dyn Component {
        self.stack
            .last_mut()
            .expect("the root view is never popped")
            .as_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ngt_core::config::IconSet;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::from(code));
    }

    /// An app showing one PR, and the receiving end of its commands.
    fn fixture_pr() -> ngt_core::cache::PrSummary {
        use ngt_proto::{Host, PrId, PrRef, PrState};
        ngt_core::cache::PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 7,
            },
            title: "t".into(),
            author_login: None,
            author_is_bot: false,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
        }
    }

    fn app_with_rx() -> (App, mpsc::Receiver<Command>) {
        use ngt_core::cache::{PrSummary, SectionView};
        use ngt_proto::{Host, PrId, PrRef, PrState};
        let (tx, rx) = mpsc::channel(8);
        let mut app = App::new(
            Theme::new(IconSet::Unicode, false),
            ngt_core::session::Section::defaults(),
            tx,
        );
        let pr = PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 7,
            },
            title: "t".into(),
            author_login: None,
            author_is_bot: false,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
        };
        app.update(&Update::Section(SectionView {
            key: ngt_core::session::Section::review_queue().key,
            sync: None,
            prs: vec![pr],
        }));
        (app, rx)
    }

    /// Every key a test presses on every view: printable characters,
    /// Ctrl-letters and the special keys.
    fn candidates() -> Vec<KeyEvent> {
        let mut keys: Vec<KeyEvent> = (0x20u8..0x7f)
            .map(|b| KeyEvent::from(KeyCode::Char(b as char)))
            .collect();
        keys.extend(('a'..='z').map(|c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)));
        keys.extend(
            [
                KeyCode::Enter,
                KeyCode::Esc,
                KeyCode::Tab,
                KeyCode::BackTab,
                KeyCode::Up,
                KeyCode::Down,
                KeyCode::Left,
                KeyCode::Right,
                KeyCode::Home,
                KeyCode::End,
                KeyCode::PageUp,
                KeyCode::PageDown,
                KeyCode::Backspace,
                KeyCode::Delete,
                KeyCode::F(1),
            ]
            .map(KeyEvent::from),
        );
        keys
    }

    /// The views in their key-relevant states.
    type Make = Box<dyn Fn() -> Box<dyn Component>>;

    fn views() -> Vec<(&'static str, Make)> {
        fn list(sections: Vec<Section>, filtered: bool) -> Make {
            Box::new(move || {
                let mut view = PrListView::new(sections.clone());
                view.update(&Update::Section(ngt_core::cache::SectionView {
                    key: Section::review_queue().key,
                    sync: None,
                    prs: vec![fixture_pr()],
                }));
                if filtered {
                    view.handle_key(KeyEvent::from(KeyCode::Char('/')));
                    view.handle_key(KeyEvent::from(KeyCode::Char('t')));
                    view.handle_key(KeyEvent::from(KeyCode::Enter));
                }
                Box::new(view)
            })
        }
        vec![
            ("list, four sections", list(Section::defaults(), false)),
            (
                "list, one section",
                list(vec![Section::review_queue()], false),
            ),
            ("list, filtered", list(Section::defaults(), true)),
            (
                "pr view",
                Box::new(|| Box::new(PrDetailView::new(fixture_pr())) as Box<dyn Component>),
            ),
        ]
    }

    /// NEX-44: no key does anything that is not in the view's table, and
    /// every entry that is available does something. So the help and the
    /// hints, built from the tables, list exactly the keys that work.
    #[test]
    fn keys_work_only_through_the_registry() {
        for (name, make) in views() {
            for key in candidates() {
                let mut view = make();
                // What the table says before the key changes the view.
                let listed = keys::find(view.keymap(), &key).filter(|i| view.available(*i));
                let did = !matches!(view.handle_key(key), Action::None);
                assert_eq!(did, listed.is_some(), "{name}: {key:?}");
            }
        }
    }

    fn app() -> App {
        app_with_rx().0
    }

    #[test]
    fn enter_opens_the_pr_and_asks_for_its_body() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.depth(), 2);
        assert_eq!(rx.try_recv().ok(), Some(Command::Active));
        let Ok(Command::Open(id)) = rx.try_recv() else {
            panic!("no open command")
        };
        assert_eq!(id.number, 7);
    }

    #[test]
    fn r_asks_for_a_sync() {
        let (mut app, mut rx) = app_with_rx();
        press(&mut app, KeyCode::Char('r'));
        assert_eq!(rx.try_recv().ok(), Some(Command::Active));
        assert_eq!(rx.try_recv().ok(), Some(Command::Refresh));
    }

    #[test]
    fn enter_pushes_and_esc_pops() {
        let mut app = app();
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.depth(), 2);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.depth(), 1);
        assert!(!app.should_quit());
    }

    #[test]
    fn esc_on_the_root_does_nothing() {
        let mut app = app();
        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Esc);
        assert_eq!(app.depth(), 1);
        assert!(!app.should_quit());
    }

    #[test]
    fn q_quits_from_any_depth() {
        let mut app = app();
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Char('q'));
        assert!(app.should_quit());
    }

    #[test]
    fn q_with_ctrl_or_alt_does_not_quit() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL));
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT));
        assert!(!app.should_quit());
    }

    #[test]
    fn ctrl_c_quits() {
        let mut app = app();
        app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.should_quit());
    }

    #[test]
    fn ctrl_z_asks_to_suspend_once() {
        let mut app = app();
        press(&mut app, KeyCode::Char('z'));
        assert!(!app.take_suspend(), "plain z");
        app.handle_key(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::CONTROL));
        assert!(app.take_suspend());
        assert!(!app.take_suspend(), "taken");
        assert!(!app.should_quit());
    }

    #[test]
    fn plain_c_does_not_quit() {
        let mut app = app();
        press(&mut app, KeyCode::Char('c'));
        assert!(!app.should_quit());
    }
}
