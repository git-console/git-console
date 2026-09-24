//! Placeholder views for the app shell. Real views with cached data replace
//! them in later issues.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::widgets::Paragraph;

use super::list_view::ListView;
use super::{Binding, Component};
use crate::action::Action;
use crate::event::AppEvent;
use crate::theme::Theme;

const ROOT_ITEMS: [&str; 5] = [
    "Pull requests",
    "Repositories",
    "Commits",
    "Review threads",
    "CI runs",
];

const ROOT_BINDINGS: [Binding; 2] = [
    Binding {
        key: "enter",
        label: "open",
    },
    Binding {
        key: "j/k",
        label: "move",
    },
];

/// The first view: a list of static items.
pub struct RootView {
    list: ListView<&'static str>,
}

impl RootView {
    pub fn new() -> Self {
        Self {
            list: ListView::new(ROOT_ITEMS.to_vec()),
        }
    }
}

impl Default for RootView {
    fn default() -> Self {
        Self::new()
    }
}

impl Component for RootView {
    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if key.code == KeyCode::Enter {
            return match self.list.selected() {
                Some(name) => Action::Push(Box::new(DetailView { name })),
                None => Action::None,
            };
        }
        self.list.handle_key(key);
        Action::None
    }

    fn update(&mut self, _event: &AppEvent) {}

    fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let block = theme.block("Resources");
        let inner = block.inner(area);
        frame.render_widget(block, area);
        self.list.render(frame, inner, theme);
    }

    fn keybindings(&self) -> &[Binding] {
        &ROOT_BINDINGS
    }
}

/// The view that Enter opens from the root list.
pub struct DetailView {
    name: &'static str,
}

impl Component for DetailView {
    fn handle_key(&mut self, _key: KeyEvent) -> Action {
        Action::None
    }

    fn update(&mut self, _event: &AppEvent) {}

    fn render(&self, frame: &mut Frame, area: Rect, theme: &Theme) {
        let block = theme.block(self.name);
        let text = Paragraph::new("No data yet. This view is a placeholder.").block(block);
        frame.render_widget(text, area);
    }
}
