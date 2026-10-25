//! The key registry (NEX-44). Each view lists its keys once, in a table of
//! [`Entry`]; keys dispatch only through these tables, and the `?` help and
//! the header hints are built from them. So help, hints and behaviour
//! cannot disagree (research: `docs/research/engineering/17-...`, section 4).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use ngt_core::session::{Command, CopyWhat};
use ngt_core::web::Page;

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

/// `y` opens a menu of what to copy of the item `o` opens, the URL first
/// (NEX-158); `Y` copies its ref (NEX-84, founder 2026-10-01). A view with
/// `o` adds this entry last; `dispatch` runs the view's own `o` and takes
/// its page in place of opening it, so both keys always name the same
/// item.
pub const COPY: Entry = Entry {
    keys: &[Key::char('y'), Key::char('Y')],
    hint: "y/Y",
    label: "copy menu / copy ref",
    // Help only: in the header it would take the breadcrumb's room.
    priority: HELP_ONLY,
};

/// The `o` entry that `COPY` at `i` stands for; `None` for other entries.
fn copies(entries: &[Entry], i: usize) -> Option<Option<usize>> {
    (entries[i].hint == COPY.hint).then(|| find(entries, &KeyEvent::from(KeyCode::Char('o'))))
}

/// Whether entry `i` does something now. `COPY` follows the view's `o`.
pub fn available<C: Component + ?Sized>(view: &C, i: usize) -> bool {
    match copies(view.keymap(), i) {
        Some(open) => open.is_some_and(|o| view.available(o)),
        None => view.available(i),
    }
}

/// A key of global entry `e` runs one of the view's own entries now, so
/// the global action does not run there (the diff's `[`/`]` are hunks,
/// NEX-156). The help leaves such an entry out.
pub fn shadowed<C: Component + ?Sized>(view: &C, e: &Entry) -> bool {
    e.keys.iter().any(|k| {
        find(view.keymap(), &KeyEvent::new(k.code, k.mods)).is_some_and(|i| available(view, i))
    })
}

/// Run a key through a view's table: the only way a view key does anything.
pub fn dispatch<C: Component + ?Sized>(view: &mut C, key: KeyEvent) -> Action {
    let entries = view.keymap();
    let Some(i) = find(entries, &key).filter(|i| available(view, *i)) else {
        return Action::None;
    };
    let Some(Some(o)) = copies(entries, i) else {
        return view.run(i, key);
    };
    match view.run(o, KeyEvent::from(KeyCode::Char('o'))) {
        Action::Send(Command::Browse(page)) if key.code == KeyCode::Char('Y') => {
            Action::Send(Command::Copy {
                page,
                what: CopyWhat::Label,
            })
        }
        Action::Send(Command::Browse(page)) => {
            let chosen =
                view.chosen_pr()
                    .filter(|pr| names(&page, pr))
                    .map(|pr| crate::action::ChosenPr {
                        title: pr.title.clone(),
                        branch: pr.details.as_ref().and_then(|d| d.head_ref.clone()),
                    });
            Action::CopyMenu(Box::new(page), chosen)
        }
        other => other,
    }
}

/// `page` is `pr`'s page or its checks: the menu may offer its title.
fn names(page: &Page, pr: &ngt_core::cache::PrSummary) -> bool {
    match page {
        Page::Pr { repo, number, .. }
        | Page::Checks { repo, number, .. }
        | Page::PrCommits { repo, number } => {
            *repo == pr.pr_ref.full_name && *number == pr.pr_ref.number
        }
        Page::Commit { .. } | Page::Compare { .. } | Page::Range { .. } => false,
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
