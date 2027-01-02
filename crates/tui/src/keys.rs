//! The key registry (NEX-44). Each view lists its keys once, in a table of
//! [`Entry`]; keys dispatch only through these tables, and the `?` help and
//! the header hints are built from them. So help, hints and behaviour
//! cannot disagree (research: `docs/research/engineering/17-...`, section 4).

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use gic_core::session::{Command, CopyWhat};
use gic_core::web::Page;

use crate::action::{Action, Goal};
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

/// `i` on a landing or a PR with an issue (NEX-441, doc 73 rule 7): the
/// issue moved to go to (`.`). Said once a session (`App::say`).
pub const I_GOES: &str = "i opens the issue until the next release: use .";

/// The keys of `tabs` tabs: `1` to `9` answer, and the hint names only
/// those a tab stands for. By the number of tabs, 9 at most.
const TAB_RANGES: [&str; 10] = [
    "tab", "tab", "tab/1-2", "tab/1-3", "tab/1-4", "tab/1-5", "tab/1-6", "tab/1-7", "tab/1-8",
    "tab/1-9",
];

/// `entries` as an array, for a variant that changes one of them. `N` is
/// `entries.len()`.
pub const fn table<const N: usize>(entries: &[Entry]) -> [Entry; N] {
    let mut out = [entries[0]; N];
    let mut i = 0;
    while i < N {
        out[i] = entries[i];
        i += 1;
    }
    out
}

/// A view's table for each number of tabs: entry `at` is its tab key.
pub type ByTabs<const N: usize> = [[Entry; N]; TAB_RANGES.len()];

/// `entries` with the tab key's hint for each number of tabs, so the
/// header never offers `9` where four tabs are. Built at compile time: a
/// keymap is a static table.
pub const fn by_tabs<const N: usize>(entries: &[Entry], at: usize) -> ByTabs<N> {
    let mut out = [table(entries); TAB_RANGES.len()];
    let mut n = 0;
    while n < TAB_RANGES.len() {
        out[n][at].hint = TAB_RANGES[n];
        n += 1;
    }
    out
}

