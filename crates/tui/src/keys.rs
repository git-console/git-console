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
    /// The header's column for the key (NEX-253).
    pub group: Group,
    /// The label when the footer is short of room: one or two words.
    /// The same as `label` when that is short already.
    pub short: &'static str,
}

/// What a key does, for the header's grid of hints (NEX-253). The order
/// is the grid's, left to right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// Move, go in, go back.
    Navigate,
    /// Act on the chosen item: writes, the browser, copy.
    Act,
    /// Change what the view shows: filter, sort, sync, toggles.
    View,
    /// Open another view, the command bar, every key.
    GoTo,
}

impl Group {
    pub const ALL: [Self; 4] = [Self::Navigate, Self::Act, Self::View, Self::GoTo];

    /// The grid's heading.
    pub fn name(self) -> &'static str {
        match self {
            Self::Navigate => "NAVIGATE",
            Self::Act => "ACT",
            Self::View => "VIEW",
            Self::GoTo => "GO TO",
        }
    }
}

/// Shown in the `?` help only.
pub const HELP_ONLY: u8 = u8::MAX;

/// The cells between two hints in the footer: ` · `.
const SEP: usize = 3;

/// How the header offers a key (NEX-253).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    /// A key of the view's mode (clear a filter, leave an input): first,
    /// in the accent colour, always shown.
    Mode,
    Plain,
    /// Back, quit and help: always shown, last (NEX-44, NEX-73).
    Pinned,
}

/// The hints that fit `room` cells on one line (NEX-253), as Codex and
/// Zellij fit theirs: every hint with its long label; else, with short
/// labels, the mode keys, the pinned keys and the others in order up to
/// the first that does not fit (all of them when all fit).
/// A hint is never cut. Returns the indexes kept, in order, and whether
/// each takes its short label.
pub fn fit(hints: &[(&Entry, Hint)], room: usize) -> Vec<(usize, bool)> {
    let cells = |e: &Entry, short: bool| {
        let label = if short { e.short } else { e.label };
        e.hint.chars().count() + 1 + label.chars().count()
    };
    let total = |kept: &[usize], short: bool| {
        kept.iter()
            .map(|&i| cells(hints[i].0, short))
            .sum::<usize>()
            + SEP * kept.len().saturating_sub(1)
    };
    let all: Vec<usize> = (0..hints.len()).collect();
    if total(&all, false) <= room {
        return all.into_iter().map(|i| (i, false)).collect();
    }
    let must = |i: &usize| hints[*i].1 != Hint::Plain;
    let mut kept: Vec<usize> = all.iter().copied().filter(must).collect();
    for i in all.into_iter().filter(|i| !must(i)) {
        let mut more = kept.clone();
        more.push(i);
        more.sort_unstable();
        if total(&more, true) > room {
            break;
        }
        kept = more;
    }
    // Too narrow for the mode keys too: the pinned keys alone (back,
    // quit, help, as `App::hints` orders them), and while they do not
    // fit, back gives way, then help: quit stays the longest.
    if total(&kept, true) > room {
        kept.retain(|&i| hints[i].1 == Hint::Pinned);
        while total(&kept, true) > room && !kept.is_empty() {
            if kept.len() > 2 {
                kept.remove(0);
            } else {
                kept.pop();
            }
        }
    }
    kept.into_iter().map(|i| (i, true)).collect()
}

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
    group: Group::Act,
    short: "copy",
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
        Page::Commit { .. } | Page::Range { .. } => false,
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

    const fn entry(hint: &'static str, label: &'static str, short: &'static str) -> Entry {
        Entry {
            keys: &[],
            hint,
            label,
            priority: 1,
            group: Group::Navigate,
            short,
        }
    }

    const MOVE: Entry = entry("j/k", "move up and down", "move");
    const SORT: Entry = entry("s", "sort the section", "sort");
    const SYNC: Entry = entry("r", "sync with GitHub", "sync");
    const CLEAR: Entry = entry("esc", "clear the filter", "clear");
    const HELP: Entry = entry("?", "all keys", "all keys");

    /// The width of `kept` hints joined by ` · `.
    fn width(hints: &[(&Entry, Hint)], kept: &[(usize, bool)]) -> usize {
        kept.iter()
            .map(|&(i, short)| {
                let e = hints[i].0;
                e.hint.len() + 1 + if short { e.short } else { e.label }.len()
            })
            .sum::<usize>()
            + 3 * kept.len().saturating_sub(1)
    }

    /// NEX-253: long labels when all fit, else short labels for all, else
    /// the first hints whole; the mode key and the pinned key always stay,
    /// and nothing is ever wider than the room.
    #[test]
    fn hints_fit_whole_with_long_then_short_labels() {
        let hints = [
            (&CLEAR, Hint::Mode),
            (&MOVE, Hint::Plain),
            (&SORT, Hint::Plain),
            (&SYNC, Hint::Plain),
            (&HELP, Hint::Pinned),
        ];
        let long = width(
            &hints,
            &[(0, false), (1, false), (2, false), (3, false), (4, false)],
        );
        let all = |short| (0..5).map(|i| (i, short)).collect::<Vec<_>>();
        assert_eq!(fit(&hints, long), all(false));
        assert_eq!(fit(&hints, long - 1), all(true));
        // Short of room for all: the first plain hints that fit, in order,
        // between the mode key and the pinned one.
        let short = width(&hints, &all(true));
        let kept = fit(&hints, short - 1);
        assert_eq!(kept, [(0, true), (1, true), (2, true), (4, true)]);
        for room in 0..=long + 5 {
            let kept = fit(&hints, room);
            assert!(
                width(&hints, &kept) <= room || kept.is_empty(),
                "{room}: {kept:?}"
            );
            if !kept.is_empty() {
                assert!(kept.iter().any(|&(i, _)| i == 4), "{room}: help stays");
            }
            assert!(kept.windows(2).all(|w| w[0].0 < w[1].0), "{room}: in order");
        }
        // Room for the help key alone: it stays, the mode key gives way.
        assert_eq!(fit(&hints, 10), [(4, true)]);
        assert!(fit(&hints, 3).is_empty());
        // Back, quit and help pinned: back gives way first, then help;
        // quit stays the longest.
        const BACK: Entry = entry("esc", "back", "back");
        const QUIT: Entry = entry("q", "quit", "quit");
        let pinned = [
            (&MOVE, Hint::Plain),
            (&BACK, Hint::Pinned),
            (&QUIT, Hint::Pinned),
            (&HELP, Hint::Pinned),
        ];
        assert_eq!(fit(&pinned, 19), [(2, true), (3, true)]);
        assert_eq!(fit(&pinned, 18), [(2, true)]);
        assert_eq!(fit(&pinned, 6), [(2, true)]);
        assert!(fit(&pinned, 5).is_empty());
    }
}
