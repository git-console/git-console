//! The key registry (NEX-44). Each view lists its keys once, in a table of
//! [`Entry`]; keys dispatch only through these tables, and the `?` help and
//! the header hints are built from them. So help, hints and behaviour
//! cannot disagree (research: `docs/research/engineering/17-...`, section 4).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::action::Action;
use crate::components::Component;

/// One key. Shift is ignored when matching: `G` arrives as Shift+G.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Key {
    pub const fn plain(code: KeyCode) -> Self {
        Self {
            code,
            mods: KeyModifiers::NONE,
        }
    }

    pub const fn char(c: char) -> Self {
        Self::plain(KeyCode::Char(c))
    }

    pub const fn ctrl(c: char) -> Self {
        Self {
            code: KeyCode::Char(c),
            mods: KeyModifiers::CONTROL,
        }
    }

    pub fn matches(&self, event: &KeyEvent) -> bool {
        let strip = |m: KeyModifiers| m - KeyModifiers::SHIFT;
        event.code == self.code && strip(event.modifiers) == strip(self.mods)
    }
}

/// One action and the keys that run it.
#[derive(Debug, Clone, Copy)]
pub struct Entry {
    pub keys: &'static [Key],
    /// How the header and help show the keys, for example `j/k`.
    pub hint: &'static str,
    pub label: &'static str,
    /// Header order: lower first; `HELP_ONLY` never shows in the header.
    pub priority: u8,
}

/// Shown in the `?` help only.
pub const HELP_ONLY: u8 = u8::MAX;

/// The entry that `event` runs, if any.
pub fn find(entries: &[Entry], event: &KeyEvent) -> Option<usize> {
    entries
        .iter()
        .position(|e| e.keys.iter().any(|k| k.matches(event)))
}

/// Run a key through a view's table: the only way a view key does anything.
pub fn dispatch<C: Component + ?Sized>(view: &mut C, key: KeyEvent) -> Action {
    match find(view.keymap(), &key) {
        Some(i) if view.available(i) => view.run(i, key),
        _ => Action::None,
    }
}

/// The key event an entry runs with when chosen from the help.
pub fn event_of(entry: &Entry) -> KeyEvent {
    let k = entry.keys[0];
    KeyEvent::new(k.code, k.mods)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shift_is_ignored_and_other_modifiers_are_not() {
        let g = Key::char('G');
        assert!(g.matches(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT)));
        assert!(g.matches(&KeyEvent::new(KeyCode::Char('G'), KeyModifiers::NONE)));
        assert!(!Key::char('q').matches(&KeyEvent::new(KeyCode::Char('q'), KeyModifiers::CONTROL)));
        assert!(Key::ctrl('c').matches(&KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)));
        let back_tab = Key::plain(KeyCode::BackTab);
        assert!(back_tab.matches(&KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT)));
    }
}