/// The table of `tables` for `tabs` tabs.
pub fn for_tabs<const N: usize>(tables: &'static ByTabs<N>, tabs: usize) -> &'static [Entry] {
    &tables[tabs.min(TAB_RANGES.len() - 1)]
}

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
    /// A key that cannot act on the row under the cursor but can on other
    /// rows: it keeps its place as a `Plain` hint does, drawn blank, so
    /// no key moves as the cursor moves (founder, 2026-11-03, NEX-280).
    Blank,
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
    let must = |i: &usize| matches!(hints[*i].1, Hint::Mode | Hint::Pinned);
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

/// `[`: back, in every view. A view's popup that takes the keys closes
/// first, then the app goes back (review of #843).
pub const GO_BACK: Entry = Entry {
    keys: &[Key::char('[')],
    hint: "[",
    label: "back",
    priority: HELP_ONLY,
    group: Group::Navigate,
    short: "back",
};

/// `d`: the diff of the chosen row's PR (NEX-158 in the list). Every
/// view whose rows hold a PR takes it, through `Action::Diff`, or
/// `Action::Find` with `Goal::Diff` when the row names the PR only by
/// number (NEX-289).
pub const DIFF: Entry = Entry {
    keys: &[Key::char('d')],
    hint: "d",
    label: "diff",
    priority: 4,
    group: Group::GoTo,
    short: "diff",
};

/// `C`: the checks of the chosen row's PR, as `DIFF` (NEX-289).
pub const CHECKS: Entry = Entry {
    keys: &[Key::char('C')],
    hint: "C",
    label: "checks",
    priority: 4,
    group: Group::GoTo,
    short: "checks",
};

/// `T`: the x-ray of the chosen PR: the PR view's (NEX-33) and a row's
/// on every row that names a PR (NEX-415, NEX-441), through `Goal::Xray`. Shift and a
/// letter opens a view (NEX-158).
pub const XRAY: Entry = Entry {
    keys: &[Key::char('T')],
    hint: "T",
    label: "x-ray: commits, files, threads",
    priority: 7,
    group: Group::GoTo,
    short: "x-ray",
};

/// The x-ray on the rows of the views that had none before (NEX-441):
/// last, as `S` and `I`, so it takes only cells the other keys leave
/// free. `d` and `C` come sooner (NEX-450): what a row's PR changes and
/// why its CI fails are what a reader looks for next.
pub const ROW_XRAY: Entry = Entry {
    priority: 10,
    ..XRAY
};

/// `p`: the preview pane beside the list on wide terminals (NEX-254).
/// One choice per account, as Ctrl-D is, in every view with a pane
/// (founder, 2026-11-05).
pub const PREVIEW: Entry = Entry {
    keys: &[Key::char('p')],
    hint: "p",
    label: "preview",
    priority: 4,
    group: Group::View,
    short: "preview",
};

/// `J`/`K`: Shift scrolls the preview, as gitui does; the list keeps
/// j/k (an exception to the Shift rule, keys.md).
pub const SCROLL_PREVIEW: Entry = Entry {
    keys: &[Key::char('J'), Key::char('K')],
    hint: "J/K",
    label: "scroll preview",
    priority: 5,
    group: Group::Navigate,
    short: "scroll preview",
};

/// The `o` entry that `COPY` at `i` stands for; `None` for other entries.
fn copies(entries: &[Entry], i: usize) -> Option<Option<usize>> {
    (entries[i].hint == COPY.hint).then(|| find(entries, &KeyEvent::from(KeyCode::Char('o'))))
}

/// The entry only moves the cursor or scrolls (`j`/`k`, arrows, pages,
/// ends): the palette leaves it out, as it is no action (NEX-257).
pub fn moves(e: &Entry) -> bool {
    let pages = e
        .keys
        .iter()
        .any(|k| matches!(k.code, KeyCode::PageUp | KeyCode::PageDown));
    e.keys.iter().all(|k| {
        let plain = (k.mods - KeyModifiers::SHIFT).is_empty();
        let ctrl = k.mods == KeyModifiers::CONTROL;
        match k.code {
            KeyCode::Up
            | KeyCode::Down
            | KeyCode::Left
            | KeyCode::Right
            | KeyCode::PageUp
            | KeyCode::PageDown
            | KeyCode::Home
            | KeyCode::End => true,
            // `J` and `K` scroll the preview (#664).
            KeyCode::Char('j' | 'k' | 'J' | 'K' | 'g' | 'G' | ' ') => plain,
            // Ctrl-D and Ctrl-U page only beside the page keys: alone,
            // Ctrl-D hides drafts (review of #330).
            KeyCode::Char('d' | 'u') => ctrl && pages,
            _ => false,
        }
    })
}

/// The palette's actions for one entry (NEX-257): one per direction
/// when its hint and its label both name them (`n/N` "next/previous
/// red" gives "next red" on `n` and "previous red" on `N`), else one,
/// on its first key. A one-word part takes the words the last part has
/// after its first word.
pub fn palette_parts(e: &Entry) -> Vec<(String, String, KeyEvent)> {
    let first = || {
        e.keys
            .first()
            .map(|k| {
                (
                    e.label.to_owned(),
                    e.hint.to_owned(),
                    KeyEvent::new(k.code, k.mods),
                )
            })
            .into_iter()
            .collect()
    };
    let hints: Vec<&str> = e.hint.split('/').collect();
    let labels: Vec<&str> = e.label.split('/').map(str::trim).collect();
    if hints.len() < 2 || hints.len() != labels.len() {
        return first();
    }
    // The key each hint part names, from the entry's own keys.
    let key_of = |part: &str| {
        let (ctrl, name) = match part.strip_prefix("ctrl-") {
            Some(rest) => (true, rest),
            None => (false, part),
        };
        let mut chars = name.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        e.keys
            .iter()
            .find(|k| k.code == KeyCode::Char(c) && k.mods.contains(KeyModifiers::CONTROL) == ctrl)
            .map(|k| KeyEvent::new(k.code, k.mods))
    };
    let keys: Option<Vec<KeyEvent>> = hints.iter().map(|h| key_of(h)).collect();
    let Some(keys) = keys else {
        return first();
    };
    let tail = labels
        .last()
        .and_then(|l| l.split_once(' '))
        .map_or("", |(_, rest)| rest);
    labels
        .iter()
        .zip(hints)
        .zip(keys)
        .map(|((label, hint), key)| {
            let label = if label.contains(' ') || tail.is_empty() {
                (*label).to_owned()
            } else {
                format!("{label} {tail}")
            };
            (label, hint.to_owned(), key)
        })
        .collect()
}

/// How well `query` names `label`, best first: the same word, its start,
/// the start of one of its words, its letters in order. The letters start
/// at a word and go to another word only at its start (`rc` is "request
/// changes"): `range` is not "wrap or cut long lines", which has its five
/// letters somewhere. `None`: no match. Case is ignored.
pub fn rank(label: &str, query: &str) -> Option<u8> {
    let (label, query) = (label.to_lowercase(), query.trim().to_lowercase());
    if query.is_empty() || label == query {
        return Some(0);
    }
    if label.starts_with(&query) {
        return Some(1);
    }
    if label
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| w.starts_with(&query))
    {
        return Some(2);
    }
    let label: Vec<char> = label.chars().collect();
    let starts =
        |i: usize| label[i].is_alphanumeric() && (i == 0 || !label[i - 1].is_alphanumeric());
    let same_word = |from: usize, to: usize| label[from..=to].iter().all(|c| c.is_alphanumeric());
    // Where the letters read so far can end.
    let mut ends: Vec<usize> = Vec::new();
    for (n, q) in query.chars().filter(|c| !c.is_whitespace()).enumerate() {
        ends = (0..label.len())
            .filter(|&i| label[i] == q)
            .filter(|&i| match n {
                0 => starts(i),
                _ => ends
                    .iter()
                    .any(|&e| e < i && (starts(i) || same_word(e, i))),
            })
            .collect();
    }
    (!ends.is_empty()).then_some(3)
}

