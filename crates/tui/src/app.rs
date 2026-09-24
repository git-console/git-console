//! App state: the drill stack of views and the quit flag.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};

use crate::action::Action;
use crate::components::placeholder::RootView;
use crate::components::{Binding, Component};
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
}

impl App {
    pub fn new(theme: Theme) -> Self {
        Self {
            stack: vec![Box::new(RootView::new())],
            theme,
            quit: false,
        }
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// The number of views on the drill stack, 1 on the root view.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }

    /// The top view gets the key first. Keys it does not use fall through to
    /// the keys that work in every view.
    pub fn handle_key(&mut self, key: KeyEvent) {
        let action = match self.top_mut().handle_key(key) {
            Action::None => global_action(key),
            action => action,
        };
        self.handle_action(action);
    }

    pub fn handle_action(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Quit => self.quit = true,
            Action::Push(view) => self.stack.push(view),
            Action::Back => {
                if self.stack.len() > 1 {
                    self.stack.pop();
                }
            }
        }
    }

    /// Give a worker result to every view on the stack.
    pub fn update(&mut self, event: &AppEvent) {
        for view in &mut self.stack {
            view.update(event);
        }
    }

    pub fn render(&self, frame: &mut Frame) {
        let [header, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(frame.area());
        self.render_header(frame, header);
        self.top().render(frame, body, &self.theme);
    }

    /// The title and the keys that work now (k9s pattern).
    fn render_header(&self, frame: &mut Frame, area: Rect) {
        let mut bindings = self.top().keybindings().to_vec();
        if self.stack.len() > 1 {
            bindings.push(BACK);
        }
        bindings.push(QUIT);

        let mut spans = vec![Span::styled(" ngt ", self.theme.title)];
        for b in bindings {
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

    fn app() -> App {
        App::new(Theme::new(IconSet::Unicode))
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
    fn plain_c_does_not_quit() {
        let mut app = app();
        press(&mut app, KeyCode::Char('c'));
        assert!(!app.should_quit());
    }
}
