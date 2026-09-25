//! App state: the drill stack of views and the quit flag.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};

use ngt_core::session::{Command, Section, Update};
use tokio::sync::mpsc;

use crate::action::Action;
use crate::components::pr_detail::PrDetailView;
use crate::components::pr_list::PrListView;
use crate::components::{Binding, Component, Ctx};
use crate::event::AppEvent;
use crate::theme::Theme;

const BACK: Binding = Binding {
    key: "esc",
    label: "back",
};
const QUIT: Binding = Binding {
    key: "q",
    label: "quit",
};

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
        let action = match self.top_mut().handle_key(key) {
            Action::None => global_action(key),
            action => action,
        };
        self.handle_action(action);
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
    }

    /// The title and the keys that work now (k9s pattern).
    /// When the line is too narrow, the view's own keys go first, from the
    /// last; `back` and `quit` always stay.
    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let mut fixed = Vec::new();
        if self.stack.len() > 1 {
            fixed.push(BACK);
        }
        fixed.push(QUIT);

        let mut spans = vec![Span::styled(" ngt ", self.theme.title)];
        if let Some(account) = &self.account {
            spans.push(Span::raw(format!("· {account} ")));
            if let Some(previous) = &self.previous_account {
                spans.push(Span::styled(format!("(was {previous}) "), self.theme.warn));
            }
        }
        let cells = |b: &Binding| 2 + b.key.chars().count() + 3 + b.label.chars().count();
        let room = usize::from(area.width)
            .saturating_sub(spans.iter().map(|s| s.width()).sum::<usize>())
            .saturating_sub(fixed.iter().map(cells).sum::<usize>());
        let mut own = self.top().keybindings().to_vec();
        while own.iter().map(cells).sum::<usize>() > room && !own.is_empty() {
            own.pop();
        }
        for b in own.into_iter().chain(fixed) {
            spans.push(Span::raw("  "));
            spans.push(Span::styled(format!("<{}>", b.key), self.theme.key));
            spans.push(Span::raw(format!(" {}", b.label)));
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

fn global_action(key: KeyEvent) -> Action {
    match key.code {
        KeyCode::Esc => Action::Back,
        // Plain `q` only: Ctrl-q and Alt-q stay free for later bindings.
        KeyCode::Char('q')
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            Action::Quit
        }
        // Raw mode turns Ctrl-C into a key instead of SIGINT.
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => Action::Quit,
        // Raw mode turns Ctrl-Z into a key too; job control is ours to do.
        KeyCode::Char('z') if key.modifiers.contains(KeyModifiers::CONTROL) => Action::Suspend,
        _ => Action::None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::config::IconSet;

    fn press(app: &mut App, code: KeyCode) {
        app.handle_key(KeyEvent::from(code));
    }

    /// An app showing one PR, and the receiving end of its commands.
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