/// What entry `i` opens of the subject's PR (NEX-441): `d`, `C` and `T`
/// of a view whose rows name PRs.
fn verb<C: Component + ?Sized>(view: &C, i: usize) -> Option<Goal> {
    let verbs = view.row_verbs().iter();
    verbs.copied().find(|(at, _)| *at == i).map(|(_, g)| g)
}

/// Whether entry `i` does something now. `COPY` follows the view's `o`.
pub fn available<C: Component + ?Sized>(view: &C, i: usize) -> bool {
    if verb(view, i).is_some() {
        return !view.typing() && view.subject().pr.is_some();
    }
    match copies(view.keymap(), i) {
        Some(open) => open.is_some_and(|o| view.available(o)),
        None => view.available(i),
    }
}

/// Whether a key of entry `i` runs now: it acts, or it says why it
/// cannot (NEX-280). Only `available` entries are offered. `COPY`
/// follows the view's `o`.
pub fn runs<C: Component + ?Sized>(view: &C, i: usize) -> bool {
    if verb(view, i).is_some() {
        return available(view, i) || view.answers(i);
    }
    let runs = |i: usize| view.available(i) || view.answers(i);
    match copies(view.keymap(), i) {
        Some(open) => open.is_some_and(runs),
        None => runs(i),
    }
}

/// Entry `i` cannot act on the row under the cursor, but can on other
/// rows: the header keeps its cell blank (NEX-280). The palette and `?`
/// leave it out, as any key that is not `available`.
pub fn reserved<C: Component + ?Sized>(view: &C, i: usize) -> bool {
    !available(view, i) && copies(view.keymap(), i).is_none() && view.reserved(i)
}

/// A key of global entry `e` runs one of the view's own entries now, so
/// the global action does not run there (the diff's `[`/`]` are hunks,
/// NEX-156). The help leaves such an entry out.
pub fn shadowed<C: Component + ?Sized>(view: &C, e: &Entry) -> bool {
    e.keys
        .iter()
        .any(|k| find(view.keymap(), &KeyEvent::new(k.code, k.mods)).is_some_and(|i| runs(view, i)))
}

/// Run a key through a view's table: the only way a view key does anything.
pub fn dispatch<C: Component + ?Sized>(view: &mut C, key: KeyEvent) -> Action {
    let entries = view.keymap();
    let Some(i) = find(entries, &key).filter(|i| runs(view, *i)) else {
        return Action::None;
    };
    // A row with no known PR says why (`answers`), through the view.
    if let Some(goal) = verb(view, i)
        && let Some(pr) = view.subject().pr
    {
        return pr.open(goal);
    }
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
fn names(page: &Page, pr: &gic_core::cache::PrSummary) -> bool {
    match page {
        Page::Pr { repo, number, .. }
        | Page::Checks { repo, number, .. }
        | Page::PrCommits { repo, number } => {
            *repo == pr.pr_ref.full_name && *number == pr.pr_ref.number
        }
        Page::InDiff { page, .. } => names(page, pr),
        Page::Commit { .. }
        | Page::Range { .. }
        | Page::Run { .. }
        | Page::Issue { .. }
        | Page::Blob { .. }
        | Page::Comment { .. } => false,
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

    /// NEX-257: an entry whose hint and label both name two directions
    /// gives two palette actions, each on its own key; else one.
    #[test]
    fn palette_parts_split_by_direction() {
        const RED: &[Key] = &[Key::char('n'), Key::char('N')];
        const COPY: &[Key] = &[Key::char('y'), Key::char('Y')];
        const THREAD: &[Key] = &[Key::ctrl('n'), Key::ctrl('p')];
        const TABS: &[Key] = &[Key::plain(KeyCode::Tab), Key::char('1')];
        const DRAFTS: &[Key] = &[Key::ctrl('d')];
        const PAGE: &[Key] = &[Key::plain(KeyCode::PageDown), Key::ctrl('d')];
        let e = |keys, hint, label| Entry {
            keys,
            hint,
            label,
            priority: 2,
            group: Group::Navigate,
            short: "x",
        };
        let names = |e: &Entry| -> Vec<(String, String)> {
            palette_parts(e)
                .into_iter()
                .map(|(l, h, _)| (l, h))
                .collect()
        };
        let red = e(RED, "n/N", "next/previous red");
        assert_eq!(
            names(&red),
            [
                ("next red".into(), "n".into()),
                ("previous red".into(), "N".into())
            ]
        );
        assert_eq!(
            palette_parts(&red)[1].2,
            KeyEvent::new(KeyCode::Char('N'), KeyModifiers::NONE)
        );
        let copy = e(COPY, "y/Y", "copy menu / copy ref");
        assert_eq!(names(&copy)[1], ("copy ref".into(), "Y".into()));
        let thread = e(THREAD, "ctrl-n/ctrl-p", "next/previous thread");
        assert_eq!(
            palette_parts(&thread)[1].2,
            KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL)
        );
        // `1-2` names no key: one action, on the first key.
        let tabs = e(TABS, "tab/1-2", "queue/snoozed");
        assert_eq!(names(&tabs), [("queue/snoozed".into(), "tab/1-2".into())]);
        // Ctrl-D alone is no page key.
        assert!(!moves(&e(DRAFTS, "ctrl-d", "hide/show drafts")));
        assert!(moves(&e(PAGE, "pgdn", "page")));
    }

    /// The letters of a word go on inside a word, or at the start of
    /// another: `:range` ran "wrap or cut long lines", which only has the
    /// five letters somewhere.
    #[test]
    fn letters_match_from_word_to_word() {
        assert_eq!(rank("wrap or cut long lines", "range"), None);
        assert_eq!(rank("approve", "aprv"), Some(3));
        assert_eq!(rank("request changes", "rc"), Some(3));
        assert_eq!(rank("request changes", "reqch"), Some(3));
        assert_eq!(rank("request changes", "req ch"), Some(3));
        // Back from a wrong start: the second `s` is the one.
        assert_eq!(rank("sync, then sort", "srt"), Some(3));
        assert_eq!(rank("request changes", "quest"), None);
        assert_eq!(rank("request changes", "changes"), Some(2));
        assert_eq!(rank("approve", "approve!"), None);
    }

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
