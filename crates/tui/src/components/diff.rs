//! A PR's diff (NEX-29): every file in one scroll, a header per file, and
//! Tab to the files pane to jump to a file.
//!
//! A line cursor (founder, 2027-01-02; until then new line comments
//! belonged in the browser): `J` and `K` put it on a line, `j` and `k`
//! then move it, `J` and `K` choose more lines, as Shift and an arrow do
//! in an editor, and `c` comments on them. Esc ends it. While it is on,
//! `p`, `o`, `a` and Enter act from its line.
//!
//! Core builds the rows off the UI loop (NEX-109); the view swaps them in,
//! and a frame draws only the visible rows.
//!
//! NEX-156: the file in view keeps its header on the first line, with its
//! place ("file 3/8"); `]`/`[` move between hunks and `}`/`{` between
//! files; `t` shows the file tree with GitHub's Viewed marks; generated
//! files are folded until `z`.
//!
//! NEX-205: each review thread shows folded under its line, one row with
//! its first words; Enter unfolds the chosen thread. `n`/`N` move between
//! open threads across files, as in the PR view. The screen's rows are
//! the layout's rows with the thread rows between them (`Shown`).
//!
//! NEX-206: each hunk starts with a row that says how many unchanged lines
//! come before it, and GitHub's section (often the function around it).
//! `e` shows 20 more of them (Enter all of a small gap), `E` the whole file; the
//! lines come from the file's text at the head, read once.
//!
//! NEX-231: `v` approves and `c` comments, as in the PR view. On a review
//! thread, `a` opens a menu: reply, and resolve or unresolve when GitHub
//! allows it. Each goes through the same prepare and confirmation as in
//! the PR view (ADR 0019).
//!
//! NEX-233: the same view shows the line diff between two versions of
//! the PR (`DiffView::versions`, Enter in the compare view). That diff is
//! not the PR's: it has no writes, no Viewed marks and no threads (they
//! belong to the PR's diff), and `r` and `o` act on the two versions.
//! NEX-347: it holds every file of the compare, in the compare's order,
//! and opens at the chosen file. The files come one by one: a file not
//! read yet says so, and the view keeps its place as they come.
//!
//! NEX-247: after a rebase that view shows the PR's own change at each
//! version as a patch of patches (`xray::interdiff`), as `git range-diff`
//! does: each line's mark says whether the newer change keeps it (blank),
//! adds it (`+`) or drops it (`-`), in reverse video; its text starts with
//! its patch's own mark, in that mark's colour.
//!
//! NEX-296 (founder decision D2, 2026-11-03): `/` filters the diff as the
//! list's `/` filters rows. It searches the text shown (code, hunk
//! sections, paths and thread text) with the list's smart case, in the
//! session's worker (`gic_core::diff::find`). Only hunks with a match
//! show; the others fold to their heads, and files without one fold to
//! one line at the end. No thread is hidden: a file with a thread stays,
//! and threads show under their folded heads. Esc shows them all again,
//! with the same line on top.
//!
//! NEX-298 (founder decision D5, 2026-11-03): Tab gives the files pane
//! the keys. `j`/`k` move its cursor, Enter jumps the diff to the file and
//! gives the keys back, `/` filters the names. The pane then has its own
//! key table (`PANE_KEYS`). Below `TREE_BESIDE` columns the tree shows in
//! place of the diff only while it has the keys, so no key scrolls a diff
//! you cannot see. `f` is an alias of Tab and `/` for one release.

use std::cell::{Cell, Ref, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::cache::{CommentRecord, PrSummary, ThreadRecord};
use gic_core::diff::find::{self, Found, Mark};
use gic_core::diff::moves::Checked;
use gic_core::diff::order::Order;
use gic_core::diff::rows::{DiffRows, Inner, Layout as Rows, Row, TreeNode};
use gic_core::diff::{
    FileDiff, FileStatus, FileText, LineKind, Span as HunkSpan, Viewed, ViewedFiles,
};
use gic_core::markdown::{BodiesCode, HiddenCode};
use gic_core::review::{self, WriteKind};
use gic_core::session::{Command, Update};
use gic_core::syntax::{Colour, LineColours, paint};
use gic_core::web::{DiffLine, Page};
use gic_core::xray::compare::Size;
use gic_core::xray::version_diff::Kind;
use gic_proto::PrId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::filter_line::{self, FilterLine};
use super::line_card::{self, Card};
use super::popup::{Choice, Filter, Memories, PRS_KEPT, Step, centred};
use super::status::{Fresh, Message, NOT_KNOWN};
use super::text::{
    clean, fit, fit_middle, pieces, prefix, span_width, units, visible, width, wrap,
};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{self, Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

mod lines;

const KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "scroll",
        priority: 1,
        group: Group::Navigate,
        short: "scroll",
    },
    Entry {
        keys: &[Key::char(']'), Key::char('[')],
        hint: "]/[",
        label: "next/previous hunk",
        priority: 2,
        group: Group::Navigate,
        short: "hunks",
    },
    Entry {
        keys: &[Key::char('}'), Key::char('{')],
        hint: "}/{",
        label: "next/previous file",
        priority: 2,
        group: Group::Navigate,
        short: "files",
    },
    // NEX-298 (founder 2026-11-03, D5 a).
    Entry {
        keys: &[Key::plain(KeyCode::Tab)],
        hint: "tab",
        label: "go to the files pane",
        priority: 3,
        group: Group::View,
        short: "files",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "show/hide files pane",
        priority: 3,
        group: Group::View,
        short: "files pane",
    },
    Entry {
        keys: &[Key::char('u')],
        hint: "u",
        label: "next file not viewed on GitHub",
        priority: 4,
        group: Group::Navigate,
        short: "unviewed",
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "show/fold generated files",
        priority: 4,
        group: Group::View,
        short: "generated",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::ctrl('d'),
            Key::plain(KeyCode::PageUp),
            Key::ctrl('u'),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last line",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('h'), Key::char('l'), Key::char('0')],
        hint: "h/l/0",
        label: "scroll sideways",
        // Shown when there is room: a cut line ends in the ellipsis glyph.
        priority: 5,
        group: Group::Navigate,
        short: "sideways",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 4,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 5,
        group: Group::Act,
        short: "browser",
    },
    // NEX-161: as in the PR view, where they visit every thread.
    Entry {
        keys: &[Key::ctrl('n'), Key::ctrl('p')],
        hint: "ctrl-n/ctrl-p",
        label: "next/previous thread",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "threads",
    },
    // NEX-205: as in the PR view.
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous open thread",
        priority: 2,
        group: Group::Navigate,
        short: "threads",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open/fold a thread, or show lines",
        priority: 3,
        group: Group::Navigate,
        short: "open",
    },
    // NEX-177.
    Entry {
        keys: &[Key::char('w')],
        hint: "w",
        label: "wrap or cut long lines",
        priority: 4,
        group: Group::View,
        short: "wrap",
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "the other layout: split or unified, then by width",
        priority: 4,
        group: Group::View,
        short: "split",
    },
    // NEX-206.
    Entry {
        keys: &[Key::char('e')],
        hint: "e",
        label: "20 more lines around a hunk",
        priority: 4,
        group: Group::View,
        short: "more lines",
    },
    Entry {
        keys: &[Key::char('E')],
        hint: "E",
        label: "whole file or hunks only",
        priority: 5,
        group: Group::View,
        short: "whole file",
    },
    // NEX-231: the PR view's review writes, and a menu for a thread.
    Entry {
        keys: &[Key::char('v')],
        hint: "v",
        label: "approve",
        priority: 6,
        group: Group::Act,
        short: "approve",
    },
    Entry {
        keys: &[Key::char('c')],
        hint: "c",
        label: "comment on the pull request",
        priority: 6,
        group: Group::Act,
        short: "comment",
    },
    Entry {
        keys: &[Key::char('a')],
        hint: "a",
        label: "reply or resolve a thread",
        priority: 3,
        group: Group::Act,
        short: "thread",
    },
    // NEX-234: the file on top as a path of its repo.
    Entry {
        keys: &[Key::char('T')],
        hint: "T",
        label: "path: open PRs, merges, owners",
        priority: 7,
        group: Group::GoTo,
        short: "path",
    },
    crate::keys::COPY,
    // NEX-258 (founder 2026-11-01): pairs with `u`, the next unviewed file.
    Entry {
        keys: &[Key::char('U')],
        hint: "U",
        label: "next hunk not seen here",
        priority: 4,
        group: Group::Navigate,
        short: "unseen",
    },
    // NEX-258 (founder 2026-11-01): `o` is the browser, `s` the split.
    Entry {
        keys: &[Key::char('O')],
        hint: "O",
        label: "file order: path, largest first, tests last",
        priority: 5,
        group: Group::View,
        short: "order",
    },
    // NEX-258 (founder 2026-11-02, diff v2 mockup F2). `W` writes in the
    // PR view (doc 73, rule 7). One cell, so no key leaves the grid; `_`
    // is free in every view.
    Entry {
        keys: &[Key::char('_')],
        hint: "_",
        label: "hide/show whitespace-only changes",
        priority: 5,
        group: Group::View,
        short: "whitespace",
    },
    // NEX-258 (founder 2026-11-02, diff v2 mockup F3): commit steps.
    Entry {
        keys: &[Key::char('C')],
        hint: "C",
        label: "one commit at a time, or the whole PR",
        priority: 4,
        group: Group::View,
        short: "commits",
    },
    Entry {
        keys: &[Key::char('('), Key::char(')')],
        hint: "(/)",
        label: "previous/next commit",
        priority: 1,
        group: Group::Navigate,
        short: "commits",
    },
    // NEX-296 (founder 2026-11-03, D2 a): the list's `/`, over the text
    // the diff shows.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter to the hunks with a match",
        priority: 2,
        group: Group::View,
        short: "filter",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "clear filter",
        priority: 0,
        group: Group::Navigate,
        short: "clear filter",
    },
    // NEX-298: goes in the next release; Tab and `/` take its place.
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "filter file names (now tab, then /)",
        priority: HELP_ONLY,
        group: Group::View,
        short: "files",
    },
    // NEX-299 (founder 2026-11-03, D6 a): as `i` in `:next`.
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "since your review, or the whole PR",
        priority: 4,
        group: Group::View,
        short: "since review",
    },
    // NEX-297 (founder 2026-11-03, D3 c): pairs with the pane's `V`.
    Entry {
        keys: &[Key::char('V')],
        hint: "V",
        label: "mark viewed on GitHub, sent when you leave",
        priority: 7,
        group: Group::Act,
        short: "mark viewed",
    },
    // NEX-301: `b` is "all text, or folded" in the PR view and the issue
    // view too.
    Entry {
        keys: &[Key::char('b')],
        hint: "b",
        label: "all thread text, or folded",
        priority: 8,
        group: Group::View,
        short: "all text",
    },
    // NEX-441: goes in the next release; `_` takes its place.
    Entry {
        keys: &[Key::char('W')],
        hint: "W",
        label: "whitespace-only changes (now _)",
        priority: HELP_ONLY,
        group: Group::View,
        short: "whitespace",
    },
    // NEX-234 part 2 (founder 2026-11-24, launch-ux mockup 5 A).
    Entry {
        keys: &[Key::char('p')],
        hint: "p",
        label: "why this line: the PR it came with",
        priority: 9,
        group: Group::Act,
        short: "why this",
    },
    // Founder, 2027-01-02.
    Entry {
        keys: &[Key::char('J'), Key::char('K')],
        hint: "J/K",
        label: "choose lines, to comment on them",
        priority: 2,
        group: Group::Navigate,
        short: "pick lines",
    },
];

/// The keys while the line cursor is on: the same, and what they do then.
const LINE_KEYS: &[Entry] = &line_keys(false);
/// The same where the lines show side by side: `h` and `l` go to the
/// other side.
const SPLIT_LINE_KEYS: &[Entry] = &line_keys(true);

const fn line_keys(split: bool) -> [Entry; KEYS.len()] {
    let mut out: [Entry; KEYS.len()] = keys::table(KEYS);
    out[SCROLL].label = "move the line cursor";
    out[SCROLL].short = "move";
    out[LINES].label = "choose more or fewer lines";
    out[LINES].short = "more lines";
    out[LINES].priority = 1;
    out[COMMENT].label = "comment on the chosen lines";
    out[COMMENT].priority = 1;
    out[CLEAR].label = "leave the lines";
    out[CLEAR].short = "leave";
    if split {
        out[SIDEWAYS].hint = "h/l";
        out[SIDEWAYS].label = "the old or the new side";
        out[SIDEWAYS].short = "side";
        out[SIDEWAYS].priority = 2;
    }
    out
}

/// The keys while the files pane has them (NEX-298, mockup diff v3 D5).
const PANE_KEYS: &[Entry] = &[
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 1,
        group: Group::Navigate,
        short: "move",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "jump",
        priority: 1,
        group: Group::Navigate,
        short: "jump",
    },
    Entry {
        keys: &[Key::char('/'), Key::char('f')],
        hint: "/",
        label: "filter names",
        priority: 2,
        group: Group::View,
        short: "filter",
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "generated",
        priority: 2,
        group: Group::View,
        short: "generated",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Tab), Key::plain(KeyCode::Esc)],
        hint: "tab/esc",
        label: "back to the diff",
        // A mode's way out: it always shows.
        priority: 0,
        group: Group::Navigate,
        short: "diff",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last file",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::plain(KeyCode::PageDown), Key::plain(KeyCode::PageUp)],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "show/hide files pane",
        priority: HELP_ONLY,
        group: Group::View,
        short: "files pane",
    },
    // In the diff they are hunks: as `GLOBAL`'s back, `[` would close the
    // diff under a user who thinks the diff has the keys.
    Entry {
        keys: &[Key::char(']'), Key::char('[')],
        hint: "]/[",
        label: "hunks: tab goes back to the diff",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "hunks",
    },
];

const PANE_JUMP: usize = 1;
const PANE_NAMES: usize = 2;
const PANE_FOLD: usize = 3;
const PANE_BACK: usize = 4;
const PANE_TREE: usize = 7;
const PANE_HUNK: usize = 8;

/// The keys the pane's name filter takes (NEX-298).
const PANE_TYPING: [Entry; 4] = [
    filter_line::typing_key("enter", "jump"),
    filter_line::typing_key("up/down", "move"),
    filter_line::typing_key("esc", "clear"),
    filter_line::typing_key("tab", "back to the diff"),
];
/// The same after `f`: Esc goes back to the diff, as it closed the picker.
const PANE_TYPING_F: [Entry; 4] = [
    filter_line::typing_key("enter", "jump"),
    filter_line::typing_key("up/down", "move"),
    filter_line::typing_key("esc", "back"),
    filter_line::typing_key("tab", "back to the diff"),
];

/// What `i` says with no review of mine and no head I looked at before
/// (NEX-299).
const NO_START: &str =
    "no review of yours and no earlier look at this diff: i has nothing to narrow to";

/// What a key of the diff says while the pane has the keys.
const PANE_NOTE: &str = "tab goes back to the diff";

/// The note `f` leaves while it is an alias (NEX-298).
const F_GOES: &str = "use tab, then / · f goes in the next release";

/// The cursor's name for the generated group: no path is empty.
const GROUP_KEY: &str = "";

const SCROLL: usize = 0;
const HUNK: usize = 1;
const FILE: usize = 2;
const PANE: usize = 3;
const TREE: usize = 4;
const UNVIEWED: usize = 5;
const FOLD: usize = 6;
const PAGE: usize = 7;
const ENDS: usize = 8;
const SIDEWAYS: usize = 9;
const SYNC: usize = 10;
const BROWSE: usize = 11;
const THREAD: usize = 12;
const OPEN_THREAD: usize = 13;
const UNFOLD: usize = 14;
const WRAP: usize = 15;
const LAYOUT: usize = 16;
const MORE: usize = 17;
const WHOLE: usize = 18;
const APPROVE: usize = 19;
const COMMENT: usize = 20;
const ACT: usize = 21;
const PATH: usize = 22;
const UNSEEN: usize = 24;
const ORDER: usize = 25;
const SPACE: usize = 26;
const COMMITS: usize = 27;
const STEP: usize = 28;
const SEARCH: usize = 29;
const CLEAR: usize = 30;
const PICK: usize = 31;
const SINCE: usize = 32;
const MARK: usize = 33;
const ALL_TEXT: usize = 34;
const OLD_SPACE: usize = 35;
const WHY: usize = 36;
const LINES: usize = 37;

/// Lines kept between the line cursor and the screen's edge, where there
/// are more.
const CURSOR_MARGIN: usize = 3;

/// The `a` menu's title: its keys (NEX-231).
const MENU_TITLE: &str = "thread";
/// The keys on its bottom border (NEX-259).
const MENU_KEYS: &[(&str, &str)] = &[
    ("j/k", "move"),
    ("g/G", "ends"),
    ("enter", "pick"),
    ("esc/q", "close"),
];

/// Lines `e` shows around a hunk (NEX-206), as GitHub's expand arrows.
const MORE_LINES: u32 = 20;
/// Enter shows a gap of at most this many hidden lines whole (NEX-301).
const SMALL_GAP: u32 = 40;

/// Columns `h` and `l` move.
const SIDE_STEP: usize = 8;

/// Files read ahead for syntax colour, after the ones in view (NEX-156).
const AHEAD: usize = 2;

/// From this width the file tree shows beside the diff; narrower, it
/// takes the whole body, and only while it has the keys (NEX-298).
const TREE_BESIDE: u16 = 100;
/// From this width the files pane shows beside a PR's diff unless the
/// account hid it (NEX-258, founder 2026-11-02).
const FILES_PANE: u16 = 140;

/// No diff yet: no rows.
static NO_ROWS: Rows = Rows {
    rows: Vec::new(),
    files: Vec::new(),
    hunks: Vec::new(),
};

pub const NAME: &str = "Diff";

/// What one row of the screen shows (NEX-205).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    /// A row of the diff, by its index into `DiffRows::rows`.
    Row(usize),
    /// A review thread's own row, by its index into the view's threads.
    Thread(usize),
    /// Line `k` of an unfolded thread's text. While the rest of the text
    /// wraps (#744), the row after the last line says so.
    Text(usize, usize),
    /// Before the first line of a block that moved (NEX-300), by that
    /// line's row: where it came from, or where it went.
    Moved(usize),
    /// Piece `k` (1, 2, …) of a wrapped line, by its row (NEX-177).
    Wrap(usize, usize),
    /// A row of the split view (NEX-177): the old side's row and the new
    /// side's (a context line is on both), and the piece of a wrapped pair
    /// (0 first).
    Pair(Option<usize>, Option<usize>, usize),
    /// Line `n` (new side) of a file's text, shown in gap `g`
    /// (`DiffView::gaps`), and its piece (NEX-206).
    Ctx(usize, u32, usize),
    /// The row after a file's last hunk: how many lines follow (gap `g`).
    Tail(usize),
    /// While `/` filters (NEX-296): how many files have no match and how
    /// many have no lines to search, all folded. The last row.
    NoMatch(usize, usize),
}

/// A line that wraps: a row of the diff, or line `n` of file `i`'s text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum At {
    Row(usize),
    Ctx(usize, u32),
}

/// Where the rows of measured wrapped lines start (`Shown::starts`): the
/// char and its byte, so a row is drawn without walking the line before
/// it.
type Starts = HashMap<(At, usize), Vec<(usize, usize)>>;

/// The unchanged lines before a hunk, or after a file's last hunk
/// (NEX-206), from the hunks' `@@` lines.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Gap {
    file: usize,
    /// Its place in the file: 0 before the first hunk; the tail is last.
    k: usize,
    /// Its first line on the new side, and its last; the tail's last is
    /// the file's last line, known only with the file's text.
    from: u32,
    to: Option<u32>,
    /// A line's number on the old side is its new one plus this.
    offset: i64,
    /// GitHub's section text after the second `@@`, cleaned.
    section: String,
    /// The hunk it is before; `None` for the tail.
    hunk: Option<usize>,
}

/// What a file's text is read for (NEX-206): the gap `k` of the file, or
/// the whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Want {
    More(usize),
    /// Enter: the whole gap when it is small (NEX-301).
    Enter(usize),
    Whole,
}

/// What one line row draws: its text, changed words, colour, kind and
/// numbers, from the diff or from the file's text (NEX-206).
struct Drawn<'a> {
    at: At,
    text: &'a str,
    changed: &'a [std::ops::Range<usize>],
    paint: Option<&'a [(usize, usize, Colour)]>,
    kind: LineKind,
    old: Option<u32>,
    new: Option<u32>,
    /// A review thread is on this line.
    thread: bool,
    /// The host's line holds hidden characters (NEX-242).
    hidden_chars: bool,
    /// A line of a patch of patches (NEX-247): what it is in its patch.
    inner: Option<Inner>,
    /// Its change only touches whitespace and `_` hides such changes
    /// (NEX-258): drawn faint, not as a change.
    space: bool,
    /// Its block moved (NEX-300).
    moved: bool,
    /// The `/` filter's matches in its text (NEX-296), by start.
    found: &'a [Mark],
}

/// One commit of the PR at a time (NEX-258, commit steps; founder
/// 2026-11-02: `C`, then `(` `)`).
#[derive(Debug, Default)]
struct Commits {
    /// The PR's commits, oldest first, from the first answer.
    steps: Arc<Vec<gic_core::xray::commit_diff::Step>>,
    /// The commit shown; `None` until the first comes, while the PR's
    /// diff still shows.
    at: Option<usize>,
    /// A commit is asked for and not here yet.
    reading: bool,
    /// The PR's diff to go back to, and whether it is for the PR's head;
    /// a newer one that comes meanwhile takes its place.
    pr: Option<(Arc<DiffRows>, bool)>,
    /// The PR diff's hunks: a save while a commit shows keeps the PR's
    /// seen marks, never the commit's.
    pr_hunks: Vec<HunkId>,
    /// The commit last asked for (`None`: the first): asked again when
    /// the view comes back while it reads.
    asked: Option<String>,
    /// The PR's commits as GitHub counts them: more than `steps` when
    /// GitHub lists only the first 250.
    total: u64,
}

/// Where the change since my review starts (NEX-299).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Start {
    /// The commit of my latest review on GitHub.
    Review,
    /// No review of mine: the head of the diff I last opened, then.
    Looked { at_ms: i64 },
}

/// The diff narrowed to what changed since my review (`i`, NEX-299;
/// founder 2026-11-03: D6, as `i` in `:next`). One scope at a time: `C`
/// leaves it, and `i` leaves commit steps.
#[derive(Debug)]
struct Since {
    start: Start,
    /// The older head and the PR diff's head when `i` was pressed.
    from: String,
    to: String,
    /// The answer is on its way; the whole PR shows meanwhile.
    reading: bool,
    /// How the two heads relate, once the rows show.
    how: Option<gic_core::xray::compare::How>,
    /// What GitHub said came after my review, when read for this range.
    pushes: Option<gic_core::xray::since::Pushes>,
    /// The range cannot be told: why. The whole PR shows.
    not_known: Option<gic_core::xray::since::NotKnown>,
    /// The PR's diff to go back to, and whether it is for the PR's head;
    /// a newer one that comes meanwhile takes its place.
    pr: Option<(Arc<DiffRows>, bool)>,
    /// The PR diff's hunks: a save while the range shows keeps the PR's
    /// seen marks.
    pr_hunks: Vec<HunkId>,
}

/// The line cursor and the lines chosen with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Picked {
    /// The line the cursor is on. In a pair of the split view it says the
    /// side too: each side has its own row.
    at: line_card::At,
    /// The other end of a range.
    from: Option<line_card::At>,
    /// The side to stay on where the lines show side by side.
    old: bool,
}

/// How the diff lays out its lines (NEX-177): `s` cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    /// Split from `SPLIT_FROM` columns, else unified.
    #[default]
    Auto,
    Unified,
    Split,
}

/// From this many columns of diff, `Mode::Auto` shows the old and the new
/// side by side: hunk measures 160, and most delta users pick it (doc 30).
const SPLIT_FROM: usize = 160;
/// The overview rail (NEX-258) shows on a diff wider than this.
const RAIL_FROM: usize = 40;
/// The hunk rail's column before each line (NEX-295, founder 2026-11-03:
/// D1 a). Heads and file headers draw over it.
const HUNK_RAIL: usize = 1;
/// A row counts toward a hunk's seen mark only after this long on screen
/// without a break (NEX-295, founder 2026-11-03: D8): paging fast sees
/// nothing.
pub(crate) const SEEN_AFTER_MS: i64 = 300;

/// A wrapped line takes at most this many rows; the last one then ends in
/// the cut mark (NEX-177). A minified file can hold a line of megabytes:
/// 45,000 rows of it help no reader, and `w` cuts it so h/l scroll it.
const WRAP_ROWS: usize = 100;

/// The comment text that wraps in one frame, in bytes, after the threads
/// near the screen (#657). Long lines wrap at about 14 ms a megabyte, so
/// this share takes about 1 ms. At the PR view's limit (150 threads of 50
/// comments) with comments of 2,200 characters, `b` or a new width
/// wrapped 17 MB in one frame of 235 ms.
const WRAP_SHARE: usize = 64 * 1024;

/// The comment text that the threads near the screen wrap in one frame,
/// in bytes (#744): at least one comment of a thread with no text on the
/// screen yet. A thread at GitHub's limit (50 comments of 65,536
/// characters) took 54 ms in one frame; this share of it takes about 1 ms.
const NEAR_SHARE: usize = 64 * 1024;

/// The files pane's last chosen row (a file's path) for each of the newest
/// `PRS_KEPT` PRs (NEX-246, NEX-298). The app owns it and shares it with
/// each diff it opens: the diff of the same PR, opened again in the same
/// run, puts the pane's cursor on that row.
pub type FilePicks = Rc<RefCell<Memories<PrId, String>>>;

/// The Viewed marks the user set with `V` and did not send yet (NEX-297),
/// per PR. The app owns them and shares them with each diff it opens: a
/// diff that leaves and comes back shows them again. Only in memory: a
/// mark is GitHub's, and gic holds none of its own.
pub type WaitingMarks = Rc<RefCell<HashMap<PrId, Waiting>>>;

/// A PR's marks that wait, for the head whose files the user read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    pub pr_ref: gic_proto::PrRef,
    /// The PR's host ID.
    pub node_id: String,
    pub head_oid: String,
    /// By path: `true` marks it Viewed, `false` takes the mark back.
    pub marks: BTreeMap<String, bool>,
    /// They are on their way: `V` changes none of them until the answer.
    pub sending: bool,
}

impl Waiting {
    pub fn plan(&self, pr: &PrId) -> gic_core::viewed::Plan {
        gic_core::viewed::Plan {
            pr: pr.clone(),
            pr_ref: self.pr_ref.clone(),
            node_id: self.node_id.clone(),
            head_oid: self.head_oid.clone(),
            marks: self
                .marks
                .iter()
                .map(|(path, viewed)| gic_core::viewed::Mark {
                    path: path.clone(),
                    viewed: *viewed,
                })
                .collect(),
        }
    }
}

/// A new [`FilePicks`].
pub fn file_picks() -> FilePicks {
    Rc::new(RefCell::new(Memories::new(PRS_KEPT)))
}

/// Threads whose `a` menu choice the diff keeps (NEX-246).
const THREADS_KEPT: usize = 200;

/// The `a` menu on a review thread (NEX-231): the writes the thread
/// takes. Resolve or unresolve is in it only when GitHub allows it
/// (`review::thread_refusal`).
struct ThreadMenu {
    /// The thread's node ID.
    thread: String,
    items: Vec<WriteKind>,
    choice: Choice,
}

/// The writes `th` takes, in the `a` menu's order.
fn thread_writes(th: &ThreadRecord) -> Vec<WriteKind> {
    let toggle = if th.is_resolved {
        WriteKind::Unresolve
    } else {
        WriteKind::Resolve
    };
    let mut items = vec![WriteKind::Reply];
    if review::thread_refusal(toggle, th).is_none() {
        items.push(toggle);
    }
    items
}

/// A file status letter's tone (NEX-258): the letter says it without
/// colour (A added, D removed, M changed, R renamed).
fn status_style(status: &FileStatus, t: &crate::theme::Theme) -> Style {
    match status {
        FileStatus::Added => t.good,
        FileStatus::Removed => t.alert,
        FileStatus::Renamed | FileStatus::Copied => t.notable,
        FileStatus::Modified | FileStatus::Changed => t.warn,
        _ => t.muted,
    }
}

/// One line of an unfolded thread, cut to the screen's width.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TextLine {
    /// Who wrote comment `c`, and when (the age is drawn with the frame).
    Author(usize),
    /// A piece of a comment's text, cleaned.
    Body(String),
    /// The first piece of a code line that held hidden characters
    /// (NEX-243): it has the diff's mark.
    Marked(String),
    /// Before a code block that holds hidden characters: how many
    /// (`HiddenCode::words`), and whether it is a suggestion.
    Note(String, bool),
    /// GitHub hid comment `c` (minimized): why.
    Hidden(usize),
    /// Not every comment was read.
    Cut(String),
}

/// A thread's lines as far as they wrapped (#744): one piece for each
/// time it wrapped more, each the lines of one or more comments.
#[derive(Debug, Clone, Default)]
struct Lines {
    pieces: Vec<Rc<[TextLine]>>,
    /// The count of lines up to the end of each piece.
    ends: Vec<usize>,
    /// Every comment, and the note on comments not read, wrapped.
    whole: bool,
}

impl Lines {
    fn len(&self) -> usize {
        self.ends.last().copied().unwrap_or(0)
    }

    fn get(&self, j: usize) -> Option<&TextLine> {
        let p = self.ends.partition_point(|&end| end <= j);
        let start = p.checked_sub(1).map_or(0, |q| self.ends[q]);
        self.pieces.get(p)?.get(j - start)
    }

    /// The rows the lines take on screen: one more while the rest wraps.
    fn rows(&self) -> usize {
        self.len() + usize::from(!self.whole)
    }
}

/// A thread's lines, the width they are wrapped to, and how far (#744).
#[derive(Debug, Default)]
struct Wrapped {
    room: usize,
    lines: Lines,
    /// The next step of `text_step`.
    next: usize,
    /// It was near the screen: its lines show while the rest wraps.
    shows: bool,
}

/// The rows on screen, in order: the layout's rows with each thread's row
/// after its line, and an unfolded thread's text after its row.
#[derive(Debug, Default)]
struct Shown {
    items: Vec<Item>,
    /// The place in `items` of each file's header, by file index.
    files: Vec<usize>,
    /// The places in `items` of the hunk headers, in order.
    hunks: Vec<usize>,
    /// The text of each unfolded thread, by thread index.
    texts: HashMap<usize, Lines>,
    /// Unfolded threads whose text is not all wrapped yet (#657), by
    /// thread index, in the rows' order: each shows its row and no text,
    /// or near the screen the lines that wrapped (#744).
    waiting: Vec<usize>,
    /// The width the threads' text wraps to.
    room: usize,
    /// Thread rows, and those of open threads, on screen.
    threads: usize,
    open: usize,
    /// The lines show side by side (NEX-177).
    split: bool,
    /// Where the rows of a wrapped line start, by its row and the width it
    /// wraps to: only for lines that had to be measured (`Pieces`).
    starts: Starts,
    /// The width the texts were cut for.
    cols: usize,
    /// The files whose lines show side by side, by index.
    split_files: Vec<bool>,
    /// Line numbers take this many columns: the diff's, or more when a
    /// file's text shows lines past them (NEX-206).
    num_w: usize,
    /// Gap rows on screen with lines still hidden.
    gaps: usize,
    /// Per file: the hidden characters (NEX-242) of its hunks' lines and
    /// of its lines shown around them, which the header counts.
    file_hidden: Vec<usize>,
    /// The overview rail's counts (NEX-258): before item `i`, how many
    /// rows add lines, remove lines and are threads; then how many rows
    /// start a line of code (NEX-295: how far a sticky hunk head is
    /// above). A frame reads a stretch's counts as two lookups.
    marks: Vec<[u32; 4]>,
    /// While `/` filters (NEX-296): the place of the row that counts the
    /// files with no match. A file folded there has its place in `files`
    /// at the next file shown, or at this row: no row is in it.
    no_match: Option<usize>,
}

impl Shown {
    /// The hunk place `q` is in (NEX-295), by its index in `hunks`: from
    /// its head to the next head or file header. Two binary searches.
    fn hunk_at(&self, q: usize) -> Option<usize> {
        // The row of files `/` folds is in no hunk (NEX-296).
        if self.no_match.is_some_and(|p| q >= p) {
            return None;
        }
        let j = self.hunks.partition_point(|&h| h <= q).checked_sub(1)?;
        let file = |p: usize| self.files.partition_point(|&f| f <= p);
        (file(q) == file(self.hunks[j])).then_some(j)
    }

    /// Where hunk `j`'s rows end: the next head, the next file's header,
    /// or the end.
    fn hunk_end(&self, j: usize) -> usize {
        let next = self.hunks.get(j + 1).copied();
        let file = self
            .files
            .get(self.files.partition_point(|&f| f <= self.hunks[j]))
            .copied();
        next.into_iter()
            .chain(file)
            .chain(self.no_match)
            .min()
            .unwrap_or(self.items.len())
    }
}

/// The text `/` searches in the diff (NEX-296): the whole line is one
/// literal text with the list's smart case, so `std::sync` or `@x` find
/// code. It has no fields and offers no values.
pub struct DiffText;

impl gic_core::filter::Fields for DiffText {
    const FIELDS: &'static [gic_core::filter::Field] = &[];
    const AT: &'static str = "";
    const LITERAL: bool = true;
    fn plain(&self, _: &gic_core::filter::Needle) -> bool {
        false
    }
    fn text(&self, _: &str, _: &gic_core::filter::Needle) -> Option<bool> {
        None
    }
    fn facet_texts<'a>(&'a self, _: &str, _: &mut Vec<std::borrow::Cow<'a, str>>) {}
    fn value(&self, _: &str, _: &str, _: i64) -> Option<bool> {
        None
    }
}

/// Numbers for the diff's searches: unique in the run, so an answer finds
/// its view and its query among several diffs (NEX-149).
static SEARCHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A search the diff sent (NEX-296): its number, its query, and the rows
/// and threads it searched. An answer is for the rows on screen only
/// when they are the same rows.
#[derive(Debug, Clone)]
struct Asked {
    seq: u64,
    query: String,
    rows: Arc<DiffRows>,
    threads: Arc<Vec<find::Thread>>,
}

impl Asked {
    fn is_for(&self, query: &str, rows: &Arc<DiffRows>, threads: &Arc<Vec<find::Thread>>) -> bool {
        self.query == query && Arc::ptr_eq(&self.rows, rows) && Arc::ptr_eq(&self.threads, threads)
    }
}

/// The two versions a versions diff is between, and its files (NEX-233,
/// NEX-347).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Versions {
    /// The older head and its name (`v2`).
    pub a: String,
    pub a_label: String,
    /// The newer head and its name.
    pub b: String,
    pub b_label: String,
    /// The file it opens at. Host text.
    pub path: String,
    /// Every file it shows, in the compare's order; `path` is one.
    pub paths: Vec<String>,
}

/// The file a versions diff showed when it left (NEX-347): the compare
/// that opened it puts its cursor there on Back.
pub type FileAt = Rc<RefCell<Option<String>>>;

/// The files pane while it has the keys (NEX-298).
struct Pane {
    /// The tree rows that show, as indexes into `DiffRows::tree`.
    rows: Vec<usize>,
    /// The places in `rows` the cursor stops at: not the folders.
    stops: Vec<usize>,
    /// The name filter's text and the chosen stop.
    filter: Filter,
    /// `/` has the keys. Its text lasts only as long as this.
    typing: bool,
    /// `f` in the diff opened it: Esc in the input closes the pane too,
    /// as it closed the file picker `f` used to open.
    by_alias: bool,
    /// The row it opened on: a cursor that stayed there is no choice, and
    /// keeps no memory.
    opened: Option<String>,
    /// The row when `/` took the keys: Esc comes back to it when the text
    /// chose nothing.
    before: Option<String>,
}

/// What GitHub's Viewed marks say of the files of one head (#977).
struct MarksSaid {
    viewed: usize,
    files: usize,
    /// Files with no mark.
    not_known: usize,
    /// gic read the mark of every file GitHub lists; else the count is a
    /// floor (`ViewedFiles::complete`).
    whole: bool,
    /// The time of the oldest mark, when it is more than a minute older
    /// than the diff, or when the last read of the marks failed.
    old_at: Option<i64>,
}

impl MarksSaid {
    /// `1/5 viewed on GitHub, 1 not known` and `(as of 2h ago)`; `at least 1/5
    /// viewed on GitHub` of a set that is not whole. Where `room` is short, the age
    /// takes its narrow form, then what is not known.
    fn said(&self, count: &str, room: usize, now_ms: i64) -> (String, Option<String>) {
        let (long, short) = match (self.whole, self.not_known) {
            (false, _) => (format!("at least {count} viewed on GitHub"), None),
            (true, 0) => (format!("{count} viewed on GitHub"), None),
            (true, n) => (
                format!("{count} viewed on GitHub, {n} not known"),
                Some(format!("{count} viewed on GitHub, {n} ?")),
            ),
        };
        let Some(age) = self.old_at.map(|at| ago(now_ms, at)) else {
            return (long, None);
        };
        let (whole, narrow) = (format!("(as of {age})"), format!("({age})"));
        let fits = |words: &str, age: &str| width(words) + 1 + width(age) <= room;
        if fits(&long, &whole) {
            (long, Some(whole))
        } else if fits(&long, &narrow) {
            (long, Some(narrow))
        } else {
            (short.unwrap_or(long), Some(narrow))
        }
    }
}

pub struct DiffView {
    pr: PrSummary,
    /// A diff between two versions, not the PR's diff (NEX-233).
    versions: Option<Versions>,
    /// Files of a versions diff whose newer text came but did not match.
    text_misfit: HashSet<String>,
    /// A versions diff as its last step left it (NEX-347): per file, what
    /// it compares, whether it is read yet, and its text.
    compared: Option<Arc<gic_core::xray::compare_diff::WholeDiff>>,
    /// Where a versions diff tells its opener the file it left on.
    left_at: Option<FileAt>,
    /// The file not read yet that the user moved to, as last told to the
    /// session (NEX-370).
    read_next: Option<usize>,
    /// The diff and its rows, built by core (NEX-109).
    diff: Option<Arc<DiffRows>>,
    /// The diff is for the PR's latest known head.
    current: bool,
    error: Option<String>,
    /// The first read on its way (NEX-255).
    wait: super::status::Wait,
    /// Rows (indices into the diff's rows) with a review thread on their
    /// line.
    threads: HashSet<usize>,
    /// The PR's review threads, as its detail last brought them.
    list: Vec<ThreadRecord>,
    /// Their code blocks with hidden characters, from the same detail.
    code: Arc<BodiesCode>,
    /// The threads after each row with a thread on its line, by row.
    after_row: HashMap<usize, Vec<usize>>,
    /// Per file: the threads on its lines, and those whose line is not in
    /// the diff (outdated), which show under the file's header.
    on_lines: Vec<Vec<usize>>,
    off_lines: Vec<Vec<usize>>,
    /// Unfolded threads, by node ID: a new detail keeps them.
    unfolded: HashSet<String>,
    /// Unfolded threads' lines and the width they are wrapped to, by node
    /// ID (NEX-301): with `b` every thread's, and each key that builds the
    /// rows again would wrap them again. A new detail clears them.
    wrapped: RefCell<HashMap<String, Wrapped>>,
    /// The comment text that may still wrap in this frame, in bytes
    /// (#657): `wrap_share` again after each frame.
    wrap_left: Cell<usize>,
    /// What a frame may wrap: `WRAP_SHARE`.
    wrap_share: usize,
    /// The same for the threads near the screen (#744): `near_share`
    /// again after each frame, `NEAR_SHARE`.
    near_left: Cell<usize>,
    near_share: usize,
    /// Threads waited for their lines after the last frame: the next
    /// frame comes at once and wraps more.
    wrapping: Cell<bool>,
    /// The thread `n`, `N`, Ctrl-n or Ctrl-p went to: Enter opens it.
    chosen: Option<String>,
    /// The rows on screen, built when needed (`shown`).
    shown_cache: RefCell<Option<Shown>>,
    /// Something they show changed: build them again.
    dirty: Cell<bool>,
    /// Long lines wrap (NEX-177); else they are cut and h/l scroll.
    wrap: bool,
    /// Unified, split, or by width (NEX-177).
    mode: Mode,
    /// The width the last frame gave the rows.
    cols: Cell<usize>,
    /// The overview rail took a column from the rows (NEX-258).
    rail_on: Cell<bool>,
    /// Threads per file, by index.
    file_threads: Vec<usize>,
    /// Threads per tree row; a folder counts those of all its files.
    tree_threads: Vec<usize>,
    /// The tree row of each file.
    tree_rows: Vec<usize>,
    /// Syntax colour per row (NEX-72): `(start, end, colour)` over the
    /// chars of the line's text. `None` until it arrives, or when the line
    /// stays plain.
    paint: Vec<Option<Vec<(usize, usize, Colour)>>>,
    /// Generated files show their lines (`z`, NEX-156).
    open_generated: bool,
    /// The place, in the shown rows, of the first row on screen.
    top: Cell<usize>,
    left: usize,
    /// Rows the last frame showed, for paging.
    page: Cell<usize>,
    /// The files pane has the keys (Tab, NEX-298).
    pane: Option<Pane>,
    /// The row the pane's cursor last had, per PR (NEX-246).
    picks: FilePicks,
    /// The file tree is open beside the diff (`t`, NEX-156) below
    /// `FILES_PANE` columns. Without the keys it has no chosen row of its
    /// own: it marks the file in view.
    tree: bool,
    /// From `FILES_PANE` columns the files pane shows unless the account
    /// hid it (`t`, NEX-258, founder 2026-11-02).
    hide_files: bool,
    /// The width of the last frame's body: `t` hides the pane on a wide
    /// screen, and opens the tree on a narrow one.
    body_w: Cell<u16>,
    /// Changes that only touch whitespace are hidden (`_`, NEX-258): such
    /// hunks fold to their head, such lines are faint. Kept per account.
    hide_space: bool,
    /// Commit steps (`C`, NEX-258): one commit at a time.
    commit: Option<Commits>,
    /// It opens on what changed since my review: `Some(None)` until the
    /// PR's diff comes, then the read to ask for, once.
    opens_since: Option<Option<Command>>,
    /// What changed since my review (`i`, NEX-299).
    since: Option<Since>,
    /// The head of this diff I looked at before it opened (NEX-299), as
    /// the session kept it: the first answer holds. `None`: not told yet.
    looked_before: Option<Option<gic_core::seen::Looked>>,
    /// Each thread's original commit, from the PR's detail: in commit
    /// steps a thread shows in its own commit.
    thread_commits: BTreeMap<String, Option<String>>,
    /// GitHub's Viewed marks, as the session last sent them (NEX-156).
    viewed: Option<Arc<ViewedFiles>>,
    /// Each file's mark, when the marks are for this diff's head; `None`
    /// is unknown, never "unviewed".
    file_viewed: Vec<Option<Viewed>>,
    /// Reading the marks failed: why.
    viewed_error: Option<String>,
    /// The marks `V` set that were not sent yet (NEX-297).
    waiting: WaitingMarks,
    /// gic sends no writes: `V` is not offered.
    read_only: bool,
    /// Files asked for syntax colour for this diff, while in view
    /// (NEX-72), and read ahead (NEX-156).
    asked: HashSet<String>,
    ahead: HashSet<String>,
    /// Files whose colours arrived.
    coloured: HashSet<String>,
    /// Reading the files for syntax colour failed: why.
    colour_error: Option<String>,
    /// What the last key did (`o`, NEX-70), until the next key.
    said: Option<(String, bool)>,
    /// Where to open, once the diff arrives: a path, the side (right:
    /// `true`) and a line; no line, the file (NEX-161).
    goal: Option<(String, bool, Option<u64>)>,
    /// The gaps of the diff's files (NEX-206), the gap before each hunk
    /// row, and each file's tail.
    gaps: Vec<Gap>,
    hunk_gap: HashMap<usize, usize>,
    /// Each hunk of the diff, in order, with its identity (NEX-258).
    hunk_ids: Vec<HunkId>,
    /// By the row of a hunk's first and last line: the hunk's index.
    hunk_first: HashMap<usize, usize>,
    hunk_last: HashMap<usize, usize>,
    /// Hunks seen: stored, and since the diff opened (NEX-258). `fresh`
    /// says the diff has seen hunks to save; `reached` holds, per hunk,
    /// the last of its rows shown without a gap from its first line.
    seen: RefCell<std::collections::HashSet<u64>>,
    fresh: Cell<bool>,
    reached: RefCell<HashMap<usize, usize>>,
    /// The first row and the rows the last frame drew of the diff.
    drawn_rows: Cell<Option<(usize, usize)>>,
    /// The rows on screen and not covered, from the time each frame
    /// changed them (NEX-295): a row counts toward its hunk's seen mark
    /// once it stayed on screen for `SEEN_AFTER_MS`. Only the frame that
    /// was on screen then and the frames since are kept.
    windows: RefCell<std::collections::VecDeque<(i64, usize, usize)>>,
    /// A hunk on screen is not seen yet: frames come while it waits.
    waits: Cell<bool>,
    /// The diff may still open at the first hunk not seen (NEX-295, D4):
    /// until a goal or a key. Each new head is decided again (a push).
    resume: bool,
    /// The head whose diff the resume was decided on, and whether it
    /// moved the view.
    resumed: Option<(String, bool)>,
    /// The stored seen marks came.
    seen_read: bool,
    /// Each hunk row's place in its file, the file's hunk count and the
    /// file, for "hunk 2/5" and "new file" (NEX-258).
    hunk_place: HashMap<usize, (usize, usize, usize)>,
    tails: HashMap<usize, usize>,
    /// Files' text at the diff's head, by path: read once.
    texts: HashMap<String, Arc<FileText>>,
    /// Lines shown in a gap, by path and the gap's place in its file; the
    /// files that show whole. A new diff of the same head keeps them.
    opened: HashMap<(String, usize), u32>,
    whole: HashSet<String>,
    /// The file whose text is being read, and what to show when it comes:
    /// more lines in a gap (its place), or the whole file (`None`).
    reading: Option<(String, Want)>,
    /// The last frame showed syntax colour.
    syntax: Cell<bool>,
    /// The PR's host ID, for writes: from the view that opened the diff,
    /// or the PR's detail when it comes (NEX-231).
    node_id: Option<String>,
    /// The viewer's login: GitHub takes no approval of an own PR.
    me: Option<String>,
    /// The card under a line (NEX-234 part 2), while it is open.
    card: Option<Card>,
    /// A card closed while it was read: the session is told.
    card_left: bool,
    /// The view is back with a card whose read can have stopped.
    card_asks: bool,
    /// The line cursor, while it is on.
    picked: Cell<Option<Picked>>,
    /// The `a` menu, while it is open.
    menu: Option<ThreadMenu>,
    /// The write the `a` menu last had chosen, per thread node ID
    /// (NEX-246). Never carried to another thread.
    menu_memory: Memories<String, WriteKind>,
    /// The `/` filter (NEX-296): the list's input, over the text shown.
    search: Option<FilterLine<DiffText>>,
    /// The search on its way; the last answer and the search it answers.
    search_asked: Option<Asked>,
    found: Option<(Asked, Arc<Found>)>,
    /// Each thread of `list` as the search reads it: its texts, copied
    /// only while `/` is on, from the file and the row of `thread_places`
    /// (`None`: this diff does not show it).
    search_threads: Option<Arc<Vec<find::Thread>>>,
    thread_places: Vec<Option<(usize, Option<usize>)>>,
    /// Threads the filter unfolded for their match, by node ID: folded
    /// again when it changes or ends.
    search_opened: HashSet<String>,
    /// The last search failed: it is not asked again for the same query
    /// and rows.
    search_failed: Option<Asked>,
}

/// Who wrote a thread's comment, as its row says it.
fn comment_author(c: &gic_core::cache::CommentRecord, me: Option<&str>) -> String {
    super::text::author(c.author_login.as_deref(), c.author_kind, me)
}

impl DiffView {
    /// `threads`: the PR's review threads, to mark their lines, and
    /// `code`: their code blocks with hidden characters, as the cache
    /// found them (`PrView::code`). The PR's detail can bring both later
    /// (NEX-158: `d` in the list).
    pub fn new(pr: PrSummary, threads: &[ThreadRecord], code: Arc<BodiesCode>) -> Self {
        Self {
            pr,
            versions: None,
            text_misfit: HashSet::new(),
            compared: None,
            left_at: None,
            read_next: None,
            diff: None,
            current: false,
            error: None,
            wait: super::status::Wait::default(),
            threads: HashSet::new(),
            list: threads.to_vec(),
            code,
            wrapped: RefCell::default(),
            wrap_left: Cell::new(WRAP_SHARE),
            wrap_share: WRAP_SHARE,
            near_left: Cell::new(NEAR_SHARE),
            near_share: NEAR_SHARE,
            wrapping: Cell::new(false),
            after_row: HashMap::new(),
            on_lines: Vec::new(),
            off_lines: Vec::new(),
            unfolded: HashSet::new(),
            chosen: None,
            shown_cache: RefCell::new(None),
            dirty: Cell::new(true),
            wrap: true,
            mode: Mode::Auto,
            cols: Cell::new(80),
            rail_on: Cell::new(false),
            file_threads: Vec::new(),
            tree_threads: Vec::new(),
            tree_rows: Vec::new(),
            paint: Vec::new(),
            open_generated: false,
            top: Cell::new(0),
            left: 0,
            page: Cell::new(20),
            pane: None,
            picks: file_picks(),
            tree: false,
            hide_files: false,
            body_w: Cell::new(0),
            hide_space: false,
            commit: None,
            since: None,
            looked_before: None,
            opens_since: None,
            thread_commits: BTreeMap::new(),
            viewed: None,
            file_viewed: Vec::new(),
            viewed_error: None,
            waiting: WaitingMarks::default(),
            read_only: false,
            asked: HashSet::new(),
            ahead: HashSet::new(),
            coloured: HashSet::new(),
            colour_error: None,
            said: None,
            goal: None,
            gaps: Vec::new(),
            hunk_gap: HashMap::new(),
            hunk_place: HashMap::new(),
            hunk_ids: Vec::new(),
            hunk_first: HashMap::new(),
            hunk_last: HashMap::new(),
            seen: RefCell::default(),
            fresh: Cell::new(false),
            reached: RefCell::default(),
            drawn_rows: Cell::new(None),
            windows: RefCell::default(),
            waits: Cell::new(false),
            resume: true,
            resumed: None,
            seen_read: false,
            tails: HashMap::new(),
            texts: HashMap::new(),
            opened: HashMap::new(),
            whole: HashSet::new(),
            reading: None,
            syntax: Cell::new(false),
            node_id: None,
            me: None,
            card: None,
            card_left: false,
            card_asks: false,
            picked: Cell::new(None),
            menu: None,
            menu_memory: Memories::new(THREADS_KEPT),
            search: None,
            search_asked: None,
            found: None,
            search_threads: None,
            thread_places: Vec::new(),
            search_opened: HashSet::new(),
            search_failed: None,
        }
    }

    /// The line diff between two versions (NEX-233): every file of
    /// `versions.paths`, at `versions.path` (NEX-347). It offers no
    /// writes and shows no threads: they are the PR diff's. `left_at`
    /// gets the file in view when it leaves.
    pub fn versions(pr: PrSummary, versions: Versions, left_at: Option<FileAt>) -> Self {
        let goal = (versions.path.clone(), true, None);
        Self {
            versions: Some(versions),
            left_at,
            goal: Some(goal),
            resume: false,
            ..Self::new(pr, &[], Arc::default())
        }
    }

    /// `v2..v3`, as git writes a range.
    fn range_label(&self) -> Option<String> {
        self.versions
            .as_ref()
            .map(|v| format!("{}..{}", v.a_label, v.b_label))
    }

    /// The command that reads a versions diff: from the file in view,
    /// else the file it opens at (NEX-347).
    fn read_versions(&self) -> Option<Command> {
        let v = self.versions.as_ref()?;
        let here = self.path_in_view().unwrap_or(&v.path);
        Some(Command::CompareDiff {
            id: self.id().clone(),
            a: v.a.clone(),
            b: v.b.clone(),
            paths: v.paths.clone(),
            first: v.paths.iter().position(|p| p == here).unwrap_or(0),
        })
    }

    /// The path of the file in view, once the diff shows.
    fn path_in_view(&self) -> Option<&str> {
        self.diff.as_ref()?;
        let i = self.file_at(self.top.get())?;
        self.files().get(i).map(|f| f.path.as_str())
    }

    /// An answer for this versions diff (NEX-149): its PR and versions.
    fn is_mine(&self, id: &PrId, a: &str, b: &str) -> bool {
        self.versions
            .as_ref()
            .is_some_and(|v| id == self.id() && v.a == a && v.b == b)
    }

    /// A whole diff for this view's files, in its order.
    fn has_my_files(&self, d: &DiffRows) -> bool {
        self.versions.as_ref().is_some_and(|v| {
            v.paths.len() == d.files().len()
                && v.paths.iter().zip(d.files()).all(|(p, f)| *p == f.path)
        })
    }

    /// What file `i` of a versions diff compares, once read (NEX-247).
    fn kind_of(&self, i: usize) -> Option<Kind> {
        self.compared.as_ref()?.files.get(i)?.kind
    }

    /// File `i` of a versions diff is not read yet (NEX-347).
    fn waiting(&self, i: usize) -> bool {
        self.compared
            .as_ref()
            .and_then(|w| w.files.get(i))
            .is_some_and(|f| f.waiting)
    }

    /// File `i` has line counts to show: a versions diff's file has none
    /// with no lines (a binary is not "+0 −0", NEX-233), or after a
    /// rebase when its own change could not be read (NEX-247).
    fn has_counts(&self, i: usize) -> bool {
        if self.versions.is_none() {
            return true;
        }
        match self.kind_of(i) {
            Some(Kind::Changes { own }) => own.is_some(),
            _ => self.files().get(i).is_some_and(|f| f.patch.is_some()),
        }
    }

    /// The file whose rows hold row `at` of the diff.
    fn file_of_row(&self, at: usize) -> Option<usize> {
        let d = self.diff.as_ref()?;
        d.file_rows.partition_point(|&r| r <= at).checked_sub(1)
    }

    pub fn with_viewer(mut self, login: Option<&str>) -> Self {
        self.me = login.map(str::to_owned);
        self
    }

    /// Open on what changed since my review, as `i` shows it, once the
    /// PR's diff is here.
    pub fn since_review(mut self) -> Self {
        self.opens_since = Some(None);
        self
    }

    /// The PR's host ID, when the view that opens the diff knows it: the
    /// writes work before the PR's detail comes again (NEX-231).
    pub fn with_node_id(mut self, node_id: Option<String>) -> Self {
        self.node_id = node_id;
        self
    }

    /// Open at `line` of `path` on one side (a review thread's place,
    /// NEX-161), or at the file when the line is gone (`None`).
    pub fn at_line(mut self, path: &str, right: bool, line: Option<u64>) -> Self {
        self.goal = Some((path.to_owned(), right, line));
        // A thread's line wins over the first hunk not seen (NEX-295).
        self.resume = false;
        self
    }

    /// Open with review thread `node_id` unfolded and chosen: Enter on a
    /// thread in `:xray pr` (NEX-33).
    pub fn with_open_thread(mut self, node_id: &str) -> Self {
        self.unfolded.insert(node_id.to_owned());
        self.chosen = Some(node_id.to_owned());
        self.resume = false;
        self.reshow();
        self
    }

    /// Put the goal's line on the third row, under its file's header.
    fn go_to_goal(&mut self) {
        let Some((path, right, line)) = self.goal.take() else {
            return;
        };
        let Some(d) = self.diff.clone() else {
            return;
        };
        // A file a commit changed can be gone from the PR's diff: a later
        // commit undid the change (NEX-228).
        let Some(i) = d.files().iter().position(|f| f.path == path) else {
            self.note("the file is not in the PR's diff");
            return;
        };
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let row = line.and_then(|n| {
            (start..end).find(|&r| match &d.rows[r] {
                Row::Line(l) => {
                    let at = if right { l.new } else { l.old };
                    at.is_some_and(|a| u64::from(a) == n)
                }
                _ => false,
            })
        });
        // A generated file's lines are folded: open them to show the line.
        if row.is_some_and(|r| self.layout().rows.binary_search(&r).is_err()) {
            self.open_generated = true;
            self.reshow();
        }
        let header = self.file_place(i).unwrap_or(0);
        // A line `_` folds (review of #369): its hunk's head, where its
        // threads show.
        if let Some(head) = row
            .filter(|r| self.place_of_row(*r).is_none())
            .and_then(|r| self.folded_head(r))
            && let Some(at) = self.place_of_row(head)
        {
            self.top
                .set(at.saturating_sub(2).max(header).min(self.max_top()));
            self.note("the thread's line only changes whitespace · _ shows it");
            return;
        }
        match row.and_then(|r| self.place_of_row(r)) {
            Some(at) => self.top.set(at.saturating_sub(2).max(header)),
            None => {
                self.top.set(header);
                // Only a thread asks for a line; a file asks for none.
                if line.is_some() {
                    self.note("the thread's line is not in this diff (outdated)");
                }
            }
        }
        self.top.set(self.top.get().min(self.max_top()));
    }

    fn id(&self) -> &PrId {
        &self.pr.id
    }

    /// Take a new diff: its rows are built (NEX-109); only the thread marks
    /// are found here, in the files that have threads. The view keeps its
    /// place: the same file, and the same line on top when the new diff
    /// still has it (by its old and new numbers); else the file's header.
    fn set_diff(&mut self, diff: Arc<DiffRows>, current: bool) {
        // Its line can be another row now.
        self.close_card();
        let cursor = self.pane_key();
        let keep = self
            .file_at(self.top.get())
            .map(|i| self.files()[i].path.clone());
        let line_on_top = match self.row(self.top.get()) {
            Some(Row::Line(l)) => Some((l.old, l.new)),
            _ => None,
        };
        // The same patches again: a new order (NEX-258), or the stored
        // copy sent again. Their rows are the same, file by file.
        let old = self.diff.clone().filter(|d| {
            (&d.diff.head_oid, &d.diff.base_oid) == (&diff.diff.head_oid, &diff.diff.base_oid)
        });
        let reordered = old.as_ref().is_some_and(|d| d.order != diff.order);
        // The stored copy, then the fetched one, or `r` (NEX-296): the same
        // rows, so `/`'s answer holds for them and nothing moves.
        let same_rows = old
            .as_ref()
            .filter(|d| d.order == diff.order && d.rows.len() == diff.rows.len());
        let filtered_top = same_rows
            .filter(|_| self.found().is_some())
            .map(|_| self.top.get());
        let at_start = self.top.get() == 0;
        // The chosen lines are rows of the diff that leaves.
        if same_rows.is_none() && self.picked.take().is_some() {
            let head = self.diff.as_ref().map(|d| &d.diff.head_oid);
            let why = if head.is_some_and(|h| *h != diff.diff.head_oid) {
                "the PR has new commits".to_owned()
            } else if reordered {
                format!("file order: {}", diff.order.label())
            } else {
                "the diff changed".to_owned()
            };
            self.note(&format!("{why}: choose the lines again"));
        }
        self.mark_rows(&diff);
        // New rows: `/` searches them again (NEX-296). An answer for the
        // old rows never applies to these.
        self.search_asked = None;
        // A file's text is for one head: another head's lines would lie.
        if self.diff.as_ref().map(|d| &d.diff.head_oid) != Some(&diff.diff.head_oid) {
            self.texts.clear();
            self.opened.clear();
            self.whole.clear();
            self.reading = None;
        }
        self.gaps = find_gaps(&diff);
        self.hunk_place = hunk_places(&diff);
        // A versions diff, a commit's, or the change since my review is
        // not the PR's: no seen marks (NEX-258, NEX-299).
        self.hunk_ids =
            if self.versions.is_none() && self.shown_commit().is_none() && !self.narrowed() {
                hunk_ids(&diff)
            } else {
                Vec::new()
            };
        self.hunk_first = self
            .hunk_ids
            .iter()
            .enumerate()
            .map(|(k, h)| (h.first, k))
            .collect();
        self.hunk_last = self
            .hunk_ids
            .iter()
            .enumerate()
            .map(|(k, h)| (h.last, k))
            .collect();
        self.reached.borrow_mut().clear();
        self.hunk_gap.clear();
        self.tails.clear();
        for (g, gap) in self.gaps.iter().enumerate() {
            match gap.hunk {
                Some(r) => self.hunk_gap.insert(r, g),
                None => self.tails.insert(gap.file, g),
            };
        }
        self.tree_rows = vec![0; diff.files().len()];
        for (k, t) in diff.tree.iter().enumerate() {
            if let TreeNode::File { index, .. } = t.node
                && let Some(slot) = self.tree_rows.get_mut(index)
            {
                *slot = k;
            }
        }
        let paint = std::mem::take(&mut self.paint);
        self.paint = vec![None; diff.rows.len()];
        // Colour moves with its file; the others are asked again as they
        // come into view.
        let mut kept = HashSet::new();
        if let Some(old) = &old {
            let range = |d: &DiffRows, i: usize| {
                d.file_rows[i]..d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len())
            };
            let mut by_path = HashMap::with_capacity(old.files().len());
            for (j, file) in old.files().iter().enumerate() {
                by_path.entry(file.path.as_str()).or_insert(j);
            }
            for (i, f) in diff.files().iter().enumerate() {
                let Some(&j) = by_path.get(f.path.as_str()) else {
                    continue;
                };
                let (to, from) = (range(&diff, i), range(old, j));
                if to.len() == from.len()
                    && let (Some(to), Some(from)) = (self.paint.get_mut(to), paint.get(from))
                {
                    to.clone_from_slice(from);
                    kept.insert(f.path.clone());
                }
            }
        }
        if filtered_top.is_some()
            && let Some((asked, _)) = self.found.as_mut()
        {
            asked.rows = Arc::clone(&diff);
        }
        self.diff = Some(diff);
        self.reshow();
        self.fill_pane(cursor.as_deref());
        self.current = current;
        // The same old diff again says nothing new: a failed fetch of the
        // new head still stands (review of #347). `r` clears it.
        if old.is_none() || current {
            self.error = None;
        }
        self.map_viewed();
        self.asked.retain(|p| kept.contains(p));
        self.ahead.retain(|p| kept.contains(p));
        self.coloured.retain(|p| kept.contains(p));
        if kept.is_empty() {
            self.colour_error = None;
        }
        let at = keep.and_then(|p| self.files().iter().position(|f| f.path == p));
        let line = at.zip(line_on_top).and_then(|(i, (old, new))| {
            let d = self.diff.as_ref()?;
            let start = *d.file_rows.get(i)?;
            let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
            (start..end)
                .find(|&r| matches!(&d.rows[r], Row::Line(l) if l.old == old && l.new == new))
        });
        // `O` before any scroll starts the new order at its first file.
        let line = line.filter(|_| !(reordered && at_start));
        let at = at.filter(|_| !(reordered && at_start));
        self.top.set(
            filtered_top
                .or_else(|| line.and_then(|r| self.place_of_row(r)))
                .or_else(|| at.and_then(|i| self.file_place(i)))
                .unwrap_or(0)
                .min(self.max_top()),
        );
        self.go_to_goal();
        self.try_resume();
    }

    /// Where each review thread of `diff` shows: after the row of its line
    /// (on its side), or under its file's header when the line is not in
    /// the diff (outdated, NEX-205). Also the count per file and per tree
    /// row. A thread on a file the diff does not hold shows nowhere here.
    fn mark_rows(&mut self, diff: &DiffRows) {
        self.threads.clear();
        self.after_row.clear();
        self.file_threads = vec![0; diff.file_rows.len()];
        self.on_lines = vec![Vec::new(); diff.file_rows.len()];
        self.off_lines = vec![Vec::new(); diff.file_rows.len()];
        // In commit steps a thread shows in its own commit only, on its
        // original line (NEX-258, founder 2026-11-02).
        let commit = self.shown_commit().map(|s| s.oid.clone());
        // The change since my review (NEX-299): its new side is the PR's
        // head, its old side another commit than the PR's base.
        let narrowed = self.narrowed();
        // Where `/` finds each thread (NEX-296).
        let mut places = vec![None; self.list.len()];
        for (k, th) in self.list.iter().enumerate() {
            if let Some(oid) = &commit
                && self
                    .thread_commits
                    .get(&th.node_id)
                    .and_then(Option::as_deref)
                    != Some(oid)
            {
                continue;
            }
            let Some(i) = diff.files().iter().position(|f| f.path == th.path) else {
                continue;
            };
            let start = diff.file_rows[i];
            let end = diff
                .file_rows
                .get(i + 1)
                .copied()
                .unwrap_or(diff.rows.len());
            let right = th.diff_side.as_deref() != Some("LEFT");
            // A left-side thread's line is in the PR's base, not in this
            // commit's parent (review of #370) or the commit of my review
            // (NEX-299): it shows in the whole PR only. The header counts
            // it as not here.
            if (commit.is_some() || narrowed) && !right {
                continue;
            }
            self.file_threads[i] += 1;
            let line = if commit.is_some() {
                th.original_line
            } else {
                th.line
            };
            let row = line.and_then(|n| {
                (start..end).find(|&r| match &diff.rows[r] {
                    // In a patch of patches, a line the patch removes
                    // carries its base line as `new` (review of #421).
                    Row::Line(l)
                        if matches!(
                            l.inner,
                            Some(Inner::Removed | Inner::Hunk | Inner::NoNewline)
                        ) =>
                    {
                        false
                    }
                    Row::Line(l) => {
                        let at = if right { l.new } else { l.old };
                        at.is_some_and(|a| u64::from(a) == n)
                    }
                    _ => false,
                })
            });
            match row {
                Some(r) => {
                    self.threads.insert(r);
                    self.after_row.entry(r).or_default().push(k);
                    self.on_lines[i].push(k);
                }
                None => self.off_lines[i].push(k),
            }
            places[k] = Some((i, row));
        }
        self.thread_places = places;
        self.search_threads = None;
        // A folder counts the threads of every file in it.
        self.tree_threads = vec![0; diff.tree.len()];
        let mut open: Vec<(usize, usize)> = Vec::new();
        for (k, t) in diff.tree.iter().enumerate() {
            while open.last().is_some_and(|(_, end)| *end <= k) {
                open.pop();
            }
            match &t.node {
                TreeNode::Folder { end, .. } => open.push((k, *end)),
                TreeNode::Generated { .. } => {}
                TreeNode::File { index, .. } => {
                    let n = self.file_threads.get(*index).copied().unwrap_or(0);
                    self.tree_threads[k] = n;
                    for (f, _) in &open {
                        self.tree_threads[*f] += n;
                    }
                }
            }
        }
        self.reshow();
    }

    /// Each file's Viewed mark, when the marks are for this diff's head:
    /// GitHub's marks are for the files at the head it read.
    fn map_viewed(&mut self) {
        let mut marks = vec![None; self.files().len()];
        // A commit's files have no Viewed marks: the last commit has the
        // PR's head oid, yet Viewed is the PR's (review of #370).
        if let (Some(d), Some(v)) = (&self.diff, &self.viewed)
            && self.shown_commit().is_none()
            && v.head_oid == d.diff.head_oid
        {
            let by_path: HashMap<&str, Viewed> =
                v.files.iter().map(|(p, s)| (p.as_str(), *s)).collect();
            for (slot, f) in marks.iter_mut().zip(d.files()) {
                *slot = by_path.get(f.path.as_str()).copied();
            }
        }
        self.file_viewed = marks;
    }

    /// The marks are for this diff's head.
    fn viewed_known(&self) -> bool {
        if self.shown_commit().is_some() {
            return false;
        }
        match (&self.diff, &self.viewed) {
            (Some(d), Some(v)) => v.head_oid == d.diff.head_oid,
            _ => false,
        }
    }

    /// What GitHub's marks for this diff's head say (#977). `None`: no
    /// marks for it.
    fn marks_said(&self) -> Option<MarksSaid> {
        if !self.viewed_known() {
            return None;
        }
        let (d, v) = (self.diff.as_ref()?, self.viewed.as_ref()?);
        let behind = d.diff.fetched_at_ms.saturating_sub(v.fetched_at_ms);
        let old = self.viewed_error.is_some() || behind > super::pr_list::STALE_AFTER_MS;
        let marks = &self.file_viewed;
        Some(MarksSaid {
            viewed: (marks.iter())
                .filter(|m| **m == Some(Viewed::Viewed))
                .count(),
            files: marks.len(),
            not_known: marks.iter().filter(|m| m.is_none()).count(),
            whole: v.complete,
            old_at: old.then_some(v.fetched_at_ms),
        })
    }

    /// The marks `V` set and did not send yet (NEX-297): for the PR's diff
    /// at the head the user read.
    fn marks_here(&self) -> Option<Ref<'_, BTreeMap<String, bool>>> {
        if self.versions.is_some() || self.shown_commit().is_some() {
            return None;
        }
        let head = &self.diff.as_ref()?.diff.head_oid;
        Ref::filter_map(self.waiting.borrow(), |w| {
            let w = w.get(self.id()).filter(|w| w.head_oid == *head)?;
            Some(&w.marks)
        })
        .ok()
    }

    /// The mark that waits on file `i`.
    fn waits_for(&self, i: usize) -> Option<bool> {
        self.marks_here()?.get(&self.files().get(i)?.path).copied()
    }

    /// File `i`'s mark with the one that waits.
    fn viewed_or_waits(&self, i: usize) -> Option<Viewed> {
        match self.waits_for(i) {
            Some(true) => Some(Viewed::Viewed),
            Some(false) => Some(Viewed::Unviewed),
            None => self.file_viewed.get(i).copied().flatten(),
        }
    }

    /// `1 to send`, for the header and the pane (NEX-297).
    fn to_send(&self) -> Option<String> {
        let n = self.marks_here()?.len();
        (n > 0).then(|| format!("{n} to send"))
    }

    /// `V` (NEX-297): mark the file on top Viewed, here, and go to the next
    /// file not viewed. On a file that waits, the mark is taken back; on
    /// one viewed on GitHub, `V` takes that mark off. All are sent when
    /// the diff leaves, after one question.
    fn mark_file(&mut self) {
        let (Some(i), Some(d)) = (self.file_here(), self.diff.clone()) else {
            return self.note("no file on screen");
        };
        let head = &d.diff.head_oid;
        let path = self.files()[i].path.clone();
        let Some(node_id) = self.node_id.clone() else {
            return;
        };
        // The change since my review can hold a file that is not the PR's.
        if !self.markable(i) {
            return self.note("not a file of this PR as GitHub lists it: no Viewed mark");
        }
        if self
            .waiting
            .borrow()
            .get(self.id())
            .is_some_and(|w| w.sending)
        {
            return self.note("the marks of this PR are on their way: wait for the answer");
        }
        let viewed = self.file_viewed.get(i).copied().flatten() == Some(Viewed::Viewed);
        let taken_back = {
            let mut waiting = self.waiting.borrow_mut();
            let w = waiting
                .entry(self.pr.id.clone())
                .or_insert_with(|| Waiting {
                    pr_ref: self.pr.pr_ref.clone(),
                    node_id,
                    head_oid: head.clone(),
                    marks: BTreeMap::new(),
                    sending: false,
                });
            // Marks for another head are not for these files.
            if w.head_oid != *head {
                w.head_oid.clone_from(head);
                w.marks.clear();
            }
            let taken_back = w.marks.remove(&path).is_some();
            if !taken_back {
                w.marks.insert(path, !viewed);
            }
            if w.marks.is_empty() {
                waiting.remove(&self.pr.id);
            }
            taken_back
        };
        if taken_back {
            return self.note("mark taken back");
        }
        if viewed {
            return self.note("mark taken off here · sent on leave");
        }
        let n = self.files().len();
        let next = (1..n)
            .map(|k| (i + k) % n)
            .filter(|&j| self.markable(j) && self.viewed_or_waits(j) != Some(Viewed::Viewed))
            .find_map(|j| self.file_place(j));
        match next {
            Some(at) => {
                self.top.set(at);
                self.note("marked here · sent on leave");
            }
            None => self.note("marked here · sent on leave · no other file to view"),
        }
    }

    /// Only the file on top keeps `V` from acting.
    fn mark_hidden_here(&self) -> bool {
        self.narrowed()
            && !self.read_only
            && self.node_id.is_some()
            && self.current
            && self
                .file_at(self.top.get())
                .is_some_and(|i| !self.markable(i))
    }

    /// `V` can mark file `i`. The change since my review (`i`) also lists
    /// files the PR does not have (a revert, the base's): there, only one
    /// GitHub listed for this head.
    fn markable(&self, i: usize) -> bool {
        !self.narrowed() || self.file_viewed.get(i).copied().flatten().is_some()
    }

    /// The PR's diff is of `head` now: marks for another head are not for
    /// the files the user reads (NEX-297).
    fn drop_old_marks(&mut self, head: &str) {
        let old = self
            .waiting
            .borrow()
            .get(self.id())
            .filter(|w| w.head_oid != head)
            .map(|w| w.marks.len());
        if let Some(n) = old {
            self.waiting.borrow_mut().remove(self.id());
            let marks = super::status::count(n as u64, "Viewed mark", "Viewed marks");
            self.said = Some((
                format!("the PR has new commits: {marks} not sent dropped"),
                true,
            ));
        }
    }

    fn files(&self) -> &[FileDiff] {
        self.diff.as_ref().map_or(&[], |d| d.files())
    }

    /// The rows shown now: generated files open or folded (NEX-156).
    fn layout(&self) -> &Rows {
        match &self.diff {
            None => &NO_ROWS,
            Some(d) if self.open_generated => &d.open,
            Some(d) => &d.folded,
        }
    }

    /// The rows on screen (NEX-205): built again after a change, and when
    /// the width changes (lines and thread text wrap, NEX-177). The line on
    /// top stays on top: `top` follows it into the new rows.
    fn shown(&self) -> Ref<'_, Shown> {
        let cols = self.cols.get();
        let stale = self.dirty.get()
            || self
                .shown_cache
                .borrow()
                .as_ref()
                .is_none_or(|s| s.cols != cols || s.split != self.splits(cols));
        if stale {
            let anchor = self
                .shown_cache
                .borrow()
                .as_ref()
                .and_then(|s| s.items.get(self.top.get()).copied());
            // The thread on top keeps its text under its row (#657).
            let on_top = match anchor {
                Some(Item::Thread(k) | Item::Text(k, _)) => Some(k),
                _ => None,
            };
            let built = self.build_shown(cols, on_top);
            // A line `_` just folded keeps its place at its hunk's head.
            // When `/` ends (NEX-296), its row of folded files goes to the
            // end, and a head an open gap replaces to the gap's first line.
            let place = |a: Item| {
                place_of(&built.items, a).or_else(|| {
                    let r = match a {
                        Item::Row(r) | Item::Wrap(r, _) | Item::Moved(r) => r,
                        Item::Pair(l, r, _) => l.or(r)?,
                        Item::NoMatch(..) => return built.items.len().checked_sub(1),
                        _ => return None,
                    };
                    if matches!(self.row_at(r), Some(Row::Hunk(_))) {
                        let g = self.hunk_gap.get(&r).copied();
                        return built
                            .items
                            .iter()
                            .position(|it| matches!(*it, Item::Ctx(h, _, 0) if Some(h) == g))
                            .or_else(|| place_of(&built.items, Item::Row(r + 1)));
                    }
                    place_of(&built.items, Item::Row(self.folded_head(r)?))
                })
            };
            if let Some(at) = anchor.and_then(place) {
                self.top.set(at);
            }
            self.top
                .set(self.top.get().min(built.items.len().saturating_sub(1)));
            self.shown_cache.replace(Some(built));
            self.dirty.set(false);
            // The places on screen mean other rows now: rows count toward
            // their seen marks from this frame on (NEX-295).
            self.windows.borrow_mut().clear();
        }
        Ref::map(self.shown_cache.borrow(), |s| {
            s.as_ref().expect("the rows on screen were just built")
        })
    }

    /// Something the rows on screen depend on changed.
    fn reshow(&self) {
        self.dirty.set(true);
    }

    /// The lines show side by side at `cols` columns (NEX-177). The
    /// rails' columns count: they do not switch the view (NEX-258,
    /// NEX-295).
    fn splits(&self, cols: usize) -> bool {
        match self.mode {
            Mode::Auto => self.wide(cols),
            Mode::Unified => false,
            Mode::Split => true,
        }
    }

    /// `Mode::Auto` shows the lines side by side at `cols` columns.
    fn wide(&self, cols: usize) -> bool {
        cols + usize::from(self.rail_on.get()) + HUNK_RAIL >= SPLIT_FROM
    }

    /// The layout after this one. The first press changes what is on
    /// screen, the second one changes it back, and the third one goes by
    /// width again.
    fn next_mode(&self) -> Mode {
        let (by_width, other) = match self.wide(self.cols.get()) {
            true => (Mode::Split, Mode::Unified),
            false => (Mode::Unified, Mode::Split),
        };
        match self.mode {
            Mode::Auto => other,
            mode if mode == other => by_width,
            _ => Mode::Auto,
        }
    }

    /// The layout's rows, each thread's row after the row of its line, and
    /// an unfolded thread's text after its row. A thread whose line is not
    /// in the diff shows under its file's header; the threads of a folded
    /// generated file under its fold, so no thread is ever hidden.
    ///
    /// NEX-177: a wrapped line adds a row per piece. Split, a hunk's
    /// removed and added lines pair up side by side, and a context line is
    /// on both sides; a file that only adds or only removes stays unified.
    ///
    /// #657: thread text wraps while this frame's share lasts, and the
    /// text of thread `on_top` always; the other threads wait. #744: the
    /// text of a thread near the screen shows as far as it wrapped.
    fn build_shown(&self, cols: usize, on_top: Option<usize>) -> Shown {
        let split = self.splits(cols);
        let mut s = Shown {
            cols,
            split,
            ..Shown::default()
        };
        let Some(d) = self.diff.as_ref() else {
            return s;
        };
        let num_w = self.number_width(d);
        s.num_w = num_w;
        s.file_hidden.clone_from(&d.hidden_chars);
        let room = cols.saturating_sub(text_indent(num_w) + 2);
        s.room = room;
        let unified_room = cols.saturating_sub(text_indent(num_w));
        let (left, right) = side_width(cols);
        let (left_room, right_room) = (
            left.saturating_sub(side_indent(num_w)),
            right.saturating_sub(side_indent(num_w)),
        );
        // Files that have both removed and added lines show split.
        let both: Vec<bool> = if split {
            (0..d.file_rows.len())
                .map(|i| {
                    let start = d.file_rows[i];
                    let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
                    let kinds = d.rows[start..end].iter().filter_map(|r| match r {
                        Row::Line(l) => Some(l.kind),
                        _ => None,
                    });
                    let (mut minus, mut plus) = (false, false);
                    for k in kinds {
                        minus |= k == LineKind::Removed;
                        plus |= k == LineKind::Added;
                    }
                    minus && plus
                })
                .collect()
        } else {
            Vec::new()
        };
        s.split_files.clone_from(&both);
        let line = |r: usize| match &d.rows[r] {
            Row::Line(l) => Some(l),
            _ => None,
        };
        let starts = RefCell::new(HashMap::new());
        let measure = |at: At, text: &str, width: usize| {
            if !self.wrap {
                return 1;
            }
            match Pieces::of(text, width) {
                Pieces::Rows(n) => n,
                Pieces::Measured(found) => {
                    let n = found.len().min(WRAP_ROWS);
                    starts.borrow_mut().insert((at, width), found);
                    n
                }
            }
        };
        // A move's head is before its first line, on each side.
        let moved_head = |s: &mut Shown, r: usize| {
            if line(r).is_some_and(|l| {
                let m = l.moved.and_then(|k| d.moves.list.get(k));
                m.is_some_and(|m| r == m.old.row || r == m.new.row)
            }) {
                s.items.push(Item::Moved(r));
            }
        };
        let count = |r: Option<usize>, width: usize| match r.and_then(|r| line(r).map(|l| (r, l))) {
            Some((r, l)) => measure(At::Row(r), &l.text, width),
            None => 1,
        };
        // The lines of gap `g` that show (NEX-206), in order, each with
        // its pieces; then, for the tail, its own row.
        let gap_lines = |s: &mut Shown, g: usize| {
            let gap = &self.gaps[g];
            let Some(text) = self.text_of(gap.file) else {
                return;
            };
            let paired = s.split_files.get(gap.file).copied().unwrap_or(false);
            for n in self.shown_lines(g) {
                let Some(l) = text.lines.get(n as usize - 1) else {
                    break;
                };
                if let Some(c) = s.file_hidden.get_mut(gap.file) {
                    *c += text.hidden_chars.get(n as usize - 1).copied().unwrap_or(0);
                }
                let at = At::Ctx(gap.file, n);
                let pieces = if paired {
                    measure(at, l, left_room).max(measure(at, l, right_room))
                } else {
                    measure(at, l, unified_room)
                };
                s.items.extend((0..pieces).map(|p| Item::Ctx(g, n, p)));
            }
            if gap.hunk.is_none() && self.hidden(g).is_some_and(|n| n > 0) {
                s.items.push(Item::Tail(g));
            }
        };
        let tail = |s: &mut Shown, file: Option<usize>| {
            if let Some(&g) = file.and_then(|i| self.tails.get(&i)) {
                gap_lines(s, g);
            }
        };
        let mut file = None;
        let mut hunks_shown = false;
        // `/` (NEX-296): files with no match fold into one last row, and
        // hunks with no match fold to their heads.
        let found = self.found();
        let (mut hidden_file, mut last_folded) = (false, false);
        let (mut no_match, mut no_lines) = (0usize, 0usize);
        let none: &[usize] = &[];
        // A run of removed lines, then of added ones, waiting for its pair.
        let (mut minus, mut plus): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        let threads = |s: &mut Shown, after: &[usize]| {
            for &k in after {
                s.items.push(Item::Thread(k));
                s.threads += 1;
                s.open += usize::from(!self.list[k].is_resolved);
                let th = &self.list[k];
                if self.unfolded.contains(&th.node_id) {
                    // #657: past this frame's share of text, a thread
                    // waits for its lines (`wrap_near`).
                    let (text, _) = self.lines_of(k, room, on_top == Some(k));
                    if text.as_ref().is_none_or(|t| !t.whole) {
                        s.waiting.push(k);
                    }
                    let Some(text) = text else {
                        continue;
                    };
                    s.items.extend((0..text.rows()).map(|j| Item::Text(k, j)));
                    s.texts.insert(k, text);
                }
            }
        };
        let after = |r: usize| self.after_row.get(&r).map_or(none, Vec::as_slice);
        let flush = |s: &mut Shown, minus: &mut Vec<usize>, plus: &mut Vec<usize>| {
            for k in 0..minus.len().max(plus.len()) {
                let (l, r) = (minus.get(k).copied(), plus.get(k).copied());
                let n = count(l, left_room).max(count(r, right_room));
                for side in [l, r].into_iter().flatten() {
                    moved_head(s, side);
                }
                s.items.extend((0..n).map(|p| Item::Pair(l, r, p)));
                for side in [l, r].into_iter().flatten() {
                    threads(s, after(side));
                }
            }
            minus.clear();
            plus.clear();
        };
        // A hunk whose changes only touch whitespace folds to its head
        // while `_` hides them (NEX-258): its lines are skipped.
        let mut skipping = false;
        for &r in &self.layout().rows {
            if skipping {
                if line(r).is_some() {
                    continue;
                }
                skipping = false;
            }
            if let Some(f) = found {
                if let Row::File(i) = d.rows[r] {
                    hidden_file = self.search_folds_file(i);
                    if hidden_file {
                        flush(&mut s, &mut minus, &mut plus);
                        tail(&mut s, file.filter(|_| hunks_shown && !last_folded));
                        (hunks_shown, last_folded) = (false, false);
                        file = Some(i);
                        s.files.push(s.items.len());
                        // Nothing was read in a file with no lines: that
                        // it has no match is not known.
                        if f.has_lines(i) {
                            no_match += 1;
                        } else {
                            no_lines += 1;
                        }
                        continue;
                    }
                } else if hidden_file {
                    continue;
                }
            }
            let paired =
                split && file.is_some_and(|i: usize| both.get(i).copied().unwrap_or(false));
            if paired && let Some(l) = line(r) {
                match l.kind {
                    LineKind::Removed if plus.is_empty() => minus.push(r),
                    LineKind::Removed => {
                        flush(&mut s, &mut minus, &mut plus);
                        minus.push(r);
                    }
                    LineKind::Added => plus.push(r),
                    LineKind::Context => {
                        flush(&mut s, &mut minus, &mut plus);
                        let n = count(Some(r), left_room).max(count(Some(r), right_room));
                        s.items
                            .extend((0..n).map(|p| Item::Pair(Some(r), Some(r), p)));
                        threads(&mut s, after(r));
                    }
                    LineKind::NoNewline => {
                        flush(&mut s, &mut minus, &mut plus);
                        s.items.push(Item::Row(r));
                    }
                }
                continue;
            }
            flush(&mut s, &mut minus, &mut plus);
            // A hunk with no match shows its head, without the lines around
            // it, and the threads on its lines: no thread is ever hidden.
            if let Some(f) = found
                && matches!(d.rows[r], Row::Hunk(_))
            {
                last_folded = !f.has_hunk(r);
                if last_folded {
                    s.hunks.push(s.items.len());
                    hunks_shown = true;
                    s.items.push(Item::Row(r));
                    for x in (r + 1..d.rows.len()).take_while(|x| line(*x).is_some()) {
                        threads(&mut s, after(x));
                    }
                    skipping = true;
                    continue;
                }
            }
            let after = match &d.rows[r] {
                Row::File(i) => {
                    // The previous file's last lines, before this header.
                    tail(&mut s, file.filter(|_| hunks_shown && !last_folded));
                    (hunks_shown, last_folded) = (false, false);
                    s.files.push(s.items.len());
                    file = Some(*i);
                    self.off_lines.get(*i).map_or(none, Vec::as_slice)
                }
                Row::Hunk(_) => {
                    s.hunks.push(s.items.len());
                    hunks_shown = true;
                    none
                }
                Row::Folded => file
                    .and_then(|i| self.on_lines.get(i))
                    .map_or(none, Vec::as_slice),
                _ => after(r),
            };
            let folding = self.hide_space
                && matches!(d.rows[r], Row::Hunk(_))
                && d.space_hunks.binary_search(&r).is_ok();
            // A gap whose lines all show needs no row: the lines go on
            // into the hunk (NEX-206). A folded hunk keeps its head.
            let open = self.hunk_gap.get(&r).is_some_and(|&g| {
                self.gap_len(g).is_some_and(|n| n > 0) && self.hidden(g) == Some(0)
            });
            // An open gap's lines lead into a folded hunk's head (review
            // of #369): they are the lines above it.
            if open
                && folding
                && let Some(&g) = self.hunk_gap.get(&r)
            {
                gap_lines(&mut s, g);
            }
            if !open || folding {
                moved_head(&mut s, r);
                s.items.push(Item::Row(r));
            }
            if line(r).is_some() {
                let n = count(Some(r), unified_room);
                s.items.extend((1..n).map(|p| Item::Wrap(r, p)));
            }
            threads(&mut s, after);
            // The threads on a folded hunk's lines show under its head: no
            // thread is ever hidden.
            if folding {
                for x in (r + 1..d.rows.len()).take_while(|x| line(*x).is_some()) {
                    threads(&mut s, self.after_row.get(&x).map_or(none, Vec::as_slice));
                }
                skipping = true;
            }
            // The unchanged lines just above the hunk (NEX-206).
            if let Some(&g) = self.hunk_gap.get(&r).filter(|_| !(open && folding)) {
                gap_lines(&mut s, g);
            }
        }
        flush(&mut s, &mut minus, &mut plus);
        tail(&mut s, file.filter(|_| hunks_shown && !last_folded));
        if no_match + no_lines > 0 {
            s.no_match = Some(s.items.len());
            s.items.push(Item::NoMatch(no_match, no_lines));
        }
        s.gaps = s
            .items
            .iter()
            .filter(|it| match **it {
                Item::Row(_) => self.gap_at(**it).is_some(),
                Item::Tail(_) => true,
                _ => false,
            })
            .count();
        s.starts = starts.into_inner();
        s.marks = marks(&s.items, d, self.versions.is_none());
        s
    }

    /// Thread `k`'s lines at `room` cells (#657, #744): the kept ones, and
    /// more comments while this frame's share of text lasts. A thread near
    /// the screen (`must`) takes them from its own share, and at least one
    /// comment when none of its text shows yet; its lines then show while
    /// the rest wraps. The others show their lines only when all wrapped.
    /// A comment counts 64 bytes more than its text, for the lines it has
    /// with no text. Gives the lines that show, and whether more wrapped.
    fn lines_of(&self, k: usize, room: usize, must: bool) -> (Option<Lines>, bool) {
        let th = &self.list[k];
        let mut wrapped = self.wrapped.borrow_mut();
        if !wrapped.get(&th.node_id).is_some_and(|w| w.room == room) {
            let w = Wrapped {
                room,
                ..Wrapped::default()
            };
            wrapped.insert(th.node_id.clone(), w);
        }
        let w = wrapped
            .get_mut(&th.node_id)
            .expect("the thread's lines were just put in");
        let left = if must {
            &self.near_left
        } else {
            &self.wrap_left
        };
        let (start, steps) = (w.next, steps(th));
        let mut more = Vec::new();
        while w.next < steps && (left.get() > 0 || (must && !w.shows && w.next == start)) {
            let bytes = text_step(th, w.next, &self.code, room, &mut more);
            left.set(left.get().saturating_sub(bytes));
            w.next += 1;
        }
        if !more.is_empty() {
            w.lines.ends.push(w.lines.len() + more.len());
            w.lines.pieces.push(more.into());
        }
        w.lines.whole = w.next == steps;
        w.shows |= must;
        let shown = (w.lines.whole || w.shows).then(|| w.lines.clone());
        (shown, w.next > start)
    }

    /// #657: the text of every thread wraps in one frame only while it is
    /// little (`WRAP_SHARE`). Past that, the threads near the screen wrap
    /// at once: those on it, on the page under it and on the page over
    /// it, so a scroll or a page moves over true rows. The others wait
    /// with their row alone; each frame wraps its share of them, and they
    /// show when all have their lines. #744: a thread near the screen
    /// with more text than `NEAR_SHARE` wraps it over frames, and shows
    /// what wrapped.
    ///
    /// Text that comes in moves no row on the screen that it is not
    /// under. `keep` names the row that stays where it is; with none, or
    /// when it is not on screen, the first row from the top that is not a
    /// waiting thread's: that thread's text is above the row after it.
    /// The text of a thread that shows in part comes under its last row.
    fn wrap_near(&self, keep: Option<Item>) {
        let page = self.page.get().max(1);
        let (kept, changed) = {
            let s = self.shown();
            if s.waiting.is_empty() {
                return;
            }
            let n = s.items.len();
            let top = self.top.get().min(n.saturating_sub(1));
            let unfolded = |k: usize| self.unfolded.contains(&self.list[k].node_id);
            // A thread with no text on screen.
            let waits = |p: usize| match s.items[p] {
                Item::Thread(k) if !s.texts.contains_key(&k) => unfolded(k).then_some(k),
                _ => None,
            };
            // A thread whose text is not all on screen (#744).
            let short = |p: usize| match s.items[p] {
                Item::Thread(k) if s.texts.get(&k).is_none_or(|t| !t.whole) => {
                    unfolded(k).then_some(k)
                }
                _ => None,
            };
            let screen = top..(top + page + 1).min(n);
            let kept = keep
                .and_then(|a| screen.clone().find(|&p| s.items[p] == a))
                .or_else(|| screen.clone().find(|&p| waits(p).is_none()));
            let from = kept.unwrap_or(top);
            let mut near = false;
            // The rows the thread at `p` takes more than on screen now.
            let mut lines = |p: usize| match short(p) {
                Some(k) => {
                    let had = s.texts.get(&k).map_or(0, Lines::rows);
                    let now = self.lines_of(k, s.room, true).0.map_or(0, |t| t.rows());
                    near |= now != had;
                    now.saturating_sub(had)
                }
                None => 0,
            };
            // From the row that stays: the rest of the screen and a page.
            let (mut rows, mut p) = (from - top, from);
            while p < n && rows < 2 * page + 2 {
                rows += 1 + lines(p);
                p += 1;
            }
            // Over it: the rows up to the top, and a page.
            let (mut rows, mut p) = (0, from);
            while p > 0 && rows < page + (from - top) {
                p -= 1;
                rows += 1 + lines(p);
            }
            // The others, while this frame's share lasts.
            let left = s
                .waiting
                .iter()
                .filter(|&&k| !self.lines_of(k, s.room, false).0.is_some_and(|t| t.whole))
                .count();
            (kept.map(|p| (p - top, s.items[p])), near || left == 0)
        };
        if !changed {
            return;
        }
        self.reshow();
        let at = kept.and_then(|(row, a)| {
            let s = self.shown();
            let p = s.items.iter().position(|it| *it == a)?;
            Some(p.saturating_sub(row).min(s.items.len().saturating_sub(1)))
        });
        if let Some(at) = at {
            self.top.set(at);
        }
    }

    /// Line numbers as wide as the largest shown: the diff's, or a line
    /// of a file's text past them (NEX-206), on either side.
    fn number_width(&self, d: &DiffRows) -> usize {
        let most = self
            .gaps
            .iter()
            .filter(|g| self.hidden_or_shown(g))
            .filter_map(|g| {
                let len = self.text_of(g.file)?.lines.len() as i64;
                Some(len + g.offset.max(0))
            })
            .max()
            .unwrap_or(0);
        d.number_width.max(most.max(1).to_string().len())
    }

    /// Gap `g` shows some of its lines.
    fn hidden_or_shown(&self, g: &Gap) -> bool {
        // The lines opened are the PR diff's gaps (NEX-299).
        if self.narrowed() {
            return false;
        }
        let path = self.files().get(g.file).map(|f| f.path.as_str());
        path.is_some_and(|p| {
            self.whole.contains(p) || self.opened.contains_key(&(p.to_owned(), g.k))
        })
    }

    /// The text of file `i`, when it was read.
    fn text_of(&self, i: usize) -> Option<&Arc<FileText>> {
        // No lines around the change since my review (NEX-299).
        if self.narrowed() {
            return None;
        }
        self.texts.get(&self.files().get(i)?.path)
    }

    /// The last line of gap `g`: the tail's is the file's last, known only
    /// with its text.
    fn gap_end(&self, g: usize) -> Option<u32> {
        let gap = &self.gaps[g];
        gap.to.or_else(|| {
            let len = self.text_of(gap.file)?.lines.len();
            Some(u32::try_from(len).unwrap_or(u32::MAX))
        })
    }

    /// Lines gap `g` has: `None` while the tail's end is not known.
    fn gap_len(&self, g: usize) -> Option<u32> {
        let end = self.gap_end(g)?;
        Some((end + 1).saturating_sub(self.gaps[g].from))
    }

    /// Lines gap `g` shows: as many as were opened, or all of them when
    /// its file shows whole; none until the file's text is read.
    fn opened_in(&self, g: usize) -> u32 {
        let gap = &self.gaps[g];
        let (Some(len), Some(f)) = (self.gap_len(g), self.files().get(gap.file)) else {
            return 0;
        };
        if self.text_of(gap.file).is_none() {
            return 0;
        }
        if self.whole.contains(&f.path) {
            return len;
        }
        self.opened
            .get(&(f.path.clone(), gap.k))
            .copied()
            .unwrap_or(0)
            .min(len)
    }

    /// Lines of gap `g` still hidden; `None` when not known.
    fn hidden(&self, g: usize) -> Option<u32> {
        Some(self.gap_len(g)? - self.opened_in(g))
    }

    /// The lines gap `g` shows, by new line number: next to the hunk below
    /// it, or for the tail, next to the hunk above it.
    fn shown_lines(&self, g: usize) -> std::ops::Range<u32> {
        let gap = &self.gaps[g];
        let n = self.opened_in(g);
        match (gap.hunk, self.gap_end(g)) {
            (_, None) => 0..0,
            (Some(_), Some(end)) => end + 1 - n..end + 1,
            (None, Some(_)) => gap.from..gap.from + n,
        }
    }

    /// The row at place `at` of the rows on screen; `None` for a thread.
    fn row(&self, at: usize) -> Option<&Row> {
        let d = self.diff.as_ref()?;
        match self.shown().items.get(at).copied() {
            Some(Item::Row(r) | Item::Wrap(r, _) | Item::Moved(r)) => d.rows.get(r),
            Some(Item::Pair(l, r, _)) => l.or(r).and_then(|r| d.rows.get(r)),
            _ => None,
        }
    }

    /// The file whose rows include place `at`. Files `/` folds share the
    /// place of the next file shown (NEX-296): the last of them is that
    /// file. The row of folded files is in none.
    fn file_at(&self, at: usize) -> Option<usize> {
        let s = self.shown();
        if s.no_match.is_some_and(|p| at >= p) {
            return None;
        }
        s.files.partition_point(|&f| f <= at).checked_sub(1)
    }

    /// The file a key acts on (#664): the one on top; above the first
    /// file, the first whose header is on screen.
    fn file_here(&self) -> Option<usize> {
        let top = self.top.get();
        self.file_at(top).or_else(|| {
            let s = self.shown();
            let end = top + self.page.get();
            let seen = |i: &usize| s.files[*i] > top && s.files[*i] <= end;
            (0..s.files.len()).find(|i| seen(i) && !self.search_folds_file(*i))
        })
    }

    /// Where `/` matched in the rows on screen (NEX-296): the last answer
    /// while the filter is on, when it is for these rows. While a newer
    /// query is searched it stays; another diff has other rows, so none.
    fn found(&self) -> Option<&Found> {
        self.search.as_ref().filter(|q| !q.applied().is_empty())?;
        let (asked, found) = self.found.as_ref()?;
        let d = self.diff.as_ref()?;
        Arc::ptr_eq(&asked.rows, d).then_some(&**found)
    }

    /// The place of file `i`'s header on screen; `None` for a file `/`
    /// folds (NEX-296).
    fn file_place(&self, i: usize) -> Option<usize> {
        if self.search_folds_file(i) {
            return None;
        }
        self.shown().files.get(i).copied()
    }

    /// `/` folds file `i` into the last row (NEX-296): it has no match,
    /// and no thread that would go with it.
    fn search_folds_file(&self, i: usize) -> bool {
        self.found().is_some_and(|f| f.in_file(i).is_none())
            && self.file_threads.get(i).is_none_or(|n| *n == 0)
    }

    /// The commit shown in commit steps (NEX-258).
    fn shown_commit(&self) -> Option<&gic_core::xray::commit_diff::Step> {
        let c = self.commit.as_ref()?;
        c.steps.get(c.at?)
    }

    /// `C`: one commit at a time (NEX-258), from the chosen thread's
    /// commit, else the first that is not a merge. The PR's diff shows
    /// until the commit comes.
    fn enter_commits(&mut self) -> Action {
        let oid = self
            .chosen
            .as_ref()
            .and_then(|t| self.thread_commits.get(t).cloned().flatten());
        // The PR's seen hunks from the start: a save before the first
        // commit comes keeps them (review of #370).
        self.commit = Some(Commits {
            reading: true,
            pr_hunks: self.hunk_ids.clone(),
            asked: oid.clone(),
            ..Commits::default()
        });
        Action::Send(Command::CommitDiff {
            id: self.id().clone(),
            oid,
        })
    }

    /// `(` `)`: the previous or next commit that is not a merge.
    fn step_commit(&mut self, next: bool) -> Action {
        let Some(c) = self.commit.as_mut() else {
            return Action::Consumed;
        };
        let Some(at) = c.at else {
            return Action::Consumed;
        };
        let mut k = at;
        let target = loop {
            k = match (next, k) {
                (true, k) if k + 1 < c.steps.len() => k + 1,
                (false, k) if k > 0 => k - 1,
                _ => break None,
            };
            if !c.steps[k].merge {
                break Some(k);
            }
        };
        let Some(k) = target else {
            self.note(if next {
                "the last commit"
            } else {
                "the first commit"
            });
            return Action::Consumed;
        };
        c.reading = true;
        let oid = c.steps[k].oid.clone();
        c.asked = Some(oid.clone());
        Action::Send(Command::CommitDiff {
            id: self.id().clone(),
            oid: Some(oid),
        })
    }

    /// `C` again, or Esc: the whole PR, at the same file.
    fn leave_commits(&mut self) {
        let Some(c) = self.commit.take() else {
            return;
        };
        if let Some((pr, current)) = c.pr {
            self.set_diff(pr, current);
        }
        self.note("the whole PR");
    }

    /// The rows show the change since my review (NEX-299), not the PR's.
    fn narrowed(&self) -> bool {
        self.since.as_ref().is_some_and(|s| s.how.is_some())
    }

    /// Where `i` starts, and the head there (NEX-299): the commit of my
    /// latest review, else the head of this diff I looked at before it
    /// opened.
    fn since_start(&self) -> Option<(Start, String)> {
        let review = self
            .pr
            .details
            .as_ref()
            .and_then(|d| d.my_review.clone())
            .flatten();
        if let Some(r) = review {
            return Some((Start::Review, r.commit_oid));
        }
        let l = self.looked_before.as_ref()?.as_ref()?;
        Some((Start::Looked { at_ms: l.at_ms }, l.head.clone()))
    }

    /// `i` (NEX-299): the change since my review, else since the head I
    /// looked at before this diff opened, up to the head of the PR's diff.
    /// Commit steps end first: one scope at a time. With nothing to
    /// narrow to, it says why.
    fn enter_since(&mut self) -> Action {
        if self.commit.is_some() {
            self.leave_commits();
        }
        let Some(to) = self.diff.as_ref().map(|d| d.diff.head_oid.clone()) else {
            self.note("the diff is not here yet");
            return Action::Consumed;
        };
        let Some((start, from)) = self.since_start() else {
            self.note(NO_START);
            return Action::Consumed;
        };
        if from == to {
            let short: String = to.chars().take(7).collect();
            self.note(&match start {
                Start::Review => format!("no change since your review: the head is still {short}"),
                Start::Looked { .. } => {
                    format!("no change since you looked: the head is still {short}")
                }
            });
            return Action::Consumed;
        }
        self.since = Some(Since {
            start,
            from: from.clone(),
            to: to.clone(),
            reading: true,
            how: None,
            pushes: None,
            not_known: None,
            pr: None,
            pr_hunks: self.hunk_ids.clone(),
        });
        Action::Send(Command::SinceDiff {
            id: self.id().clone(),
            from,
            to,
        })
    }

    /// `i` again, or Esc: the whole PR, at the same file.
    fn leave_since(&mut self) {
        let Some(s) = self.since.take() else {
            return;
        };
        if s.how.is_some()
            && let Some((pr, current)) = s.pr
        {
            self.set_diff(pr, current);
        }
        self.note("the whole PR");
    }

    /// The change since my review came (NEX-299): its rows replace the
    /// PR's, which wait for `i` or Esc; or the whole PR stays and the
    /// header says why the range is not known.
    fn take_since(&mut self, since: &gic_core::xray::since::Since) {
        use gic_core::xray::since::Shown;
        let (pr, current, hunks) = (self.diff.clone(), self.current, self.hunk_ids.clone());
        let Some(s) = self.since.as_mut() else {
            return;
        };
        s.reading = false;
        s.pushes = since.pushes;
        match &since.shown {
            Shown::NotKnown(why) => s.not_known = Some(*why),
            Shown::Rows { how, rows } => {
                if s.pr.is_none() {
                    s.pr = pr.map(|d| (d, current));
                    s.pr_hunks = hunks;
                }
                s.how = Some(*how);
                self.set_diff(Arc::clone(rows), true);
                self.top.set(0);
            }
        }
    }

    /// The place of diff row `r` on screen, if it shows.
    fn place_of_row(&self, r: usize) -> Option<usize> {
        place_of(&self.shown().items, Item::Row(r))
    }

    /// The head of the hunk that `_` folds and that holds diff row `r`
    /// (NEX-258, review of #369); `None` when `r` shows.
    fn folded_head(&self, r: usize) -> Option<usize> {
        let d = self.diff.as_ref().filter(|_| self.hide_space)?;
        let at = d.space_hunks.partition_point(|h| *h <= r).checked_sub(1)?;
        let head = d.space_hunks[at];
        // Only the hunk's own lines: they follow the head with no other
        // kind of row between.
        (head + 1..=r)
            .all(|x| matches!(d.rows.get(x), Some(Row::Line(_))))
            .then_some(head)
    }

    fn max_top(&self) -> usize {
        self.shown().items.len().saturating_sub(1)
    }

    fn has_generated(&self) -> bool {
        self.diff
            .as_ref()
            .is_some_and(|d| d.generated.contains(&true))
    }

    fn note(&mut self, text: &str) {
        self.said = Some((text.to_owned(), false));
    }

    /// After a frame (NEX-295, D8): rows `from..from + len` were on
    /// screen and not covered at `now`. The rows every frame since
    /// `SEEN_AFTER_MS` ago showed count toward their hunks' seen marks:
    /// a row paged past fast counts for nothing.
    fn see(&self, items: &[Item], from: usize, len: usize, now: i64) {
        if self.hunk_ids.is_empty() {
            self.waits.set(false);
            return;
        }
        let lasting = {
            let mut w = self.windows.borrow_mut();
            let to = from + len;
            if w.back().is_none_or(|&(_, a, b)| (a, b) != (from, to)) {
                w.push_back((now, from, to));
            }
            // The frame on screen `SEEN_AFTER_MS` ago is the oldest kept.
            let old = w.iter().rposition(|&(at, ..)| at <= now - SEEN_AFTER_MS);
            old.map(|k| {
                w.drain(..k);
                w.iter()
                    .fold((0, usize::MAX), |(a, b), &(_, x, y)| (a.max(x), b.min(y)))
            })
        };
        if let Some((a, b)) = lasting.filter(|(a, b)| a < b) {
            self.note_seen(items, a, b - a);
        }
        // A hunk on screen and not seen waits: frames come for it.
        let seen = self.seen.borrow();
        let waits = items
            .iter()
            .skip(from)
            .take(len)
            .flat_map(|it| item_rows(*it))
            .flatten()
            .filter_map(|r| self.hunk_of_row(r))
            .any(|k| !seen.contains(&self.hunk_ids[k].hash));
        self.waits.set(waits);
    }

    /// The hunk (in `hunk_ids`) whose lines hold diff row `r`.
    fn hunk_of_row(&self, r: usize) -> Option<usize> {
        let k = self.hunk_ids.partition_point(|h| h.first <= r);
        k.checked_sub(1).filter(|&k| self.hunk_ids[k].last >= r)
    }

    /// The hunks on screen long enough (NEX-258, NEX-295). A hunk is seen
    /// once its lines have been on screen from its first to its last
    /// without a gap, in one frame or over a scroll: a jump (`]`, `U`, a
    /// search) past its middle does not see it. `top` and `height` are
    /// the rows that stayed on screen, not covered, for `SEEN_AFTER_MS`
    /// (the sticky file header and hunk head cover the first ones).
    fn note_seen(&self, items: &[Item], top: usize, height: usize) {
        // The rows of each hunk on screen now: the lowest and the highest.
        let mut on: HashMap<usize, (usize, usize)> = HashMap::new();
        let rows = items
            .iter()
            .skip(top)
            .take(height)
            .flat_map(|it| item_rows(*it));
        for r in rows.flatten() {
            let Some(k) = self.hunk_of_row(r) else {
                continue;
            };
            let span = on.entry(k).or_insert((r, r));
            span.0 = span.0.min(r);
            span.1 = span.1.max(r);
        }
        let mut reached = self.reached.borrow_mut();
        let mut seen = self.seen.borrow_mut();
        for (k, (lo, hi)) in on {
            let h = self.hunk_ids[k];
            let far = match reached.get(&k).copied() {
                // On from its first line, or joining what was shown.
                before if lo <= h.first => before.map_or(hi, |r| r.max(hi)),
                Some(r) if lo <= r + 1 => r.max(hi),
                Some(r) => r,
                None => continue,
            };
            reached.insert(k, far);
            if far >= h.last && seen.insert(h.hash) {
                self.fresh.set(true);
            }
        }
    }

    /// D4 (NEX-295, founder 2026-11-03): a diff that opens with stored
    /// seen marks, some of its hunks seen and some not, and no thread to
    /// show, opens at the first hunk not seen and says so. It is decided
    /// when both the diff and the marks came, and again for each new head
    /// until a key: the stored diff can be of a head a push replaced.
    fn try_resume(&mut self) {
        let Some(head) = self.diff.as_ref().map(|d| d.diff.head_oid.clone()) else {
            return;
        };
        if !self.resume || !self.seen_read || self.resumed.as_ref().is_some_and(|(h, _)| *h == head)
        {
            return;
        }
        let moved_before = self.resumed.as_ref().is_some_and(|(_, m)| *m);
        self.resumed = Some((head, false));
        // A resume on the replaced head moved the view: back to the top
        // unless this head resumes too.
        if moved_before {
            self.top.set(0);
        }
        let (first, any) = {
            let seen = self.seen.borrow();
            (
                self.hunk_ids.iter().position(|h| !seen.contains(&h.hash)),
                self.hunk_ids.iter().any(|h| seen.contains(&h.hash)),
            )
        };
        let (Some(k), true) = (first, any) else {
            return;
        };
        let Some(at) = self.hunk_head_place(k) else {
            return;
        };
        // Its head on the second row, as `]` puts it: the current hunk.
        // A view that does not move says nothing.
        let to = at.saturating_sub(1).min(self.max_top());
        if to == self.top.get() {
            return;
        }
        self.top.set(to);
        self.resumed = self.resumed.take().map(|(h, _)| (h, true));
        self.note(&format!(
            "resumed at hunk {}/{} · g top",
            k + 1,
            self.hunk_ids.len()
        ));
    }

    /// The place of hunk `k`'s head (`hunk_ids`) in the rows on screen:
    /// its first line's hunk in `Shown::hunks`.
    fn hunk_head_place(&self, k: usize) -> Option<usize> {
        let first = self.hunk_ids.get(k)?.first;
        // A hunk `_` folds shows its head only.
        let at = self
            .place_of_row(first)
            .or_else(|| self.place_of_row(self.folded_head(first)?))?;
        let s = self.shown();
        let j = s.hunks.partition_point(|&h| h <= at).checked_sub(1)?;
        Some(s.hunks[j])
    }

    /// `U` (NEX-258): the next hunk not seen after the one on top, round
    /// at the end; its first line shows on the third line, as `]` puts a
    /// hunk's head on the second.
    fn next_unseen(&mut self) {
        // One walk over the rows on screen from here, round at the end.
        let target = {
            let shown = self.shown();
            let mut here = self.top.get() + 2;
            if matches!(shown.items.get(here), Some(Item::Moved(..))) {
                here += 1;
            }
            let seen = self.seen.borrow();
            let n = shown.items.len();
            (1..=n).map(|d| (here + d) % n.max(1)).find(|&p| {
                let first = match shown.items[p] {
                    Item::Row(r) => Some(r),
                    Item::Pair(old, new, 0) => old.or(new),
                    _ => None,
                };
                first
                    .and_then(|r| self.hunk_first.get(&r))
                    .is_some_and(|&k| !seen.contains(&self.hunk_ids[k].hash))
            })
        };
        // A hunk `_` or `/` folds is not seen (review of #369, NEX-296).
        let unseen = || {
            let seen = self.seen.borrow();
            self.hunk_ids.iter().any(|h| !seen.contains(&h.hash))
        };
        let folded_unseen = self.hide_space && unseen();
        match target {
            Some(p) => {
                // The head of a move over the first line stays in sight.
                let head = p.checked_sub(1).and_then(|b| {
                    matches!(self.shown().items.get(b), Some(Item::Moved(..))).then_some(3)
                });
                let top = p.saturating_sub(head.unwrap_or(2));
                self.top.set(top.min(self.max_top()));
                self.pick_from(p);
            }
            None if self.hunk_ids.is_empty() => self.note("no hunk to see"),
            None if self.found().is_some() && unseen() => {
                self.note("every hunk shown is seen · esc shows the others")
            }
            None if folded_unseen => {
                self.note("every hunk shown is seen · _ shows the whitespace-only ones")
            }
            None => self.note("every hunk is seen"),
        }
    }

    /// File `i`'s hunks seen, in words for its header (NEX-258).
    fn file_seen(&self, i: usize) -> Option<String> {
        let seen = self.seen.borrow();
        let (done, all) = self
            .hunk_ids
            .iter()
            .filter(|h| h.file == i)
            .fold((0, 0), |(d, a), h| {
                (d + usize::from(seen.contains(&h.hash)), a + 1)
            });
        match (done, all) {
            (_, 0) => None,
            (0, _) => Some(" · not seen".into()),
            (d, a) if d == a => Some(" · seen".into()),
            (d, a) => Some(format!(" · {d} of {a} hunks seen")),
        }
    }

    /// Hunk `r`'s mark (NEX-258): seen or not, by the hunk whose lines
    /// follow its head.
    fn hunk_seen(&self, r: usize) -> Option<bool> {
        let k = self.hunk_ids.partition_point(|h| h.first <= r);
        let h = self.hunk_ids.get(k)?;
        // The hunk right after row `r`, and no other hunk's line between.
        (h.first > r
            && !self
                .hunk_ids
                .get(k.wrapping_sub(1))
                .is_some_and(|p| p.last > r))
        .then(|| self.seen.borrow().contains(&h.hash))
    }

    /// `}` and `{` (NEX-156): to the next or the previous file's header,
    /// also from inside a file. At the last or first file nothing moves,
    /// and the header says so.
    fn jump_file(&mut self, forward: bool) {
        let target = if forward {
            let s = self.shown();
            // The row of files `/` folds is no file (NEX-296).
            s.files
                .iter()
                .copied()
                .find(|&f| f > self.top.get() && s.no_match.is_none_or(|p| f < p))
        } else {
            // The header before the file on top: files `/` folds share
            // the place of the next one (NEX-296).
            let top = self.top.get();
            let here = self
                .file_at(top)
                .and_then(|i| self.file_place(i))
                .unwrap_or(top);
            self.shown().files.iter().rev().copied().find(|&f| f < here)
        };
        match target {
            Some(at) => self.top.set(at),
            None if forward => self.note("this is the last file"),
            None => self.note("this is the first file"),
        }
    }

    /// `]` and `[` (NEX-156): the next or the previous hunk shows on the
    /// second line, under the file's header. The first line is the
    /// header, so a hunk shows from the place before it.
    fn jump_hunk(&mut self, forward: bool) {
        let target = {
            let s = self.shown();
            // While `/` filters, only to hunks with a match (NEX-296).
            let shows = |h: &usize| !self.search_folds(s.items[*h]);
            let mut hunks = s.hunks.iter().copied().filter(shows);
            let top = self.top.get();
            match (self.picked_row(), forward) {
                // From the line cursor while it is on, to a hunk with a
                // line for it: `[` goes to the start of its hunk first.
                (Some(p), true) => hunks.find(|&h| h > p && self.hunk_line(&s, h).is_some()),
                (Some(p), false) => hunks
                    .rev()
                    .find(|&h| self.hunk_line(&s, h).is_some_and(|first| first < p)),
                (None, true) => hunks.find(|&h| h > top + 1),
                (None, false) => hunks.rev().find(|&h| h <= top),
            }
        };
        match target {
            Some(h) => {
                self.top.set(h.saturating_sub(1).min(self.max_top()));
                self.pick_from(h);
            }
            None if forward => self.note("this is the last hunk"),
            None => self.note("this is the first hunk"),
        }
    }

    /// A hunk head on screen that `/` folds: its hunk has no match
    /// (NEX-296).
    fn search_folds(&self, item: Item) -> bool {
        match (item, self.found()) {
            (Item::Row(r), Some(f)) => {
                matches!(self.row_at(r), Some(Row::Hunk(_))) && !f.has_hunk(r)
            }
            _ => false,
        }
    }

    /// Ctrl-n and Ctrl-p (NEX-161): the next or the previous thread, any
    /// state; `n` and `N` (NEX-205): the next or the previous open one,
    /// across files, as in the PR view. Its row shows on the third line,
    /// and it is the one Enter opens.
    fn jump_thread(&mut self, forward: bool, open_only: bool) {
        let target = {
            let shown = self.shown();
            // The chosen thread is a row lower under a sticky hunk head.
            let lower = match shown.items.get(self.top.get() + 3) {
                Some(Item::Thread(k)) => self.chosen.as_deref() == Some(&*self.list[*k].node_id),
                _ => false,
            };
            let here = self.top.get() + 2 + usize::from(lower);
            // The line cursor keeps its line in view, over the thread's row.
            let chosen = self.picked.get().and_then(|_| self.chosen_row(&shown));
            let here = chosen.unwrap_or(here);
            let wanted = |p: &usize| match shown.items[*p] {
                Item::Thread(k) => !open_only || !self.list[k].is_resolved,
                _ => false,
            };
            let n = shown.items.len();
            if forward {
                (here + 1..n).find(wanted)
            } else {
                (0..here.min(n)).rev().find(wanted)
            }
            .map(|p| (p, shown.items[p]))
        };
        let what = if open_only { "open thread" } else { "thread" };
        match target {
            Some((p, Item::Thread(k))) => {
                self.top.set(p.saturating_sub(2).min(self.max_top()));
                // The thread's line shows above it: one row lower when a
                // sticky hunk head would cover it (NEX-295).
                if p >= 3 && self.sticky_hunk(&self.shown()).is_some() {
                    self.top.set(p - 3);
                }
                self.chosen = Some(self.list[k].node_id.clone());
                // Text over it that still waits goes in over it (#657).
                self.wrap_near(Some(Item::Thread(k)));
            }
            _ if forward => self.note(&format!("no {what} below")),
            _ => self.note(&format!("no {what} above")),
        }
    }

    /// A key or a paste in the `/` input (NEX-296), as in the list. `on`:
    /// the rows were filtered before it.
    fn search_step(&mut self, step: filter_line::Step, on: bool) -> Action {
        let moves = matches!(step, filter_line::Step::Move(_));
        match step {
            // The rows change when the answer comes; only an emptied
            // query shows them all at once.
            filter_line::Step::Changed if self.found().is_some() != on => self.reshow(),
            filter_line::Step::Changed | filter_line::Step::Kept => {}
            filter_line::Step::Cleared => self.end_search(),
            filter_line::Step::Move(KeyCode::Up) => {
                self.top.set(self.top.get().saturating_sub(1));
            }
            filter_line::Step::Move(_) => self.top.set((self.top.get() + 1).min(self.max_top())),
        }
        if moves {
            self.follow_screen();
        }
        Action::Consumed
    }

    /// Esc (NEX-296): every hunk and file shows again, and the line on top
    /// stays on top (`shown` follows it).
    fn end_search(&mut self) {
        self.search = None;
        self.search_asked = None;
        self.search_failed = None;
        self.found = None;
        self.search_threads = None;
        self.fold_search_threads();
        self.reshow();
    }

    /// Fold the threads the filter unfolded for their match.
    fn fold_search_threads(&mut self) {
        for id in self.search_opened.drain() {
            self.unfolded.remove(&id);
        }
    }

    /// The answer to search `seq` (NEX-296). Only the search on its way
    /// counts (NEX-149): an answer for an older query is dropped. Threads
    /// with a match unfold. A new query, or a line on top that no longer
    /// shows, puts the first match on top.
    fn take_found(&mut self, seq: u64, found: &Result<Arc<Found>, String>) {
        let Some(asked) = self.search_asked.take_if(|a| a.seq == seq) else {
            return;
        };
        let f = match found {
            Ok(f) => Arc::clone(f),
            Err(e) => {
                self.said = Some((format!("search failed: {}", clean(e)), true));
                self.search_failed = Some(asked);
                return;
            }
        };
        let new_query = self
            .found
            .as_ref()
            .is_none_or(|(a, _)| a.query != asked.query);
        let anchor = self.shown().items.get(self.top.get()).copied();
        self.fold_search_threads();
        for &k in &f.threads {
            if let Some(th) = self.list.get(k)
                && self.unfolded.insert(th.node_id.clone())
            {
                self.search_opened.insert(th.node_id.clone());
            }
        }
        self.found = Some((asked, f));
        self.search_failed = None;
        self.reshow();
        let kept = anchor.is_some_and(|a| place_of(&self.shown().items, a).is_some());
        if new_query || !kept {
            self.go_to_first_match();
            self.pick_from(self.top.get());
        }
    }

    /// The first match on top (NEX-296): its hunk's head on the second
    /// row, as `]` puts it; a match in a path, or in a thread under the
    /// file's header, puts that header on top. No match: the top.
    fn go_to_first_match(&mut self) {
        let target = {
            let s = self.shown();
            let file =
                (0..s.files.len()).find(|&i| self.found().is_some_and(|f| f.in_file(i).is_some()));
            let hunk = s
                .hunks
                .iter()
                .copied()
                .find(|&h| !self.search_folds(s.items[h]));
            let file_of = |h: usize| s.files.partition_point(|&f| f <= h).checked_sub(1);
            match (file, hunk) {
                (Some(i), Some(h)) if file_of(h) == Some(i) => (h - 1).max(s.files[i]),
                (Some(i), _) => s.files[i],
                (None, _) => 0,
            }
        };
        self.top.set(target.min(self.max_top()));
    }

    /// What `/` found, in words for the header (NEX-296): `3 matches in 1
    /// of 3 hunks, 1 of 7 files`, until then that it searches.
    fn search_words(&self, t: &crate::theme::Theme) -> String {
        let query = self.search.as_ref().map_or("", FilterLine::text);
        let rows = |a: &Asked| self.diff.as_ref().is_some_and(|d| Arc::ptr_eq(&a.rows, d));
        if self
            .search_failed
            .as_ref()
            .is_some_and(|a| a.query == query && rows(a))
        {
            return "search failed".into();
        }
        match &self.found {
            Some((a, f)) if a.query == query && rows(a) && f.matches == 0 => "no match".into(),
            Some((a, f)) if a.query == query && rows(a) => format!(
                "{} in {} of {} hunks, {} of {} files",
                super::status::count(f.matches as u64, "match", "matches"),
                f.hunks.len(),
                self.hunk_place.len(),
                f.files.len(),
                self.files().len()
            ),
            _ => format!("searching{}", t.icons.ellipsis),
        }
    }

    /// A key's work, and the command it sends, if any.
    fn send(&mut self, work: fn(&mut Self) -> Option<Command>) -> Action {
        work(self).map_or(Action::Consumed, Action::Send)
    }

    /// The places on screen a key acts on: from the first row the
    /// sticky file header and hunk head do not cover, to the last. The
    /// current hunk (NEX-295) is first in them when there is one: Enter,
    /// `a` and `e` act in it before any other. While the line cursor is
    /// on, the places from its line on come first.
    fn on_screen(&self) -> impl Iterator<Item = usize> + Clone + use<> {
        let all = self.screen();
        let from = self
            .picked_row()
            .filter(|p| all.contains(p))
            .unwrap_or(all.start);
        (from..all.end).chain(all.start..from)
    }

    /// The current hunk (NEX-295), by its index in `Shown::hunks`: the
    /// one under the first row below the sticky file header. When that
    /// row is in no hunk (a file header, the generated files' fold), the
    /// first hunk whose head is on screen.
    fn current_hunk(&self, s: &Shown) -> Option<usize> {
        // The line cursor's, while it is on.
        let picked = self.picked_row().and_then(|p| s.hunk_at(p));
        picked.or_else(|| self.hunk_on_top(s))
    }

    fn hunk_on_top(&self, s: &Shown) -> Option<usize> {
        let top = self.top.get();
        s.hunk_at(top + 1).or_else(|| {
            let j = s.hunks.partition_point(|&h| h <= top);
            s.hunks
                .get(j)
                .is_some_and(|&h| h <= top + self.page.get())
                .then_some(j)
        })
    }

    /// The current hunk and the diff row of its head, while the head is
    /// above the screen or under the file header: it sticks under the
    /// file header (NEX-295). Not when it would cover the hunk's last
    /// row: that row shows instead; nor for a hunk `_` or `/` folds, which
    /// is only its head.
    fn sticky_hunk(&self, s: &Shown) -> Option<(usize, usize)> {
        let j = self.hunk_on_top(s)?;
        let at = s.hunks[j];
        let top = self.top.get();
        if at > top || s.hunk_end(j) <= top + 2 {
            return None;
        }
        // An open gap's lines show in place of the head (NEX-206).
        let r = match *s.items.get(at)? {
            Item::Row(r) => r,
            Item::Ctx(g, ..) => self.gaps.get(g)?.hunk?,
            _ => return None,
        };
        let folded = self.hide_space
            && self
                .diff
                .as_ref()
                .is_some_and(|d| d.space_hunks.binary_search(&r).is_ok());
        let folded = folded || self.search_folds(Item::Row(r));
        (matches!(self.row_at(r), Some(Row::Hunk(_))) && !folded).then_some((j, r))
    }

    /// A page down or up (NEX-295): a row less when a sticky hunk head
    /// covers the second row, of the new screen going down and of the old
    /// one going up, so no row is skipped between two pages and a long
    /// hunk paged through is seen.
    fn page_by(&mut self, down: bool, page: usize) {
        let top = self.top.get();
        if down {
            self.top.set((top + page).min(self.max_top()));
            if self.top.get() > top + 1 && self.covered(&self.shown()) == 2 {
                self.top.set(self.top.get() - 1);
            }
        } else {
            let less = usize::from(self.covered(&self.shown()) == 2);
            self.top.set(top.saturating_sub(page.saturating_sub(less)));
        }
    }

    /// The rows on top that sticky lines cover: the file header when the
    /// top row is inside a file, and the current hunk's head under it.
    fn covered(&self, s: &Shown) -> usize {
        let top = self.top.get();
        match s.items.get(top) {
            Some(Item::Row(r)) if matches!(self.row_at(*r), Some(Row::File(_))) => 0,
            _ => 1 + usize::from(self.sticky_hunk(s).is_some()),
        }
    }

    /// Gap `g` of a row: a hunk's gap with lines still hidden, or a tail.
    fn gap_at(&self, item: Item) -> Option<usize> {
        match item {
            // A head `/` folds shows none of the lines around it (NEX-296).
            Item::Row(_) if self.search_folds(item) => None,
            Item::Row(r) => self
                .hunk_gap
                .get(&r)
                .copied()
                .filter(|&g| self.hidden(g) != Some(0)),
            Item::Tail(g) => Some(g),
            _ => None,
        }
    }

    /// Enter (NEX-205): unfold or fold the chosen thread when it is on
    /// screen; else the first thread on screen, which becomes the chosen
    /// one, or lines of the first gap (NEX-206), whichever comes first:
    /// all of a gap of at most 40 hidden lines (NEX-301), else 20.
    fn enter(&mut self) -> Option<Command> {
        enum Found {
            Thread(usize),
            Gap(usize),
        }
        let found = {
            let range = self.on_screen();
            let shown = self.shown();
            let chosen = self.chosen.as_deref();
            let thread = |p: usize, id: Option<&str>| match shown.items[p] {
                Item::Thread(k) if id.is_none_or(|id| self.list[k].node_id == id) => Some(k),
                _ => None,
            };
            chosen
                .and_then(|id| range.clone().find_map(|p| thread(p, Some(id))))
                .map(Found::Thread)
                .or_else(|| {
                    range.clone().find_map(|p| {
                        thread(p, None)
                            .map(Found::Thread)
                            .or_else(|| self.gap_at(shown.items[p]).map(Found::Gap))
                    })
                })
        };
        match found {
            Some(Found::Thread(k)) => {
                // Its text comes after its row: the row keeps its place.
                let id = self.list[k].node_id.clone();
                if !self.unfolded.remove(&id) {
                    self.unfolded.insert(id.clone());
                }
                self.chosen = Some(id);
                self.reshow();
                None
            }
            Some(Found::Gap(g)) => self.more_lines(g, Want::Enter),
            None => {
                self.note("no thread or hidden line on screen");
                None
            }
        }
    }

    /// `b` (NEX-301): the text of every thread the diff shows, or none of
    /// it when each shows already. The line on top stays.
    fn fold_threads(&mut self) {
        let ids: Vec<String> = {
            let s = self.shown();
            s.items
                .iter()
                .filter_map(|it| match it {
                    Item::Thread(k) => Some(self.list[*k].node_id.clone()),
                    _ => None,
                })
                .collect()
        };
        // The chosen thread keeps its row on the screen: `a` and Enter then
        // act on it, not on one that took its place (review of #652).
        let chosen = |v: &Self| {
            let s = v.shown();
            s.items.iter().position(|it| {
                matches!(it, Item::Thread(k)
                    if v.chosen.as_deref() == Some(v.list[*k].node_id.as_str()))
            })
        };
        let row = chosen(self)
            .filter(|p| self.screen().contains(p))
            .map(|p| p - self.top.get());
        let n = super::status::count(ids.len() as u64, "thread", "threads");
        // A thread that `/` or `_` hides keeps its fold.
        if ids.iter().all(|id| self.unfolded.contains(id)) {
            for id in &ids {
                self.unfolded.remove(id);
            }
            self.note(&format!("{n} folded"));
        } else {
            self.unfolded.extend(ids);
            self.note(&format!("the text of {n}"));
        }
        // The user chose now: the end of a search folds none of them.
        self.search_opened.clear();
        self.reshow();
        if let (Some(row), Some(p)) = (row, chosen(self)) {
            self.top.set(p.saturating_sub(row).min(self.max_top()));
            // So it does when the text near the screen wraps (#657).
            let thread = self.shown().items[p];
            self.wrap_near(Some(thread));
        }
    }

    /// The thread `a` acts on (NEX-231): the chosen one when it is on
    /// screen, else the first thread on screen, as for Enter.
    fn thread_here(&self) -> Option<usize> {
        let range = self.on_screen();
        let shown = self.shown();
        let thread = |p: usize| match shown.items[p] {
            Item::Thread(k) => Some(k),
            _ => None,
        };
        let chosen = self.chosen.as_deref();
        range
            .clone()
            .filter_map(thread)
            .find(|&k| chosen == Some(self.list[k].node_id.as_str()))
            .or_else(|| range.filter_map(thread).next())
    }

    /// `a` (NEX-231): the menu of writes on the thread here. The thread
    /// becomes the chosen one, so the user sees which it is.
    fn open_menu(&mut self) {
        let Some(k) = self.thread_here() else {
            self.note("no thread on screen");
            return;
        };
        let th = &self.list[k];
        self.chosen = Some(th.node_id.clone());
        let items = thread_writes(th);
        // The write last chosen on this thread, if it still takes it;
        // else reply. Never a write in its place (NEX-246): after a
        // resolve, unresolve sits where resolve was.
        let at = self
            .menu_memory
            .find_key(&th.node_id, items.iter().copied())
            .unwrap_or(0);
        self.menu = Some(ThreadMenu {
            thread: th.node_id.clone(),
            items,
            choice: Choice::at(at),
        });
    }

    /// The line an item shows (NEX-234 part 2): the old side's of a pair.
    /// A thread, a head or a gap is none.
    fn line_at(&self, item: Item) -> Option<line_card::At> {
        // "No newline at end of file" is no line of the file.
        let row = |r: usize| {
            matches!(self.row_at(r), Some(Row::Line(l)) if l.kind != LineKind::NoNewline)
                .then_some(line_card::At::Row(r))
        };
        match item {
            Item::Row(r) | Item::Wrap(r, _) => row(r),
            Item::Pair(old, new, _) => row(old.or(new)?),
            Item::Ctx(g, n, _) => Some(line_card::At::Ctx(g, n)),
            Item::Thread(_)
            | Item::Text(..)
            | Item::Moved(_)
            | Item::Tail(_)
            | Item::NoMatch(..) => None,
        }
    }

    /// An item shows line `at`, on either side of a pair: the card stays
    /// under its line when a new width pairs it (review of #749).
    fn shows_line(&self, item: Item, at: line_card::At) -> bool {
        match (item, at) {
            (Item::Row(x) | Item::Wrap(x, _), line_card::At::Row(r)) => x == r,
            (Item::Pair(old, new, _), line_card::At::Row(r)) => [old, new].contains(&Some(r)),
            (Item::Ctx(g, n, _), line_card::At::Ctx(h, m)) => (g, n) == (h, m),
            _ => false,
        }
    }

    /// A new size can put the card's line above the screen, under the
    /// sticky rows, or so low that the card's `rows` do not fit under it:
    /// scroll to it (review of #749).
    fn keep_card_line(&self, at: line_card::At, rows: usize, height: usize) {
        let s = self.shown();
        let shows = |p: &usize| self.shows_line(s.items[*p], at);
        let top = self.top.get();
        let end = (top + height).min(s.items.len());
        let from = (top + self.covered(&s)).min(end);
        let place = match (from..end).find(shows) {
            Some(p) if p - top + 1 + rows <= height => return,
            Some(p) => Some(p),
            None => (0..s.items.len()).find(shows),
        };
        if let Some(p) = place {
            self.top.set(p.saturating_sub(2));
        }
    }

    /// Close the card: its read stops when it still runs.
    fn close_card(&mut self) {
        if self.card.take().is_some_and(|c| c.reading()) {
            self.card_left = true;
        }
    }

    /// `p` acts on this diff: the PR's own, whose old side is its merge
    /// base.
    fn says_why(&self) -> bool {
        self.versions.is_none() && self.commit.is_none() && !self.narrowed()
    }

    /// `p` (NEX-234 part 2): the card under the first line on screen, as
    /// `e` and `a` take the first gap and thread, and the read it needs.
    fn why(&mut self) -> Action {
        if !self.says_why() {
            self.note("p reads the whole PR's diff: go back to it first");
            return Action::Consumed;
        }
        let found = {
            let shown = self.shown();
            self.on_screen()
                .find_map(|p| Some((p, self.line_at(shown.items[p])?)))
                .map(|(p, at)| (p, self.picked.get().map_or(at, |l| l.at)))
        };
        let Some((place, at)) = found else {
            self.note("no line on screen");
            return Action::Consumed;
        };
        let Some((i, old)) = self.old_line(at) else {
            return Action::Consumed;
        };
        // The rows the card takes stay on screen.
        let rows = line_card::ROWS.min(self.page.get().saturating_sub(2));
        if place + rows > self.top.get() + self.page.get() {
            self.top.set(place.saturating_sub(2));
        }
        let repo = self.pr.pr_ref.full_name.as_str();
        let (Some(d), Some(line)) = (&self.diff, old) else {
            self.card = Some(Card::added(at, repo));
            return Action::Consumed;
        };
        let file = &d.files()[i];
        let path = file.previous_path.as_ref().unwrap_or(&file.path);
        let ask = gic_core::xray::line::Ask {
            id: self.id().clone(),
            head: d.diff.head_oid.clone(),
            base: d.diff.base_oid.clone(),
            path: path.clone(),
            line,
        };
        let renamed = file.previous_path.is_some();
        let (card, read) = Card::ask(at, repo, renamed, ask);
        self.card = Some(card);
        // The new read takes the place of the one before.
        self.card_left = false;
        Action::Send(read)
    }

    /// What `o` opens: the diff on GitHub, at the place on screen: the line
    /// cursor's line, else the line of the chosen thread, else the first
    /// line on screen of the file in view, else that file.
    fn page_here(&self) -> Page {
        let repo = self.pr.pr_ref.full_name.clone();
        let page = match (&self.versions, self.shown_commit()) {
            (Some(v), _) => Page::Range {
                repo,
                from: v.a.clone(),
                to: v.b.clone(),
            },
            // The numbers are the commit's: in the PR's files they name
            // other lines.
            (None, Some(c)) => Page::Commit {
                repo,
                oid: c.oid.clone(),
            },
            (None, None) => Page::Pr {
                repo,
                number: self.pr.pr_ref.number,
                files: true,
            },
        };
        let Some((file, line)) = self.place_here() else {
            return page;
        };
        Page::InDiff {
            page: Box::new(page),
            path: self.files()[file].path.clone(),
            line,
        }
    }

    fn place_here(&self) -> Option<(usize, Option<DiffLine>)> {
        let shown = self.shown();
        if let (Some(p), Some(pick)) = (self.picked_row(), self.picked.get()) {
            let item = match pick.at {
                line_card::At::Row(r) => Item::Row(r),
                line_card::At::Ctx(..) => shown.items[p],
            };
            let line = self.github_line(item);
            return Some((self.file_at(p)?, line.map(|(_, line)| line)));
        }
        let chosen = self.on_screen().find(|&p| {
            matches!(shown.items[p], Item::Thread(k)
                if self.chosen.as_deref() == Some(&*self.list[k].node_id))
        });
        let file = match chosen {
            Some(p) => self.file_at(p)?,
            None => self.file_here()?,
        };
        let line = |p: usize| {
            self.github_line(shown.items[p])
                .filter(|(i, _)| *i == file)
                .map(|(_, line)| line)
        };
        let line = match chosen {
            // A thread's row is under its line.
            Some(p) => (0..p).rev().find_map(line),
            None => self.on_screen().find_map(line),
        };
        Some((file, line))
    }

    /// A line as GitHub's page of this diff numbers it. None for a line
    /// that `e` added: the page has it only after a click there. None for
    /// a patch of patches, whose numbers are not the file's.
    fn github_line(&self, item: Item) -> Option<(usize, DiffLine)> {
        let r = match item {
            Item::Row(r) => r,
            // The new side: a review talks about the new code.
            Item::Pair(old, new, _) => new.or(old)?,
            _ => return None,
        };
        let Some(Row::Line(l)) = self.row_at(r) else {
            return None;
        };
        if l.inner.is_some() || l.kind == LineKind::NoNewline {
            return None;
        }
        // Since my review, the old side is that commit's, not the PR's.
        let old = l.old.filter(|_| !self.narrowed());
        let line = l.new.map(DiffLine::New).or(old.map(DiffLine::Old))?;
        Some((self.file_of_row(r)?, line))
    }

    /// The file of a line, by its index, and the line's number on the old
    /// side; `None`: the PR adds it.
    fn old_line(&self, at: line_card::At) -> Option<(usize, Option<u32>)> {
        match at {
            line_card::At::Row(r) => {
                let Some(Row::Line(l)) = self.row_at(r) else {
                    return None;
                };
                Some((self.file_of_row(r)?, l.old))
            }
            line_card::At::Ctx(g, n) => {
                let gap = self.gaps.get(g)?;
                let old = u32::try_from(i64::from(n) + gap.offset).ok()?;
                Some((gap.file, Some(old)))
            }
        }
    }

    /// A key while the card is open: any key closes it. Enter opens the
    /// PR, and `y`, `o` and `.` act on it; they leave the card open, so
    /// Esc from what they open comes back to it. `None`: the key goes on
    /// to the diff.
    fn card_key(&mut self, key: KeyEvent) -> Option<Action> {
        let card = self.card.as_ref()?;
        let plain = key.modifiers - KeyModifiers::SHIFT == KeyModifiers::NONE;
        let acts = |c: char| plain && key.code == KeyCode::Char(c);
        if plain && key.code == KeyCode::Enter {
            let open = card.open();
            if open.is_none() {
                self.close_card();
            }
            return Some(open.unwrap_or(Action::Consumed));
        }
        if acts('.') || (card.page().is_some() && (acts('y') || acts('Y') || acts('o'))) {
            return None;
        }
        self.close_card();
        let only_closes = plain
            && matches!(
                key.code,
                KeyCode::Esc | KeyCode::Char('q' | 'p' | 'y' | 'Y' | 'o')
            );
        only_closes.then_some(Action::Consumed)
    }

    /// Keys in the `a` menu; its title names each one. It takes every
    /// key while open, so no key reaches the diff or the app under it.
    fn menu_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut menu) = self.menu.take() else {
            return Action::None;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let n = menu.items.len();
        let closes = matches!(key.code, KeyCode::Enter | KeyCode::Esc)
            || (matches!(key.code, KeyCode::Char('q')) && !ctrl)
            || (matches!(key.code, KeyCode::Char('c')) && ctrl);
        if closes && let Some(i) = menu.choice.of(n) {
            self.menu_memory.keep(menu.thread.clone(), menu.items[i], i);
        }
        match key.code {
            _ if menu.choice.key(&key, n) => {}
            KeyCode::Enter => {
                return match menu.choice.of(n) {
                    Some(i) => match self.prepare(menu.items[i], Some(menu.thread), None) {
                        Action::None => Action::Consumed,
                        action => action,
                    },
                    None => Action::Consumed,
                };
            }
            KeyCode::Esc => return Action::Consumed,
            KeyCode::Char('q') if !ctrl => return Action::Consumed,
            KeyCode::Char('c') if ctrl => return Action::Consumed,
            _ => {}
        }
        self.menu = Some(menu);
        Action::Consumed
    }

    /// Ask to prepare write `kind`, as the PR view does (NEX-231). The
    /// head the user saw is the diff's: a PR that moved since says so in
    /// the dialog, and nothing is sent.
    fn prepare(
        &self,
        kind: WriteKind,
        thread: Option<String>,
        place: Option<review::Place>,
    ) -> Action {
        let seen = self
            .diff
            .as_ref()
            .map(|d| d.diff.head_oid.clone())
            .or_else(|| self.pr.details.as_ref().and_then(|d| d.head_sha.clone()));
        let node_id = self.node_id.as_deref();
        super::pr_detail::prepare(&self.pr, node_id, kind, thread, place, seen)
    }

    /// `e` (NEX-206): 20 more lines of the first gap on screen.
    fn more_here(&mut self) -> Option<Command> {
        let range = self.on_screen();
        let found = {
            let shown = self.shown();
            range.clone().find_map(|p| self.gap_at(shown.items[p]))
        };
        match found {
            Some(g) => self.more_lines(g, Want::More),
            None => {
                self.note("no hidden line on screen");
                None
            }
        }
    }

    /// More lines of gap `g`, as `want` says; its file's text is read
    /// first.
    fn more_lines(&mut self, g: usize, want: fn(usize) -> Want) -> Option<Command> {
        let (file, k) = (self.gaps[g].file, self.gaps[g].k);
        let path = self.files()[file].path.clone();
        if self.text_of(file).is_none() {
            return self.read_text(path, want(k));
        }
        self.show_more(file, want(k));
        None
    }

    /// Show lines of file `i`, whose text is read: 20 more of a gap (all
    /// of a small one after Enter, NEX-301), or the whole file.
    fn show_more(&mut self, i: usize, want: Want) {
        let path = self.files()[i].path.clone();
        let (k, enter) = match want {
            Want::Whole => {
                self.whole.insert(path);
                return self.reshow();
            }
            Want::More(k) => (k, false),
            Want::Enter(k) => (k, true),
        };
        let g = self.gaps.iter().position(|g| g.file == i && g.k == k);
        let more = g
            .and_then(|g| self.hidden(g))
            .filter(|n| enter && *n <= SMALL_GAP)
            .unwrap_or(MORE_LINES);
        let n = self.opened.entry((path, k)).or_insert(0);
        *n = n.saturating_add(more);
        self.reshow();
    }

    /// `E` (NEX-206): the whole file on top, or only its hunks again.
    fn toggle_whole(&mut self) -> Option<Command> {
        let Some(i) = self.file_here() else {
            self.note("no file on screen");
            return None;
        };
        let path = self.files()[i].path.clone();
        if !self.gaps.iter().any(|g| g.file == i) {
            self.note("this file has no lines around its hunks");
            return None;
        }
        if self.whole.remove(&path) {
            self.opened.retain(|(p, _), _| *p != path);
            self.reshow();
            self.top
                .set(self.file_place(i).unwrap_or(0).min(self.max_top()));
            self.note("only the hunks of this file");
            return None;
        }
        if self.text_of(i).is_none() {
            return self.read_text(path, Want::Whole);
        }
        self.show_more(i, Want::Whole);
        None
    }

    /// Ask for the text of `path`, to show `want` when it comes. One read at a time: a newer one replaces
    /// it in the session too. The header says "updating" meanwhile.
    fn read_text(&mut self, path: String, want: Want) -> Option<Command> {
        // The text read is of the PR's head (review of #370).
        if self.shown_commit().is_some() {
            self.note("no lines around the hunks in commit steps: C shows the whole PR");
            return None;
        }
        if self.narrowed() {
            self.note("no lines around the hunks since your review: i shows the whole PR");
            return None;
        }
        if self.versions.is_some() {
            // Its text came with the diff, or there is none.
            self.note(if self.text_misfit.contains(&path) {
                "the newer text does not match this diff: no lines around it"
            } else {
                "no lines around the hunks: no text of the file at the newer version"
            });
            return None;
        }
        if self.reading.as_ref().is_some_and(|(p, _)| *p == path) {
            self.reading = Some((path, want));
            return None;
        }
        self.reading = Some((path.clone(), want));
        Some(Command::Context {
            id: self.id().clone(),
            path,
            colour: self.syntax.get(),
        })
    }

    /// Updates for a versions diff (NEX-233): only its own answers, the
    /// PR's summary and the account's choice to wrap. The PR's diff,
    /// threads, marks and colours are for another diff.
    fn update_versions(&mut self, event: &AppEvent) {
        match event {
            Update::CompareDiff { id, a, b, whole }
                if self.is_mine(id, a, b) && self.has_my_files(&whole.rows) =>
            {
                // Rows of the files read so far (NEX-347): the place stays
                // by file and line as more come.
                self.compared = Some(Arc::clone(whole));
                self.set_diff(Arc::clone(&whole.rows), !whole.reading);
                // After `set_diff`, which starts a diff's colour afresh.
                self.error.clone_from(&whole.error);
                for (i, f) in whole.files.iter().enumerate() {
                    let path = &whole.rows.files()[i].path;
                    if !self.texts.contains_key(path) && !self.text_misfit.contains(path) {
                        self.take_text(i, f.text.as_ref());
                    }
                }
            }
            // Its colours come after its rows: the lines never wait.
            Update::CompareColours { id, a, b, colours } if self.is_mine(id, a, b) => {
                let Some(d) = self.diff.clone() else { return };
                let Some(i) = d.files().iter().position(|f| f.path == colours.path) else {
                    return;
                };
                let Some(start) = gic_core::xray::compare_diff::rows_start(&d, i) else {
                    return;
                };
                let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
                // Painted off the UI loop: only placed here, and only
                // into its own file's rows.
                if let Some(painted) = &colours.colours.painted {
                    for (at, p) in painted {
                        if start + at < end
                            && let Some(slot) = self.paint.get_mut(start + at)
                        {
                            *slot = Some(p.clone());
                        }
                    }
                    self.coloured.insert(colours.path.clone());
                }
                self.take_text(i, colours.colours.text.as_ref());
            }
            Update::CompareDiffFailed { id, a, b, message } if self.is_mine(id, a, b) => {
                self.error = Some(message.clone());
            }
            Update::Pr(view) if view.summary.id == *self.id() => {
                self.pr = view.summary.clone();
            }
            Update::Prefs(prefs) if self.wrap == prefs.diff_no_wrap => {
                self.wrap = !prefs.diff_no_wrap;
                self.left = 0;
                self.reshow();
            }
            _ => {}
        }
    }

    /// File `i`'s newer text in a versions diff, for the lines around its
    /// hunks, when it matches the diff.
    fn take_text(&mut self, i: usize, text: Option<&Arc<FileText>>) {
        let Some(text) = text else { return };
        let Some(path) = self.files().get(i).map(|f| f.path.clone()) else {
            return;
        };
        if self.text_fits(i, text) {
            self.texts.insert(path.clone(), Arc::clone(text));
            self.text_misfit.remove(&path);
            self.reshow();
        } else {
            self.text_misfit.insert(path);
        }
    }

    /// `text` is file `i`'s text at the diff's head: as long as its hunks
    /// reach, and the same on every line the diff shows of it. Else the
    /// lines around the hunks would be untrue.
    fn text_fits(&self, i: usize, text: &FileText) -> bool {
        let Some(d) = self.diff.as_ref() else {
            return false;
        };
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        d.rows[start..end].iter().all(|r| match r {
            Row::Line(l) if l.kind != LineKind::Removed && l.kind != LineKind::NoNewline => l
                .new
                .and_then(|n| text.lines.get((n as usize).checked_sub(1)?))
                .is_some_and(|t| *t == l.text),
            _ => true,
        })
    }

    /// `n` (NEX-156): the next file not marked viewed on GitHub, or
    /// changed since; after the last file, from the first.
    fn next_unviewed(&mut self) {
        let n = self.file_viewed.len();
        let start = self.file_at(self.top.get()).map_or(0, |i| i + 1);
        let unviewed = |i: &usize| {
            matches!(
                self.viewed_or_waits(*i),
                Some(Viewed::Unviewed | Viewed::Changed)
            )
        };
        // Only files on screen: `/` can fold the next one (NEX-296).
        let place = (0..n)
            .map(|k| (start + k) % n)
            .filter(unviewed)
            .find_map(|i| self.file_place(i));
        match place {
            Some(at) => self.top.set(at),
            None if (0..n).any(|i| unviewed(&i)) => {
                self.note("unviewed files have no match · esc shows them");
            }
            None => {
                let unknown = self.file_viewed.iter().filter(|v| v.is_none()).count();
                let text = if unknown > 0 {
                    format!("no unviewed file; {unknown} not known")
                } else {
                    "no unviewed file".to_owned()
                };
                self.note(&text);
            }
        }
    }

    /// `z` (NEX-156): show or fold the lines of generated files. The row
    /// on top stays, or its file's header when it folds away.
    fn toggle_generated(&mut self) {
        let row = match self.shown().items.get(self.top.get()).copied() {
            Some(Item::Row(r) | Item::Wrap(r, _) | Item::Moved(r)) => Some(r),
            Some(Item::Pair(l, r, _)) => l.or(r),
            _ => None,
        };
        let file = self.file_at(self.top.get());
        self.open_generated = !self.open_generated;
        self.reshow();
        let kept = row.and_then(|r| self.place_of_row(r));
        self.top.set(
            kept.or_else(|| file.and_then(|i| self.file_place(i)))
                .unwrap_or(0)
                .min(self.max_top()),
        );
    }

    /// The tree row of file `f`; while the group folds it, the group's.
    fn tree_row(&self, f: usize) -> Option<usize> {
        let d = self.diff.as_ref()?;
        if !self.open_generated && d.generated.get(f).copied().unwrap_or(false) {
            return d
                .tree
                .iter()
                .position(|r| matches!(r.node, TreeNode::Generated { .. }));
        }
        self.tree_rows.get(f).copied()
    }

    /// The pane takes the keys, on the row it last had in this PR
    /// (NEX-246), else on the file in view.
    fn focus_pane(&mut self) {
        let Some(d) = self.diff.clone() else {
            return;
        };
        let (rows, stops) = tree_shown(&d, self.open_generated, "");
        let at = {
            let keys = stops.iter().map(|&s| stop_key(&d, rows[s]));
            self.picks.borrow().find(&self.pr.id, keys)
        };
        let at = at.or_else(|| {
            // The rows above the first file are in no file.
            let row = self.tree_row(self.file_at(self.top.get()).unwrap_or(0))?;
            stops.iter().position(|&s| rows[s] == row)
        });
        let at = at.unwrap_or(0);
        let opened = stops.get(at).map(|&s| stop_key(&d, rows[s]).to_owned());
        self.pane = Some(Pane {
            rows,
            stops,
            filter: Filter::at(Choice::at(at)),
            typing: false,
            by_alias: false,
            opened,
            before: None,
        });
    }

    /// What the cursor is on, by name: rows move when the diff or the
    /// filter changes. `None` with no pane, or no row.
    fn pane_key(&self) -> Option<String> {
        let (d, p) = (self.diff.as_ref()?, self.pane.as_ref()?);
        let stop = p.stops.get(p.filter.chosen())?;
        Some(stop_key(d, p.rows[*stop]).to_owned())
    }

    /// Build the pane's rows again, with the cursor on `key`: the row in
    /// its place when `key` is gone, the group when it folded the file.
    fn fill_pane(&mut self, key: Option<&str>) {
        let (Some(d), Some(p)) = (self.diff.clone(), self.pane.as_mut()) else {
            return;
        };
        (p.rows, p.stops) = tree_shown(&d, self.open_generated, p.filter.query());
        match key.and_then(|key| stop_of(&d, &p.rows, &p.stops, key)) {
            Some(at) => p.filter.select(at),
            None => p.filter.clamp(p.stops.len()),
        }
    }

    /// Remember the cursor's row for the next time (NEX-246), by its place
    /// in the whole list: only after a move, or Enter (`jumped`). A cursor
    /// that never moved says nothing, and the file in view leads.
    fn keep_pick(&self, jumped: bool) {
        let (Some(d), Some(p), Some(key)) =
            (self.diff.as_ref(), self.pane.as_ref(), self.pane_key())
        else {
            return;
        };
        if !jumped && p.opened.as_deref() == Some(key.as_str()) {
            return;
        }
        let (rows, stops) = tree_shown(d, self.open_generated, "");
        if let Some(at) = stop_of(d, &rows, &stops, &key) {
            let key = stop_key(d, rows[stops[at]]).to_owned();
            self.picks.borrow_mut().keep(self.pr.id.clone(), key, at);
        }
    }

    /// The keys go back to the diff; the filter's text goes.
    fn leave_pane(&mut self) {
        self.keep_pick(false);
        self.pane = None;
    }

    /// Enter in the pane: the diff jumps to the chosen file, or to the
    /// first file of the group, and takes the keys back.
    fn pane_jump(&mut self) {
        let file = self.pane.as_ref().and_then(|p| {
            let d = self.diff.as_ref()?;
            let stop = p.stops.get(p.filter.chosen())?;
            match d.tree[p.rows[*stop]].node {
                TreeNode::File { index, .. } => Some(index),
                _ => d.generated.iter().position(|g| *g),
            }
        });
        let Some(file) = file else {
            return;
        };
        self.keep_pick(true);
        self.pane = None;
        match self.file_place(file) {
            Some(at) => self.top.set(at),
            // NEX-296: `/` folds it.
            None => self.note("no match in that file · esc shows it"),
        }
    }

    /// A key while the pane's name filter has them.
    fn pane_filter_key(&mut self, key: KeyEvent) -> Action {
        let Some(p) = self.pane.as_mut() else {
            return Action::None;
        };
        if key.code == KeyCode::Tab && key.modifiers.is_empty() {
            self.close_pane_filter();
            self.leave_pane();
            return Action::Consumed;
        }
        let (rows, text) = (p.stops.len(), p.filter.query().to_owned());
        match p.filter.key(key, |_| rows) {
            Step::Open if p.filter.query() != text => self.fill_pane(None),
            Step::Open => {}
            Step::Closed(_) => {
                // The old picker's Esc closed it (NEX-298).
                let alias = p.by_alias;
                self.close_pane_filter();
                if alias {
                    self.leave_pane();
                }
            }
            Step::Chosen(Some(_)) => self.pane_jump(),
            Step::Chosen(None) => {}
        }
        Action::Consumed
    }

    /// The input closes and its text goes. The cursor stays on a row the
    /// text chose; with no text, or no row, it goes back to where `/`
    /// found it: each change of the text starts on the first row.
    fn close_pane_filter(&mut self) {
        let chosen = self.pane_key();
        let Some(p) = self.pane.as_mut() else {
            return;
        };
        let kept = if p.filter.query().is_empty() || chosen.is_none() {
            p.before.take()
        } else {
            chosen
        };
        p.typing = false;
        p.filter.clear();
        self.fill_pane(kept.as_deref());
    }

    /// `t` (NEX-258): from `FILES_PANE` columns hide or show the pane, for
    /// the account; below `TREE_BESIDE`, where the tree shows only with
    /// the keys, give it the keys or take them back (NEX-298).
    fn toggle_pane(&mut self) -> Action {
        let w = self.body_w.get();
        if w >= FILES_PANE {
            self.hide_files = !self.hide_files;
            self.said = Some((
                if self.hide_files {
                    "files hidden · t shows them".to_owned()
                } else {
                    "files shown · t hides them".to_owned()
                },
                false,
            ));
            if self.hide_files {
                self.leave_pane();
            }
            return Action::Send(Command::HideDiffFiles(self.hide_files));
        }
        if w >= TREE_BESIDE {
            self.tree = !self.tree;
            if !self.tree {
                self.leave_pane();
            }
        } else if self.pane.is_some() {
            self.leave_pane();
        } else {
            self.focus_pane();
        }
        Action::Consumed
    }

    /// The name filter takes the keys.
    fn filter_names(&mut self, alias: bool) {
        let before = self.pane_key();
        if let Some(p) = self.pane.as_mut() {
            p.typing = true;
            p.by_alias = alias;
            p.before = before;
        }
    }

    /// Entry `index` of the diff's own keys (`Component::run`).
    fn act(&mut self, index: usize, key: KeyEvent) -> Action {
        let page = self.page.get().max(1);
        let half = (page / 2).max(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let picked = self.picked.get().is_some();
        match (index, key.code) {
            (LINES, code) => self.move_line(code == KeyCode::Char('J'), true),
            (SCROLL, code) if picked => {
                self.move_line(matches!(code, KeyCode::Char('j') | KeyCode::Down), false);
            }
            (SIDEWAYS, code) if self.picked_pair() => match code {
                KeyCode::Char('h') => self.pick_side(true),
                KeyCode::Char('l') => self.pick_side(false),
                _ => {}
            },
            (CLEAR, _) if picked => self.picked.set(None),
            (COMMENT, _) if picked => return self.comment_lines(),
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => {
                self.top.set(self.top.get().saturating_sub(1))
            }
            (SCROLL, _) => self.top.set((self.top.get() + 1).min(self.max_top())),
            (HUNK, KeyCode::Char('[')) => self.jump_hunk(false),
            (HUNK, _) => self.jump_hunk(true),
            (FILE, KeyCode::Char('{')) => self.jump_file(false),
            (FILE, _) => self.jump_file(true),
            (PANE, _) => self.focus_pane(),
            (PICK, _) => {
                self.focus_pane();
                self.filter_names(true);
                self.note(F_GOES);
            }
            (TREE, _) => return self.toggle_pane(),
            (COMMITS, _) if self.commit.is_some() => self.leave_commits(),
            // One scope at a time (NEX-299): `C` leaves the change since
            // my review.
            (COMMITS, _) => {
                if self.since.is_some() {
                    self.leave_since();
                }
                return self.enter_commits();
            }
            (SINCE, _) if self.since.is_some() => self.leave_since(),
            (SINCE, _) => return self.enter_since(),
            (STEP, KeyCode::Char('(')) => return self.step_commit(false),
            (STEP, _) => return self.step_commit(true),
            (SPACE | OLD_SPACE, _) => {
                self.hide_space = !self.hide_space;
                self.reshow();
                // The hunks it folds: not those of generated files, which
                // stay folded (review of #369).
                let n = self.diff.as_ref().map_or(0, |d| {
                    d.space_hunks
                        .iter()
                        .filter(|r| {
                            self.hunk_place.get(r).is_some_and(|(_, _, i)| {
                                !d.generated.get(*i).copied().unwrap_or(false)
                            })
                        })
                        .count()
                });
                let hunks = super::status::count(n as u64, "hunk", "hunks");
                let is = if self.hide_space { "hidden" } else { "shown" };
                let what = format!("whitespace-only changes {is} ({hunks})");
                let text = match (index, self.hide_space) {
                    // First, as a narrow header cuts the end.
                    (OLD_SPACE, _) => format!("use _, W goes in the next release · {what}"),
                    (_, true) => format!("{what} · _ shows them"),
                    (_, false) => format!("{what} · _ hides them"),
                };
                self.said = Some((text, false));
                return Action::Send(Command::DiffHideSpace(self.hide_space));
            }
            (UNVIEWED, _) => self.next_unviewed(),
            (MARK, _) => self.mark_file(),
            (UNSEEN, _) => self.next_unseen(),
            (ORDER, _) => {
                let order = self
                    .diff
                    .as_ref()
                    .map(|d| d.order)
                    .unwrap_or_default()
                    .next();
                self.note(&format!("file order: {}", order.label()));
                return Action::Send(Command::DiffOrder {
                    id: self.id().clone(),
                    order,
                });
            }
            (FOLD, _) => self.toggle_generated(),
            (PAGE, KeyCode::PageUp) => self.page_by(false, page),
            (PAGE, KeyCode::Char('u')) if ctrl => self.top.set(self.top.get().saturating_sub(half)),
            (PAGE, KeyCode::Char('d')) if ctrl => {
                self.top.set((self.top.get() + half).min(self.max_top()))
            }
            (PAGE, _) => self.page_by(true, page),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top.set(0),
            // #657: thread text that waited on the last page wraps
            // now, and the end is further down: go there again.
            (ENDS, _) => loop {
                let rows = self.shown().items.len();
                self.top.set(rows.saturating_sub(page).min(self.max_top()));
                self.wrap_near(None);
                if self.shown().items.len() == rows {
                    break;
                }
            },
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (SYNC, _) => {
                if let Some(read) = self.read_versions() {
                    self.error = None;
                    // The header says "updating" until the answer comes.
                    self.current = false;
                    return Action::Send(read);
                }
                // A failed fetch stays said until a new answer (review of
                // #347); `r` asks again, so the header says "updating".
                self.error = None;
                self.current = false;
                return Action::Send(Command::OpenDiff(self.id().clone()));
            }
            (THREAD, KeyCode::Char('p')) => self.jump_thread(false, false),
            (THREAD, _) => self.jump_thread(true, false),
            (OPEN_THREAD, KeyCode::Char('N')) => self.jump_thread(false, true),
            (OPEN_THREAD, _) => self.jump_thread(true, true),
            (UNFOLD, _) => return self.send(Self::enter),
            (ALL_TEXT, _) => self.fold_threads(),
            (MORE, _) => return self.send(Self::more_here),
            (WHOLE, _) => return self.send(Self::toggle_whole),
            (WRAP, _) => {
                self.wrap = !self.wrap;
                self.left = 0;
                self.reshow();
                self.note(if self.wrap {
                    "long lines wrap"
                } else {
                    "long lines are cut; h/l scroll"
                });
                return Action::Send(Command::DiffWrap(self.wrap));
            }
            (LAYOUT, _) => {
                self.mode = self.next_mode();
                self.reshow();
                self.note(match self.mode {
                    Mode::Auto => "split from 160 columns, else unified",
                    Mode::Unified => "unified",
                    Mode::Split => "split",
                });
            }
            (SEARCH, _) => self.search.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => self.end_search(),
            (APPROVE, _) => return self.prepare(WriteKind::Approve, None, None),
            (COMMENT, _) => {
                if self.has_lines() {
                    self.note("for the whole pull request · on a line: J, then c");
                }
                return self.prepare(WriteKind::Comment, None, None);
            }
            (ACT, _) => self.open_menu(),
            (WHY, _) => return self.why(),
            (BROWSE, _) if self.card.is_some() => {
                return match self.card.as_ref().and_then(Card::page) {
                    Some(page) => Action::Send(Command::Browse(page)),
                    None => Action::Consumed,
                };
            }
            (PATH, _) => {
                let Some(i) = self.file_here() else {
                    self.note("no file on screen");
                    return Action::Consumed;
                };
                let path = self.files()[i].path.clone();
                return match gic_core::xray::path::Ask::new(&self.pr.pr_ref.full_name, &path, None)
                {
                    Ok(ask) => Action::Push(Box::new(super::xray_path::PathView::new(ask))),
                    Err(e) => {
                        self.note(&e.to_string());
                        Action::Consumed
                    }
                };
            }
            (BROWSE, _) => return Action::Send(Command::Browse(self.page_here())),
            _ => return Action::None,
        }
        Action::Consumed
    }

    /// A key of `PANE_KEYS`.
    fn run_pane(&mut self, index: usize, key: KeyEvent) -> Action {
        match index {
            PANE_JUMP => self.pane_jump(),
            PANE_NAMES => {
                self.filter_names(false);
                if key.code == KeyCode::Char('f') {
                    self.note(F_GOES);
                }
            }
            // The group and its files end the tree: the group's row keeps
            // its place, and a file that folds away clamps to the group.
            PANE_FOLD => {
                self.toggle_generated();
                self.fill_pane(None);
            }
            PANE_BACK => self.leave_pane(),
            PANE_TREE => return self.toggle_pane(),
            PANE_HUNK => self.note(PANE_NOTE),
            // A move only: nothing of the diff is built again.
            _ => {
                if let Some(p) = self.pane.as_mut() {
                    p.filter.step(&key, p.stops.len());
                }
            }
        }
        Action::Consumed
    }

    /// Syntax colour for the lines of one file, in the order of its rows.
    /// All lines or none: one file never mixes coloured lines with plain
    /// ones (NEX-155).
    fn set_colours(&mut self, path: &str, lines: &[LineColours]) {
        let Some(d) = self.diff.clone() else {
            return;
        };
        let Some(i) = d.files().iter().position(|f| f.path == path) else {
            return;
        };
        self.coloured.insert(path.to_owned());
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let rows = d.rows[start..end]
            .iter()
            .enumerate()
            .filter_map(|(at, r)| match r {
                Row::Line(l) => Some((start + at, l)),
                _ => None,
            });
        let mut painted = Vec::new();
        let mut lines = lines.iter();
        for (at, l) in rows {
            let paint = lines
                .next()
                .and_then(Option::as_deref)
                .and_then(|runs| paint(&l.raw, &l.text, runs));
            match paint {
                Some(p) => painted.push((at, p)),
                None if l.kind == LineKind::NoNewline => {}
                None => return,
            }
        }
        for (at, p) in painted {
            if let Some(slot) = self.paint.get_mut(at) {
                *slot = Some(p);
            }
        }
    }

    /// What has been seen (NEX-258, founder 2026-11-02): files whose
    /// every hunk was on screen, of the files with hunks, and changed
    /// lines; then the short form for a narrow header, files only
    /// (`0/3 seen`, NEX-285). `None`: no hunk to see.
    fn seen_summary(&self) -> Option<(String, String)> {
        let (files_done, files, done, all) = self.seen_counts()?;
        Some((
            format!(
                "{files_done} of {} seen here · {done} of {all} lines",
                super::status::count(files as u64, "file", "files")
            ),
            format!("{files_done}/{files} seen here"),
        ))
    }

    /// Files seen whole, files with hunks, and changed lines seen of all
    /// (NEX-258). `None`: no hunk to see.
    fn seen_counts(&self) -> Option<(usize, usize, u64, u64)> {
        if self.hunk_ids.is_empty() {
            return None;
        }
        let seen = self.seen.borrow();
        let mut per_file: BTreeMap<usize, (usize, usize)> = BTreeMap::new();
        let (mut done, mut all) = (0u64, 0u64);
        for h in &self.hunk_ids {
            let hit = seen.contains(&h.hash);
            let c = per_file.entry(h.file).or_default();
            c.0 += usize::from(hit);
            c.1 += 1;
            let n = u64::from(h.changed);
            done += if hit { n } else { 0 };
            all += n;
        }
        let files_done = per_file.values().filter(|(d, a)| d == a).count();
        Some((files_done, per_file.len(), done, all))
    }

    /// The header in commit steps (NEX-258): the commit's place, its
    /// short oid, headline, author, age and size; a merge says why its
    /// files are not shown. Threads of other commits are counted: none is
    /// hidden for good.
    fn commit_header(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let c = self.commit.as_ref()?;
        let step = c.steps.get(c.at?)?;
        let t = ctx.theme;
        let short: String = step.oid.chars().take(7).collect();
        let mut spans = vec![
            Span::styled(
                // GitHub lists the first 250 commits: the count says so.
                if c.total > c.steps.len() as u64 {
                    format!(" commit {}/{} of {} ", c.at? + 1, c.steps.len(), c.total)
                } else {
                    format!(" commit {}/{} ", c.at? + 1, c.steps.len())
                },
                t.accent,
            ),
            Span::styled(format!("{short} "), t.muted),
            Span::styled(clean(&step.headline), t.body),
        ];
        let files = step.files.map_or_else(
            || "files not counted".to_owned(),
            |n| super::status::count(n, "file", "files"),
        );
        if step.merge {
            spans.push(Span::styled(
                format!(" · a merge, {files} not shown: mostly the base's changes · ( ) skip it"),
                t.muted,
            ));
        } else {
            let who = super::text::author(
                step.author.as_deref(),
                gic_proto::AuthorKind::Unknown,
                // It can be a git name, who the viewer never is.
                None,
            );
            spans.push(Span::styled(
                format!(
                    " · {who} · {} ago · {files} ",
                    crate::format::age(ctx.now_ms, step.at_ms)
                ),
                t.muted,
            ));
            spans.push(Span::styled(format!("+{}", step.additions), t.added));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                format!("{}{}", t.icons.minus, step.deletions),
                t.removed,
            ));
        }
        // The threads this commit's diff holds; the rest show in the
        // whole PR (review of #370: a thread's commit is the head when it
        // was written, which need not touch its file).
        let here: usize = self.file_threads.iter().sum();
        let elsewhere = self.list.len().saturating_sub(here);
        if elsewhere > 0 {
            spans.push(Span::styled(
                format!(
                    " · {} not in this commit",
                    super::status::count(elsewhere as u64, "thread", "threads")
                ),
                t.muted,
            ));
        }
        // The next commit on its way: near the place, so a narrow line
        // keeps it.
        if c.reading {
            spans.insert(
                1,
                Span::styled(format!("reading{} · ", t.icons.ellipsis), t.muted),
            );
        }
        spans.extend(self.moves_note(t));
        Some(Line::from(spans))
    }

    /// Where the change since my review starts, in words (NEX-299).
    fn since_words(start: Start, now_ms: i64) -> String {
        match start {
            Start::Review => "since your review".to_owned(),
            Start::Looked { at_ms } => {
                format!("since you looked {} ago", crate::format::age(now_ms, at_ms))
            }
        }
    }

    /// The header while the rows show the change since my review
    /// (NEX-299, doc 41 P2.2): where it starts, the two heads and what
    /// GitHub said came between, how the heads relate, the files and
    /// lines, and the key back. Threads not in the range are counted.
    fn since_header(&self, ctx: &Ctx<'_>, pane: bool) -> Option<Line<'static>> {
        use gic_core::xray::compare::How;
        let s = self.since.as_ref()?;
        let how = s.how?;
        let d = &self.diff.as_ref()?.diff;
        let t = ctx.theme;
        let short = |o: &str| o.chars().take(7).collect::<String>();
        let mut range = format!("{}..{}", short(&s.from), short(&s.to));
        // GitHub has no event for a plain push: commits are counted, and
        // force pushes (as `:next` says them, NEX-261).
        match s.pushes {
            Some(p) if p.force_pushes > 0 => {
                let times = if p.force_pushes == 1 { "time" } else { "times" };
                range.push_str(&format!(", force-pushed {} {times}", p.force_pushes));
            }
            Some(p) => {
                if let Some(n) = p.commits {
                    range.push_str(&format!(
                        ", {}",
                        super::status::count(n, "commit", "commits")
                    ));
                }
            }
            None => {}
        }
        let mut spans = vec![
            Span::styled(format!(" {} ", self.pr.pr_ref), t.body),
            Span::styled(
                format!("· {} ({range}) ", Self::since_words(s.start, ctx.now_ms)),
                t.accent,
            ),
        ];
        // A patch of patches: the PR's own change at each head.
        match how {
            How::Rewritten => spans.push(Span::styled("· history rewritten ", t.muted)),
            How::NewBase => spans.push(Span::styled("· new base ", t.muted)),
            How::Pushed | How::BaseNotKnown => {}
        }
        if !pane {
            let (adds, dels) = d
                .files
                .iter()
                .fold((0, 0), |(a, r), f| (a + f.additions, r + f.deletions));
            spans.extend([
                Span::raw(format!(
                    "· {} · ",
                    super::status::count(d.files_total, "file", "files")
                )),
                Span::styled(format!("+{adds}"), t.added),
                Span::raw(" "),
                Span::styled(format!("{}{dels} ", t.icons.minus), t.removed),
            ]);
        }
        if !d.complete() {
            spans.push(Span::styled(
                format!("· first {} files; more not listed ", d.files.len()),
                t.warn,
            ));
        }
        // The marks `V` set that wait (NEX-297): the pane says them when
        // it shows.
        if let Some(text) = self.to_send().filter(|_| !pane) {
            spans.push(Span::styled(format!("· {text} "), t.pending));
        }
        spans.push(Span::styled("· i whole PR", t.muted));
        let here: usize = self.file_threads.iter().sum();
        let elsewhere = self.list.len().saturating_sub(here);
        if elsewhere > 0 {
            spans.push(Span::styled(
                format!(
                    " · {} not in this range",
                    super::status::count(elsewhere as u64, "thread", "threads")
                ),
                t.muted,
            ));
        }
        // A push came after `i`: the range ends at an older head.
        if s.pr
            .as_ref()
            .is_some_and(|(pr, current)| !current || pr.diff.head_oid != s.to)
        {
            spans.push(Span::styled(" · the PR has moved", t.warn));
        }
        spans.extend(self.moves_note(t));
        Some(Line::from(spans))
    }

    fn header_line(&self, ctx: &Ctx<'_>, cols: usize, pane: bool) -> Line<'static> {
        if let Some(v) = &self.versions {
            return self.versions_header(v, ctx);
        }
        if let Some(line) = self.commit_header(ctx) {
            return line;
        }
        if let Some(line) = self.since_header(ctx, pane) {
            return line;
        }
        let t = ctx.theme;
        let Some(d) = self.diff.as_ref().map(|d| &d.diff) else {
            return match &self.error {
                Some(e) => super::form::failed(e, t),
                None => super::form::waiting(
                    &self.wait,
                    &format!("the diff of {}", self.pr.pr_ref),
                    ctx,
                ),
            };
        };
        let (adds, dels) = d
            .files
            .iter()
            .fold((0, 0), |(a, r), f| (a + f.additions, r + f.deletions));
        let head: String = d.head_oid.chars().take(7).collect();
        // With the files pane beside it, the pane holds the files, their
        // counts and their Viewed marks (NEX-258).
        let mut spans = vec![Span::styled(format!(" {} ", self.pr.pr_ref), t.body)];
        // `i` could not tell the change (NEX-299): the whole PR shows, and
        // the header says why, near the start.
        if let Some(s) = self.since.as_ref()
            && let Some(why) = s.not_known
        {
            spans.push(Span::styled(
                format!(
                    "· {}: not known ({}) ",
                    Self::since_words(s.start, ctx.now_ms),
                    why.words()
                ),
                t.warn,
            ));
        }
        // NEX-296: an applied `/` filter takes the place of the counts, as
        // in the list: what it hides is always counted.
        let filtering = self.search.as_ref().filter(|q| q.shown() && !q.editing());
        if let Some(q) = filtering {
            spans.push(Span::raw("· "));
            spans.extend(q.chips_with(t, &self.search_words(t)));
        } else if !pane {
            spans.extend([
                Span::raw(format!(
                    "· {} {} · ",
                    d.files_total,
                    if d.files_total == 1 { "file" } else { "files" }
                )),
                Span::styled(format!("+{adds}"), t.added),
                Span::raw(" "),
                Span::styled(format!("{}{dels}", t.icons.minus), t.removed),
                Span::raw(" "),
            ]);
        }
        spans.push(Span::styled(format!("· on {head}"), t.muted));
        let viewed_at = spans.len() - 1;

        if !d.complete() {
            spans.push(Span::styled(
                format!(
                    " · GitHub lists {} of {} files",
                    d.files.len(),
                    d.files_total
                ),
                t.warn,
            ));
        }
        // GitHub's Viewed marks (NEX-156): only when they are for this
        // head. A file without a mark is not known, never "unviewed".
        // Before the head: a narrow header keeps it.
        // First the marks `V` set that wait (NEX-297), also when GitHub's
        // are not known or `/` filters: what leaves is always said.
        let mut marks = Vec::new();
        if let Some(text) = self.to_send().filter(|_| !pane) {
            marks.push(Span::styled(format!("· {text} "), t.pending));
        }
        if let Some(m) = self.marks_said()
            && !pane
            && filtering.is_none()
        {
            let used: usize = (spans[..viewed_at].iter().chain(&marks))
                .map(|s| width(&s.content))
                .sum();
            let count = format!("{}/{}", m.viewed, m.files);
            let (words, age) = m.said(&count, cols.saturating_sub(used + 2), ctx.now_ms);
            marks.push(Span::raw(format!("· {words} ")));
            marks.extend(age.map(|a| Span::styled(format!("{a} "), t.warn)));
        }
        spans.splice(viewed_at..viewed_at, marks);
        if let Some(e) = &self.viewed_error {
            spans.push(Span::styled(
                format!(" · viewed marks not read: {}", clean(e)),
                t.warn,
            ));
        }
        if let Some(e) = self.colour_error.as_ref().filter(|_| t.syntax) {
            spans.push(Span::styled(
                format!(" · no syntax colour: {}", clean(e)),
                t.warn,
            ));
        }
        // NEX-300: nothing was checked. A partial check is said last,
        // where it fits: each file it left out says it too.
        let moves = self.moves_note(t);
        let partial = self
            .diff
            .as_ref()
            .is_some_and(|d| d.moves.checked == Checked::Partial);
        if !partial {
            spans.extend(moves.clone());
        }
        // The header says it failed; here is why. A moved PR: the diff on
        // screen is of an older head, so it may be untrue.
        if let Some(e) = &self.error {
            spans.push(Span::styled(
                format!(
                    " · {} {}: {}",
                    t.icons.bad,
                    super::status::SYNC_FAILED,
                    clean(e)
                ),
                t.alert,
            ));
        } else if !self.current {
            spans.push(Span::styled(" · the PR has moved", t.warn));
        }
        // How the lines show (NEX-177), last: a narrow header cuts it
        // before any warning above.
        let split = self.shown().split;
        let layout = match (self.mode, split) {
            (Mode::Auto, true) => "split (auto)",
            (Mode::Auto, false) => "unified (auto)",
            (_, true) => "split",
            (_, false) => "unified",
        };
        let cut = if self.wrap { "" } else { ", lines cut" };
        let layout_at = spans.len();
        spans.push(Span::styled(format!(" · {layout}{cut}"), t.muted));
        // `C` asked for the commits and none shows yet (NEX-258).
        if self.commit.as_ref().is_some_and(|c| c.at.is_none()) {
            spans.push(Span::styled(
                format!(" · reading the commits{}", t.icons.ellipsis),
                t.muted,
            ));
        }
        // `i` asked and no answer yet (NEX-299).
        if let Some(s) = self.since.as_ref().filter(|s| s.reading) {
            spans.push(Span::styled(
                format!(
                    " · reading the change {}{}",
                    Self::since_words(s.start, ctx.now_ms),
                    t.icons.ellipsis
                ),
                t.muted,
            ));
        }
        // What has been seen, at the right edge when it fits.
        if let Some((seen, short)) = self.seen_summary() {
            let used = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
            let right = format!("{seen} ");
            let note = moves.filter(|_| partial);
            let note_w = note.as_ref().map_or(0, |n| width(&n.content));
            match cols.checked_sub(used(&spans) + width(&right)) {
                Some(mut gap) if gap >= 2 => {
                    if gap >= note_w + 2 {
                        spans.extend(note);
                        gap -= note_w;
                    }
                    spans.push(Span::raw(" ".repeat(gap)));
                    spans.push(Span::styled(right, t.muted));
                }
                // Else the short form before the layout word (NEX-285).
                // The parts from it on show whole or not at all: never a
                // cut word or a bare ` · ` at the edge.
                _ => {
                    spans.insert(layout_at, Span::styled(format!(" · {short}"), t.muted));
                    let whole = spans.len();
                    while spans.len() > layout_at && used(&spans) > cols {
                        spans.pop();
                    }
                    if spans.len() == whole && used(&spans) + note_w <= cols {
                        spans.extend(note);
                    }
                }
            }
        } else if partial {
            spans.extend(moves);
        }
        Line::from(spans)
    }

    /// A versions diff's header (NEX-233): the PR, the two versions, the
    /// counts of the file in view when it has lines, and the heads. After
    /// a rebase (NEX-247): the size of the PR's own change at each
    /// version, and what the outer marks say. While files are read, how
    /// many are (NEX-347).
    fn versions_header(&self, v: &Versions, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let range = self.range_label().unwrap_or_default();
        let mut spans = vec![Span::styled(
            format!(" {} · {range} ", self.pr.pr_ref),
            t.body,
        )];
        let short = |o: &str| o.chars().take(7).collect::<String>();
        // How far the files are read (NEX-347), and the budget: first, so
        // a narrow screen keeps them.
        if let Some(w) = &self.compared {
            let n = w.files.len();
            let done = w.files.iter().filter(|f| !f.waiting).count();
            if w.reading {
                spans.push(Span::styled(
                    format!("· {done} of {n} files read{} ", t.icons.ellipsis),
                    t.muted,
                ));
            }
            if w.budget_reached {
                spans.push(Span::styled("· budget reached: r reads on ", t.warn));
            }
        }
        let here = self
            .diff
            .as_ref()
            .map(|_| self.file_at(self.top.get()).unwrap_or(0));
        let read = here.filter(|&i| !self.waiting(i));
        match (
            read.and_then(|i| self.files().get(i)),
            read.and_then(|i| self.kind_of(i)),
        ) {
            (Some(_), Some(Kind::Changes { own })) => {
                if let Some(o) = own {
                    spans.push(Span::raw("· own change "));
                    spans.push(Span::styled(format!("+{}", o.now.additions), t.added));
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(
                        format!("{}{}", t.icons.minus, o.now.deletions),
                        t.removed,
                    ));
                    spans.push(Span::raw(format!(" {} ", was(o.was, t.icons.minus))));
                }
                // The marks' legend only over lines (review of #294): a
                // note's facts come first.
                let lines = self.diff.as_ref().zip(read).is_some_and(|(d, i)| {
                    let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
                    d.rows[d.file_rows[i]..end]
                        .iter()
                        .any(|r| matches!(r, Row::Line(_)))
                });
                let legend = if lines { "· + new, - dropped " } else { "" };
                spans.push(Span::styled(
                    format!("{legend}· {}..{} · base moved", short(&v.a), short(&v.b)),
                    t.muted,
                ));
            }
            (Some(f), _) => {
                if f.patch.is_some() {
                    spans.push(Span::raw("· "));
                    spans.push(Span::styled(format!("+{}", f.additions), t.added));
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(
                        format!("{}{}", t.icons.minus, f.deletions),
                        t.removed,
                    ));
                    spans.push(Span::raw(" "));
                }
                spans.push(Span::styled(
                    format!("· {}..{} · same base", short(&v.a), short(&v.b)),
                    t.muted,
                ));
            }
            (None, _) if self.diff.is_none() && self.error.is_none() => {
                let what = format!("the lines of {}", clean(&v.path));
                spans.push(Span::styled(
                    super::form::waiting_part(&self.wait, &what, ctx),
                    t.muted,
                ));
            }
            (None, _) => spans.push(Span::styled(
                format!("· {}..{}", short(&v.a), short(&v.b)),
                t.muted,
            )),
        }

        if let Some(e) = &self.error {
            spans.push(Span::styled(
                format!(" · {} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        let colour_error = read
            .and_then(|i| self.compared.as_ref()?.files.get(i)?.colour_error.as_ref())
            .or(self.colour_error.as_ref());
        if let Some(e) = colour_error.filter(|_| t.syntax) {
            spans.push(Span::styled(
                format!(" · no syntax colour: {}", clean(e)),
                t.warn,
            ));
        }
        let split = self.shown().split;
        let layout = match (self.mode, split) {
            (Mode::Auto, true) => "split (auto)",
            (Mode::Auto, false) => "unified (auto)",
            (_, true) => "split",
            (_, false) => "unified",
        };
        let cut = if self.wrap { "" } else { ", lines cut" };
        spans.push(Span::styled(format!(" · {layout}{cut}"), t.muted));
        spans.extend(self.moves_note(t));
        Line::from(spans)
    }

    /// Row `at` of the scroll.
    fn row_line(
        &self,
        at: usize,
        row: &Row,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
        shown: &Shown,
    ) -> Line<'static> {
        let t = ctx.theme;
        let starts = &shown.starts;
        match row {
            Row::File(i) => {
                let hidden = shown.file_hidden.get(*i).copied().unwrap_or(0);
                self.file_line(*i, ctx, cols, hidden)
            }
            Row::Generated(n) => {
                let files = if *n == 1 { "file" } else { "files" };
                let (is, does) = if self.open_generated {
                    ("shown", "folds them")
                } else {
                    ("folded", "shows them")
                };
                let text = format!("{n} generated {files} {is}");
                super::form::says(&text, &[(KEYS[FOLD].hint, does)], t)
            }
            Row::Folded => super::form::says("generated file, folded", &[], t),
            // A file of a versions diff not read yet (NEX-347).
            Row::Note(_) if self.file_of_row(at).is_some_and(|i| self.waiting(i)) => Line::styled(
                format!(
                    "  {}",
                    super::status::reading("this file", t.icons.ellipsis)
                ),
                t.muted,
            ),
            Row::Note(text) => {
                let mut spans = super::form::says(text, &[], t).spans;
                // NEX-300: lines GitHub counts and gic does not have.
                let counted = self.file_of_row(at).is_some_and(|i| {
                    self.versions.is_none()
                        && self
                            .files()
                            .get(i)
                            .is_some_and(|f| f.patch.is_none() && f.additions + f.deletions > 0)
                        && self.diff.as_ref().is_some_and(|d| !d.generated[i])
                });
                if counted && !self.narrowed() {
                    spans.push(Span::styled(" · not checked for moves", t.muted));
                }
                Line::from(spans)
            }
            // A head `/` folds (NEX-296) does not say what is hidden
            // around it: its match does.
            Row::Hunk(h) => match self.hunk_gap.get(&at) {
                Some(&g) if !self.search_folds(Item::Row(at)) => self.gap_line(g, ctx, num_w),
                _ => self.hunk_head(at, h, Vec::new(), true, ctx, num_w),
            },
            Row::Line(_) => self.line_row(&self.drawn(at), 0, ctx, num_w, cols, starts),
        }
    }

    /// The row before a hunk (NEX-206, NEX-258): how many unchanged lines
    /// are hidden above it, then the hunk's head. The tail's row says how
    /// many lines follow the last hunk.
    fn gap_line(&self, g: usize, ctx: &Ctx<'_>, num_w: usize) -> Line<'static> {
        let t = ctx.theme;
        let gap = &self.gaps[g];
        let mut lead = Vec::new();
        if let Some(n) = self.hidden(g).filter(|n| *n > 0) {
            let lines = if n == 1 { "line" } else { "lines" };
            lead.push(Span::styled(
                format!("{} {n} unchanged {lines}", t.icons.ellipsis),
                t.muted,
            ));
        }
        match gap.hunk.and_then(|r| self.row_at(r).map(|row| (r, row))) {
            Some((r, Row::Hunk(h))) => self.hunk_head(r, h, lead, true, ctx, num_w),
            // The tail: only what is hidden after the last hunk.
            _ => {
                let indent = " ".repeat(text_indent(num_w).saturating_sub(2));
                let mut spans = vec![Span::raw(indent)];
                spans.extend(lead);
                Line::from(spans)
            }
        }
    }

    /// A hunk's head (NEX-258), never a raw `@@`: `lines 82–86 · hunk
    /// 1/2` in the faint tone, then GitHub's section (the function) in
    /// the hunk tone. `lead` (what is hidden above) comes first. A hunk
    /// that only removes names its old lines. A head that does not parse
    /// shows as the host sent it. `mark`: it ends with its seen mark.
    fn hunk_head(
        &self,
        r: usize,
        h: &str,
        lead: Vec<Span<'static>>,
        mark: bool,
        ctx: &Ctx<'_>,
        num_w: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        let Some(span) = HunkSpan::of(h) else {
            let mut spans = vec![Span::styled(" ", t.hunk)];
            spans.extend(self.marked(clean(h), t.hunk, t));
            return Line::from(spans);
        };
        let indent = " ".repeat(text_indent(num_w).saturating_sub(2));
        let count = |n: u32| format!("{n} {}", if n == 1 { "line" } else { "lines" });
        let place = self.hunk_place.get(&r).copied();
        // "new file" only for a file GitHub calls added: an empty file
        // that gets lines also has `-0,0`.
        let status = place
            .and_then(|(_, _, i)| self.files().get(i))
            .map(|f| &f.status);
        let mut words = match status {
            Some(FileStatus::Added) if span.old_len == 0 => {
                format!("new file · {}", count(span.new_len))
            }
            Some(FileStatus::Removed) if span.new_len == 0 => {
                format!("removed file · {}", count(span.old_len))
            }
            _ if span.new_len > 0 => line_words(span.new_start, span.new_len),
            _ => format!(
                "removed {}",
                line_words(span.old_start, span.old_len.max(1))
            ),
        };
        if let Some((k, of, _)) = place.filter(|(_, of, _)| *of > 1) {
            words.push_str(&format!(" · hunk {}/{of}", k + 1));
        }
        let mut spans = vec![Span::raw(indent)];
        if !lead.is_empty() {
            spans.extend(lead);
            spans.push(Span::styled(" · ", t.faint));
        }
        spans.push(Span::styled(words, t.faint));
        let section = clean(&span.section);
        if !section.is_empty() {
            spans.push(Span::styled(" · ", t.faint));
            spans.extend(self.marked(section, t.muted, t));
        }
        // NEX-258: its changes only touch whitespace; folded while `_`
        // hides them.
        if self
            .diff
            .as_ref()
            .is_some_and(|d| d.space_hunks.binary_search(&r).is_ok())
        {
            spans.push(Span::styled(
                if self.hide_space {
                    " · whitespace only, hidden (_ shows)"
                } else {
                    " · whitespace only"
                },
                t.muted,
            ));
        }
        // NEX-296: `/` folds a hunk with no match to its head.
        if self.found().is_some_and(|f| !f.has_hunk(r)) {
            spans.push(Span::styled(" · no match, folded", t.muted));
        }
        match self.hunk_seen(r).filter(|_| mark) {
            Some(true) => spans.push(Span::styled(format!(" · {} seen", t.icons.ok), t.faint)),
            Some(false) => spans.push(Span::styled(
                format!(" · {} not seen", t.icons.expected),
                t.accent,
            )),
            None => {}
        }
        Line::from(spans)
    }

    /// The head of a block that moved (NEX-300, founder 2026-11-03: D7),
    /// before its first line: its lines, then where it came from (its new
    /// place) or went (its old one), how much its indent grew and how many
    /// lines changed in it.
    fn moved_line(&self, r: usize, ctx: &Ctx<'_>, num_w: usize, cols: usize) -> Line<'static> {
        let t = ctx.theme;
        let Some((d, Row::Line(l))) = self.diff.as_ref().zip(self.row_at(r)) else {
            return Line::default();
        };
        let Some(m) = l.moved.and_then(|k| d.moves.list.get(k)) else {
            return Line::default();
        };
        let (here, there, way) = if l.kind == LineKind::Added {
            (m.new, m.old, "from")
        } else {
            (m.old, m.new, "to")
        };
        let range = |s: gic_core::diff::moves::Side| match s.last {
            last if last == s.first => s.first.to_string(),
            last => format!("{}-{last}", s.first),
        };
        let lines = |s: gic_core::diff::moves::Side| {
            let what = if s.last == s.first { "line" } else { "lines" };
            format!("{what} {}", range(s))
        };
        let lead = format!(
            "{}{} · ",
            " ".repeat(text_indent(num_w).saturating_sub(2 + HUNK_RAIL)),
            lines(here)
        );
        let mut tail = String::new();
        if m.indent != 0 {
            let sign = if m.indent > 0 { "+" } else { t.icons.minus };
            tail.push_str(&format!(" · indent {sign}{}", m.indent.abs()));
        }
        if m.changed > 0 {
            let lines = super::status::count(m.changed as u64, "line", "lines");
            tail.push_str(&format!(" · {lines} changed in it"));
        }
        let words = if here.file == there.file {
            format!("{} moved {way} {}", t.icons.moved, lines(there))
        } else {
            // A removed line's file had its old name. The path is host
            // text: `fit_middle` cleans it.
            let path = d.files().get(there.file).map_or("", |f| match way {
                "from" => f.previous_path.as_deref().unwrap_or(&f.path),
                _ => &f.path,
            });
            let words = format!("{} moved {way} ", t.icons.moved);
            let place = format!(" {}", range(there));
            let used = width(&lead) + width(&words) + width(&place) + width(&tail);
            let path = fit_middle(path, cols.saturating_sub(used).max(8), t.icons.ellipsis);
            format!("{words}{path}{place}")
        };
        Line::from(vec![
            Span::styled(lead, t.faint),
            Span::styled(words, t.new),
            Span::styled(tail, t.muted),
        ])
    }

    /// What was not checked for moves (NEX-300), for the header: never
    /// that nothing moved.
    fn moves_note(&self, t: &crate::theme::Theme) -> Option<Span<'static>> {
        let words = match self.diff.as_ref()?.moves.checked {
            Checked::All | Checked::No => return None,
            Checked::Partial => " · moves partial",
            Checked::TooLarge => " · moves not checked (too large)",
        };
        Some(Span::styled(words, t.warn))
    }

    /// The last row while `/` filters (NEX-296): how many files have no
    /// match, and apart how many have no lines to search, as a file
    /// header's rule.
    fn no_match_line(
        &self,
        (none, no_lines): (usize, usize),
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        let files = |n: usize| match n {
            1 => "1 file has".to_owned(),
            n => format!("{n} files have"),
        };
        let words = match (none, no_lines) {
            (n, 0) => format!("{} no match, folded", files(n)),
            (0, n) => format!("{} no lines to search, folded", files(n)),
            (a, b) => format!("{} no match, {b} no lines to search, folded", files(a)),
        };
        let hint = format!(" · {} shows them ", KEYS[CLEAR].hint);
        let lead = format!("{} ", t.icons.rule);
        let fill = cols.saturating_sub(width(&lead) + width(&words) + width(&hint));
        Line::from(vec![
            Span::styled(lead, t.rule),
            Span::styled(words, t.muted),
            Span::styled(hint, t.faint),
            Span::styled(t.icons.rule.repeat(fill), t.rule),
        ])
    }

    /// The current hunk's head while it is above the screen (NEX-295,
    /// D1): its words without the seen mark, as the founder's mockup,
    /// then how many of its lines are above.
    fn sticky_head(&self, r: usize, above: u32, ctx: &Ctx<'_>, num_w: usize) -> Line<'static> {
        let t = ctx.theme;
        let Some(Row::Hunk(h)) = self.row_at(r) else {
            return Line::default();
        };
        let mut line = self.hunk_head(r, h, Vec::new(), false, ctx, num_w);
        if above > 0 {
            let lines = if above == 1 { "line" } else { "lines" };
            line.spans
                .push(Span::styled(format!(" · {above} {lines} above"), t.faint));
        }
        line
    }

    /// The words of hunk `r`'s head that name its lines, and those lines
    /// on GitHub (NEX-301): the file at the commit the diff is of. None
    /// for a hunk that only removes, or of a patch of patches, whose
    /// numbers are not the file's.
    fn lines_link(&self, r: usize) -> Option<(String, Page)> {
        let d = self.diff.as_ref()?;
        let (Row::Hunk(h), Row::Line(first)) = (self.row_at(r)?, self.row_at(r + 1)?) else {
            return None;
        };
        let span = HunkSpan::of(h).filter(|s| s.new_len > 0 && first.inner.is_none())?;
        let (_, _, i) = *self.hunk_place.get(&r)?;
        let page = Page::Blob {
            repo: self.pr.pr_ref.full_name.clone(),
            oid: d.diff.head_oid.clone(),
            path: self.files().get(i)?.path.clone(),
            lines: (span.new_start, span.new_end()),
        };
        Some((line_words(span.new_start, span.new_len), page))
    }

    /// The author of comment `c` of thread `k`, as its row says it, and
    /// the comment on GitHub (NEX-301).
    fn comment_link(&self, k: usize, c: usize, me: Option<&str>) -> Option<(String, Page)> {
        let comment = self.list.get(k)?.comments.get(c)?;
        let page = Page::Comment {
            repo: self.pr.pr_ref.full_name.clone(),
            number: self.pr.pr_ref.number,
            comment: comment.db_id,
        };
        Some((comment_author(comment, me), page))
    }

    /// Diff row `r`.
    fn row_at(&self, r: usize) -> Option<&Row> {
        self.diff.as_ref()?.rows.get(r)
    }

    /// What diff row `at` draws; a row that is not a line draws nothing.
    fn drawn(&self, at: usize) -> Drawn<'_> {
        let paint = self.paint.get(at).and_then(Option::as_deref);
        match self.diff.as_ref().map(|d| &d.rows[at]) {
            Some(Row::Line(l)) => {
                let space = self.hide_space && l.space_only;
                let moved = l.moved.is_some();
                Drawn {
                    at: At::Row(at),
                    text: &l.text,
                    changed: if space { &[] } else { &l.changed },
                    paint,
                    kind: l.kind,
                    old: l.old,
                    new: l.new,
                    thread: self.threads.contains(&at),
                    hidden_chars: l.hidden_chars > 0,
                    inner: l.inner,
                    space,
                    moved,
                    found: self.found().map_or(&[], |f| f.marks_of(at)),
                }
            }
            _ => Drawn {
                at: At::Row(at),
                text: "",
                changed: &[],
                paint: None,
                kind: LineKind::Context,
                old: None,
                new: None,
                thread: false,
                hidden_chars: false,
                inner: None,
                space: false,
                moved: false,
                found: &[],
            },
        }
    }

    /// What line `n` of gap `g`'s file draws (NEX-206): an unchanged line,
    /// numbered on both sides.
    fn drawn_ctx(&self, g: usize, n: u32) -> Option<Drawn<'_>> {
        let gap = &self.gaps[g];
        let text = self.text_of(gap.file)?;
        let at = n as usize - 1;
        let old = u32::try_from(i64::from(n) + gap.offset).ok();
        Some(Drawn {
            at: At::Ctx(gap.file, n),
            text: text.lines.get(at)?,
            changed: &[],
            paint: text
                .paint
                .as_ref()
                .and_then(|p| p.get(at))
                .map(Vec::as_slice),
            kind: LineKind::Context,
            old,
            new: Some(n),
            thread: false,
            hidden_chars: text.hidden_chars.get(at).is_some_and(|n| *n > 0),
            inner: None,
            space: false,
            moved: false,
            found: &[],
        })
    }

    /// A line in the unified view, or piece `piece` of it when long lines
    /// wrap (NEX-177): the rest of a line has no numbers, and the wrap mark
    /// in place of the sign.
    fn line_row(
        &self,
        l: &Drawn<'_>,
        piece: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
        starts: &Starts,
    ) -> Line<'static> {
        let t = ctx.theme;
        let (mark, style, numbers) = drawn_style(l, t);
        let num = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
        let room = cols.saturating_sub(text_indent(num_w));
        let mut spans = if piece == 0 {
            let mut lead = vec![
                gutter(Some(l), t),
                Span::styled(
                    format!("{:>num_w$} {:>num_w$} ", num(l.old), num(l.new)),
                    numbers,
                ),
            ];
            lead.extend(sign(l, mark, style, t));
            lead
        } else {
            vec![
                Span::raw(" ".repeat(1 + 2 * num_w + 2)),
                Span::styled(format!("{} ", t.icons.wrapped), t.muted),
            ]
        };
        let at_starts = starts.get(&(l.at, room)).map(Vec::as_slice);
        spans.extend(self.code(l, piece, room, ctx, at_starts));
        Line::from(spans)
    }

    /// A row of the split view (NEX-177): the old side's line, a bar, the
    /// new side's line; piece `piece` of each when long lines wrap. A side
    /// with no line, or with fewer pieces, is blank. `same`: one unchanged
    /// line on both sides.
    #[allow(clippy::too_many_arguments)]
    fn pair_row(
        &self,
        old: Option<&Drawn<'_>>,
        new: Option<&Drawn<'_>>,
        same: bool,
        piece: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
        starts: &Starts,
    ) -> Line<'static> {
        let t = ctx.theme;
        let (left, right) = side_width(cols);
        // A line's mark sits beside the side its line is on.
        let mark = |l: Option<&Drawn<'_>>| {
            if piece == 0 {
                gutter(l, t)
            } else {
                Span::raw(" ")
            }
        };
        // A context line is on both sides: its mark once, on the left.
        let new_mark = if same { Span::raw(" ") } else { mark(new) };
        let mut spans = vec![mark(old)];
        spans.extend(self.side(old, false, piece, left, ctx, num_w, starts));
        spans.push(Span::styled(t.icons.border.vertical_left, t.muted));
        spans.push(new_mark);
        spans.extend(self.side(new, true, piece, right, ctx, num_w, starts));
        Line::from(spans)
    }

    /// One side of a split row, `cols` wide: the old side shows the old
    /// line number, the new side the new one.
    #[allow(clippy::too_many_arguments)]
    fn side(
        &self,
        line: Option<&Drawn<'_>>,
        new_side: bool,
        piece: usize,
        cols: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        starts: &Starts,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let room = cols.saturating_sub(side_indent(num_w));
        let blank = vec![Span::raw(" ".repeat(cols))];
        let Some(l) = line else {
            return blank;
        };
        let at_starts = starts.get(&(l.at, room)).map(Vec::as_slice);
        // A side with fewer rows than its pair is blank below them. A
        // measured line has its starts; any other is counted without
        // measuring.
        if piece > 0 {
            let rows = match at_starts {
                Some(s) => s.len().min(WRAP_ROWS),
                None => match Pieces::of(l.text, room) {
                    Pieces::Rows(n) => n,
                    Pieces::Measured(_) => 1,
                },
            };
            if !self.wrap || piece >= rows {
                return blank;
            }
        }
        let (mark, style, numbers) = drawn_style(l, t);
        let n = if new_side { l.new } else { l.old };
        let mut spans = if piece == 0 {
            let mut lead = vec![Span::styled(
                format!("{:>num_w$} ", n.map_or(String::new(), |n| n.to_string())),
                numbers,
            )];
            lead.extend(sign(l, mark, style, t));
            lead
        } else {
            vec![
                Span::raw(" ".repeat(num_w + 1)),
                Span::styled(format!("{} ", t.icons.wrapped), t.muted),
            ]
        };
        let code = self.code(l, piece, room, ctx, at_starts);
        let used: usize = code.iter().map(span_width).sum();
        spans.extend(code);
        spans.push(Span::raw(" ".repeat(room.saturating_sub(used))));
        spans
    }

    /// The code of line `l` in at most `room` cells: piece `piece` when
    /// long lines wrap (NEX-177), else from the sideways scroll, with a
    /// mark where it is cut (NEX-55). Changed words in reverse video,
    /// syntax colour, or the line's colour; with tints (NEX-61), a changed
    /// line's code on its tint to the end of the room, and its changed
    /// words on a stronger one. `starts`: where its rows start, when the
    /// line was measured.
    fn code(
        &self,
        l: &Drawn<'_>,
        piece: usize,
        room: usize,
        ctx: &Ctx<'_>,
        starts: Option<&[(usize, usize)]>,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        // A patch of patches' line (NEX-247): its code in the colour of
        // its patch's own mark, which starts it.
        let style = match l.inner {
            Some(inner) => inner_style(inner, t),
            None => drawn_style(l, t).1,
        };
        let text = l.text;
        // The last row of a line that goes on past `WRAP_ROWS` ends in the
        // cut mark.
        let last = piece + 1 == WRAP_ROWS;
        // `(char, byte)` where the drawing starts, the byte it stops at.
        let (start, end, cut) = if self.wrap {
            match starts {
                Some(at) => (
                    at.get(piece).copied().unwrap_or((usize::MAX, text.len())),
                    at.get(piece + 1).map_or(text.len(), |(_, b)| *b),
                    last && at.len() > WRAP_ROWS,
                ),
                // One byte per char: the char is the byte.
                None if text.is_ascii() => {
                    let start = (piece * room).min(text.len());
                    (
                        (start, start),
                        (start + room).min(text.len()),
                        last && text.len() > start + room,
                    )
                }
                // It fits in one row.
                None => ((0, 0), text.len(), false),
            }
        } else {
            // Only the part the screen needs is measured (NEX-146).
            let cut = room > 0 && width(visible(text, self.left, room)) > room;
            let byte = text
                .char_indices()
                .nth(self.left)
                .map_or(text.len(), |(b, _)| b);
            ((self.left, byte), text.len(), cut)
        };
        let (start, byte) = start;
        let max = if cut { room - 1 } else { room };
        // What the row shows: at most `max` cells as ratatui draws them
        // (#688), never more than was measured.
        let shown = Span::raw(prefix(&text[byte..end], max).0);
        // Syntax colour replaces the line's colour in the code (NEX-72).
        // A file has it on every line or on none (`set_colours`): until it
        // arrives, the code takes the line's colour.
        let paint = l.paint.filter(|_| t.syntax && !l.space);
        // Changed words in reverse video, in the line's own colour: seen
        // without colour, in ascii, on light and dark backgrounds (NEX-47,
        // NEX-155).
        let changed_style = style.add_modifier(Modifier::REVERSED);
        // NEX-61: with 24-bit colour and a known background, a tint marks
        // the line and a stronger one its changed words, which keep their
        // syntax colour. The sign and the numbers still say it without
        // colour.
        let tint = t.tints().filter(|_| !l.space).and_then(|k| match l.kind {
            _ if l.moved => Some((k.moved, k.moved)),
            LineKind::Added => Some((k.added, k.added_word)),
            LineKind::Removed => Some((k.removed, k.removed_word)),
            LineKind::Context | LineKind::NoNewline => None,
        });
        let mut body: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        // Both lists are sorted and do not overlap: each is walked once per
        // line, not once per char (NEX-146). So are the `/` filter's
        // matches (NEX-296).
        let (mut changes, mut colours, mut hits) = (
            l.changed.iter().peekable(),
            paint.map(|p| p.iter().peekable()),
            l.found.iter().peekable(),
        );
        // Piece by piece, as ratatui draws: a piece takes the style of
        // its first char and stays in one span, so the cells counted
        // here are the cells drawn. `i` is the piece's first char.
        let (mut i, mut counted) = (start, 0);
        for (at, part, w) in pieces(&shown) {
            i += shown.content[counted..at].chars().count();
            counted = at;
            used += w;
            while changes.next_if(|r| r.end <= i).is_some() {}
            let changed = changes.peek().is_some_and(|r| r.contains(&i));
            let colour = match colours.as_mut() {
                // The patch's own mark keeps its colour under syntax
                // colour.
                Some(_) if i == 0 && l.inner.is_some() => style,
                None => style,
                Some(p) => {
                    while p.next_if(|(_, b, _)| *b <= i).is_some() {}
                    p.peek()
                        .filter(|(a, _, _)| *a <= i)
                        .map_or(Style::new(), |(_, _, c)| t.syntax_colour(*c))
                }
            };
            let want = match tint {
                Some((line, word)) => colour.bg(if changed { word } else { line }),
                None if changed => changed_style,
                None => colour,
            };
            // A match in the warn tone, underlined: without colour it is
            // the underline, as changed words already take reverse video.
            while hits.next_if(|m| m.end as usize <= i).is_some() {}
            let want = if hits.peek().is_some_and(|m| m.start as usize <= i) {
                want.patch(t.matched)
            } else {
                want
            };
            match body.last_mut() {
                Some(last) if last.style == want => last.content.to_mut().push_str(part),
                _ => body.push(Span::styled(part.to_owned(), want)),
            }
        }
        if cut {
            body.push(Span::styled(t.icons.ellipsis, t.muted));
        } else if let Some((line, _)) = tint {
            body.push(Span::styled(
                " ".repeat(max.saturating_sub(used)),
                Style::new().bg(line),
            ));
        }
        body
    }

    /// `text` with the `/` filter's matches marked (NEX-296) and `base`
    /// around them: for what draws as short text (paths, hunk sections,
    /// pieces of threads). The rule is the search's. Code takes its marks
    /// from the search itself.
    fn marked(&self, text: String, base: Style, t: &crate::theme::Theme) -> Vec<Span<'static>> {
        let at = match self.found.as_ref().filter(|_| self.found().is_some()) {
            Some((asked, _)) => find::marks_in(&asked.query, &text),
            None => Vec::new(),
        };
        if at.is_empty() {
            return vec![Span::styled(text, base)];
        }
        // The byte of each char, then the end.
        let bytes: Vec<usize> = text
            .char_indices()
            .map(|(b, _)| b)
            .chain([text.len()])
            .collect();
        let byte = |c: u32| bytes.get(c as usize).copied().unwrap_or(text.len());
        let mut spans = Vec::new();
        let mut from = 0;
        for (a, b) in at {
            let (a, b) = (byte(a), byte(b));
            spans.push(Span::styled(text[from..a.max(from)].to_owned(), base));
            spans.push(Span::styled(
                text[a.max(from)..b.max(from)].to_owned(),
                base.patch(t.matched),
            ));
            from = b.max(from);
        }
        spans.push(Span::styled(text[from..].to_owned(), base));
        spans
    }

    /// A thread's row (NEX-205): its fold mark, open or resolved, who
    /// started it and when, its first words, its replies and whether it is
    /// outdated. Resolved threads are dim; the chosen one is selected.
    /// The caller draws its first cell (the cursor, or the hunk rail).
    fn thread_row(
        &self,
        k: usize,
        open: bool,
        chosen: bool,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        let th = &self.list[k];
        let indent = " ".repeat(text_indent(num_w).saturating_sub(1));
        let fold = if open {
            t.icons.unfolded
        } else {
            t.icons.folded
        };
        let (state, state_style) = if th.is_resolved {
            (t.icons.ok, t.muted)
        } else {
            (t.icons.pending, t.pending)
        };
        let first = th.comments.first();
        let who = first.map_or_else(
            || gic_core::text::UNKNOWN_AUTHOR.to_owned(),
            |c| comment_author(c, ctx.me),
        );
        let age = first.map_or(String::new(), |c| {
            format!(" · {}", ago(ctx.now_ms, c.sent_at_ms()))
        });
        // Unfolded, the text shows below: the row does not repeat it.
        let words = match first {
            _ if open => String::new(),
            Some(c) if c.minimized == Some(true) => "hidden by GitHub".to_owned(),
            // The first line with words: a code fence (a suggestion) says
            // nothing on its own. Only what the row can show is cleaned
            // and measured: a line can be megabytes (NEX-146, NEX-231).
            Some(c) => c
                .body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("```"))
                .map_or_else(String::new, |l| clean(visible(l, 0, cols))),
            None => String::new(),
        };
        let mut tail = String::new();
        let replies = th.comments_total.saturating_sub(1);
        match replies {
            0 => {}
            1 => tail.push_str(" · 1 reply"),
            n => tail.push_str(&format!(" · {n} replies")),
        }
        if th.is_resolved {
            tail.push_str(" · resolved");
        }
        let placed = self.threads_on_line(k);
        if th.is_outdated || !placed {
            tail.push_str(" · outdated");
        }
        if !placed && let Some(l) = th.original_line {
            tail.push_str(&format!(", was line {l}"));
        }
        let lead = format!("{indent}{fold} ");
        let head = if open {
            format!("{who}{age}")
        } else {
            format!("{who}{age}: ")
        };
        let room =
            cols.saturating_sub(width(&lead) + width(state) + 1 + width(&head) + width(&tail));
        let words = fit(&words, room, t.icons.ellipsis).trim_end().to_owned();
        let rest_style = if th.is_resolved {
            t.muted
        } else {
            Style::new()
        };
        let mut spans = vec![
            Span::styled(lead, t.key),
            Span::styled(format!("{state} "), state_style),
        ];
        spans.extend(self.marked(head, rest_style.add_modifier(Modifier::BOLD), t));
        spans.extend(self.marked(words, rest_style, t));
        spans.push(Span::styled(tail, t.muted));
        let row = Line::from(spans);
        if chosen { row.style(t.selected) } else { row }
    }

    /// Thread `k` shows after the row of its line (not under its file's
    /// header).
    fn threads_on_line(&self, k: usize) -> bool {
        self.on_lines.iter().any(|ks| ks.contains(&k))
    }

    /// A line of an unfolded thread (NEX-205), under its row.
    fn text_row(&self, k: usize, line: &TextLine, ctx: &Ctx<'_>, num_w: usize) -> Line<'static> {
        let t = ctx.theme;
        let indent = " ".repeat(text_indent(num_w) + 2);
        let comment = |c: &usize| self.list[k].comments.get(*c);
        let who = |c: &usize| {
            comment(c).map_or_else(
                || gic_core::text::UNKNOWN_AUTHOR.to_owned(),
                |c| comment_author(c, ctx.me),
            )
        };
        let age = |c: &usize| comment(c).map_or(String::new(), |c| ago(ctx.now_ms, c.sent_at_ms()));
        let bold = Style::new().add_modifier(Modifier::BOLD);
        match line {
            TextLine::Author(c) => {
                let mut spans = vec![Span::raw(indent)];
                spans.extend(self.marked(who(c), bold, t));
                spans.push(Span::styled(format!(" · {}", age(c)), bold));
                Line::from(spans)
            }
            TextLine::Body(text) => {
                let mut spans = vec![Span::raw(format!("{indent}  "))];
                spans.extend(self.marked(text.clone(), Style::new(), t));
                Line::from(spans)
            }
            TextLine::Marked(text) => {
                let mut spans = vec![
                    Span::raw(indent),
                    Span::styled(t.icons.hidden, t.notable),
                    Span::raw(" "),
                ];
                spans.extend(self.marked(text.clone(), Style::new(), t));
                Line::from(spans)
            }
            TextLine::Note(words, suggestion) => Line::from(vec![
                Span::raw(indent),
                Span::styled(t.icons.hidden, t.notable),
                Span::raw(" "),
                Span::styled(
                    words.clone(),
                    if *suggestion {
                        t.notable.add_modifier(Modifier::BOLD)
                    } else {
                        t.notable
                    },
                ),
            ]),
            TextLine::Hidden(c) => Line::styled(
                format!("{indent}{} · {}: hidden by GitHub", who(c), age(c)),
                t.muted,
            ),
            TextLine::Cut(text) => Line::styled(format!("{indent}{text}"), t.warn),
        }
    }

    /// File `i`'s header: its path (a rename as old › new), its counts,
    /// threads, marks and place, "file 3/8" (NEX-156). The path is cut in
    /// the middle so the rest always shows.
    /// `hidden`: the file's hidden characters on screen (`Shown::file_hidden`).
    fn file_line(&self, i: usize, ctx: &Ctx<'_>, cols: usize, hidden: usize) -> Line<'static> {
        let t = ctx.theme;
        let Some(f) = self.files().get(i) else {
            return Line::default();
        };
        let name = match &f.previous_path {
            Some(old) if *old != f.path => {
                format!("{} {} {}", clean(old), t.icons.crumb, clean(&f.path))
            }
            _ => clean(&f.path),
        };
        // A versions diff with no lines has no counts (NEX-233): a binary
        // or too large file is not "+0 −0". After a rebase: the PR's own
        // change at each version, when it could be read (NEX-247). A
        // plain count shows added and removed in their tones (NEX-258).
        let counts: Vec<Span<'static>> = match self.kind_of(i) {
            Some(Kind::Changes { own: Some(o) }) => vec![Span::styled(
                format!(
                    "  {} {}",
                    size(o.now, t.icons.minus),
                    was(o.was, t.icons.minus)
                ),
                t.muted,
            )],
            Some(Kind::Changes { own: None }) => Vec::new(),
            _ if self.versions.is_some() && f.patch.is_none() => Vec::new(),
            _ => vec![
                Span::styled(format!("  +{}", f.additions), t.added),
                Span::styled(format!(" {}{}", t.icons.minus, f.deletions), t.removed),
            ],
        };
        let counts_w: usize = counts.iter().map(|s| width(&s.content)).sum();
        // NEX-242: as GitHub's banner for hidden or bidirectional text.
        let hidden = match hidden {
            0 => String::new(),
            1 => " · 1 hidden character".into(),
            n => format!(" · {n} hidden characters"),
        };
        let mut tail = String::new();
        match self.file_threads.get(i) {
            Some(0) | None => {}
            Some(1) => tail.push_str(" · 1 thread"),
            Some(n) => tail.push_str(&format!(" · {n} threads")),
        }
        // NEX-296: the file's matches while `/` filters.
        if let Some(n) = self.found().and_then(|f| f.in_file(i)) {
            tail.push_str(&format!(
                " · {}",
                super::status::count(n as u64, "match", "matches")
            ));
        }
        if self.diff.as_ref().is_some_and(|d| d.generated[i]) {
            tail.push_str(" · generated");
        }
        // NEX-258: its hunks whose changes only touch whitespace.
        if let Some(d) = self.diff.as_ref() {
            let from = d.file_rows.get(i).copied().unwrap_or(0);
            let to = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
            let n = d
                .space_hunks
                .iter()
                .filter(|r| (from..to).contains(*r))
                .count();
            let all = d.rows[from..to.min(d.rows.len())]
                .iter()
                .filter(|r| matches!(r, Row::Hunk(_)))
                .count();
            let hidden = if self.hide_space { ", hidden" } else { "" };
            // Short when the whole file is so: the path keeps its room.
            if n > 0 && n == all {
                tail.push_str(&format!(" · whitespace only{hidden}"));
            } else if n > 0 {
                tail.push_str(&format!(" · {} of {all} hunks whitespace only{hidden}", n));
            }
        }
        match self.file_viewed.get(i).copied().flatten() {
            Some(Viewed::Viewed) => tail.push_str(" · viewed"),
            Some(Viewed::Changed) => tail.push_str(" · changed since viewed"),
            Some(Viewed::Unviewed) | None => {}
        }
        let waits = match self.waits_for(i) {
            Some(true) => " · viewed, to send",
            Some(false) => " · not viewed, to send",
            None => "",
        };
        if let Some(seen) = self.file_seen(i) {
            tail.push_str(&seen);
        }
        tail.push_str(&format!(" · file {}/{} ", i + 1, self.files().len()));
        // The status letter in its tone; the letter says it without
        // colour (A added, D removed, M changed, R renamed).
        let letter = f.status.letter().to_string();
        let status = status_style(&f.status, t);
        let lead_w = width(t.icons.rule) + 1 + width(&letter) + 1;
        // Two rule cells stay at the end.
        let room = cols
            .saturating_sub(lead_w + counts_w + width(&hidden) + width(waits) + width(&tail) + 2);
        // The file's own name stays whole (review of #369): a squeezed
        // path shows `⋯/name`, and the end of the line gives way.
        let base = name.rsplit_once('/').map_or(name.as_str(), |(_, b)| b);
        let short = format!("{}/{base}", t.icons.ellipsis);
        let name = if width(&name) <= room.max(8) {
            name.clone()
        } else if width(&short) < width(&name) && width(&short) >= room.max(8) {
            short
        } else {
            fit_middle(&name, room.max(8), t.icons.ellipsis)
        };
        let used = lead_w + width(&name) + counts_w + width(&hidden) + width(waits) + width(&tail);
        let fill = cols.saturating_sub(used);
        let mut spans = vec![
            Span::styled(format!("{} ", t.icons.rule), t.rule),
            Span::styled(letter, status),
            Span::raw(" "),
        ];
        spans.extend(self.marked(name, t.body, t));
        spans.extend(counts);
        spans.push(Span::styled(hidden, t.notable));
        spans.push(Span::styled(waits, t.pending));
        spans.push(Span::styled(tail, t.muted));
        spans.push(Span::styled(t.icons.rule.repeat(fill), t.rule));
        Line::from(spans)
    }

    /// The rows from `top`. When the first row is inside a file, that
    /// file's header takes the first line, so the file in view is always
    /// named (NEX-156).
    fn render_rows(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let Some(d) = self.diff.as_ref() else {
            return;
        };
        if d.files().is_empty() {
            let line = super::form::says("No changed files", &[], ctx.theme);
            super::form::draw(frame, area, vec![line]);
            return;
        }
        let full = usize::from(area.width);
        let height = usize::from(area.height);
        // The hunk rail (NEX-295) takes the first column of each line;
        // heads and file headers draw over it.
        let lead = HUNK_RAIL.min(full);
        // The overview rail (NEX-258) takes the last column while the
        // rows do not fit on one screen. Its own column makes the rows
        // narrower, so it is decided at the width the rows have now.
        let longer = |cols: usize| {
            self.cols.set(cols);
            self.rail_on.set(cols + lead < full);
            // With the thread text near the screen (#657).
            self.wrap_near(None);
            self.shown().items.len() > height
        };
        // A new width tries the rail first: a long diff is the common
        // case, and each try builds the rows.
        let rail_on = full > RAIL_FROM
            && if self.cols.get() + lead == full {
                longer(full - lead)
            } else {
                longer(full - lead - 1)
            };
        let cols = full - lead - usize::from(rail_on);
        let wide = cols + lead;
        self.cols.set(cols);
        self.rail_on.set(rail_on);
        self.syntax.set(ctx.theme.syntax);
        if let Some(card) = self.card.as_ref().filter(|_| self.pane.is_none()) {
            let indent = lead + text_indent(self.shown().num_w);
            let rows = card.lines(wide, indent, ctx).len() + 2;
            self.keep_card_line(card.at, rows, height);
        }
        self.wrap_near(None);
        self.show_picked(0, height);
        let shown = self.shown();
        // The next frame has its own share of thread text (#657), and
        // comes at once while threads wait.
        self.wrap_left.set(self.wrap_share);
        self.near_left.set(self.near_share);
        self.wrapping.set(!shown.waiting.is_empty());
        let top = self.top.get();
        if rail_on {
            let lines = rail(&shown.marks, top, height, ctx.theme);
            let x = area.x + u16::try_from(wide).unwrap_or(u16::MAX);
            frame.render_widget(
                Paragraph::new(lines),
                Rect {
                    x,
                    width: 1,
                    ..area
                },
            );
        }
        let area = Rect {
            width: u16::try_from(wide).unwrap_or(area.width),
            ..area
        };
        let t = ctx.theme;
        // Line numbers as wide as the largest shown.
        let num_w = shown.num_w;
        // NEX-295, D1 (a): the current hunk's lines have the rail in their
        // line's tone; other hunks' lines have it faint.
        let current = self.current_hunk(&shown);
        let rail_cell = |q: usize, tone: Style| match shown.hunk_at(q) {
            Some(j) if Some(j) == current => Span::styled(t.icons.hunk_here, tone),
            Some(_) => Span::styled(t.icons.hunk_track, t.faint),
            None => Span::raw(" "),
        };
        // A moved line's numbers are faint: its rail takes its sign's tone
        // (NEX-300).
        let tone = |r: Option<usize>| {
            r.map_or(t.muted, |r| {
                let l = self.drawn(r);
                if l.moved && !l.space {
                    t.new
                } else {
                    drawn_style(&l, t).2
                }
            })
        };
        let railed = |q: usize, tone: Style, mut line: Line<'static>| {
            line.spans.insert(0, rail_cell(q, tone));
            line
        };
        let mut lines: Vec<Line> = Vec::new();
        for (n, item) in shown
            .items
            .iter()
            .skip(top)
            .take(usize::from(area.height))
            .enumerate()
        {
            let q = top + n;
            lines.push(match *item {
                Item::Row(r) if matches!(d.rows[r], Row::Line(_)) => railed(
                    q,
                    tone(Some(r)),
                    self.row_line(r, &d.rows[r], ctx, num_w, cols, &shown),
                ),
                Item::Row(r) => self.row_line(r, &d.rows[r], ctx, num_w, wide, &shown),
                Item::Thread(k) => {
                    let chosen = self.chosen.as_deref() == Some(self.list[k].node_id.as_str());
                    // With the keys, the pane's cursor is the selection.
                    if chosen && self.pane.is_none() {
                        ctx.select_row(area, n);
                    }
                    let open = shown.texts.contains_key(&k);
                    let mut line = self.thread_row(k, open, chosen, ctx, num_w, cols);
                    // The cursor takes the rail's cell: it is in column 0
                    // in every view (NEX-302).
                    line.spans.insert(
                        0,
                        if chosen {
                            Span::styled(t.icons.cursor, t.key)
                        } else {
                            rail_cell(q, t.muted)
                        },
                    );
                    line
                }
                Item::Moved(r) => railed(q, t.new, self.moved_line(r, ctx, num_w, cols)),
                Item::Text(k, j) => railed(
                    q,
                    t.muted,
                    match shown.texts.get(&k) {
                        Some(text) => text.get(j).map_or_else(
                            || wrapping_row(num_w, t),
                            |l| self.text_row(k, l, ctx, num_w),
                        ),
                        None => Line::default(),
                    },
                ),
                Item::Wrap(r, k) => railed(
                    q,
                    tone(Some(r)),
                    self.line_row(&self.drawn(r), k, ctx, num_w, cols, &shown.starts),
                ),
                Item::Pair(old, new, k) => {
                    let (l, r) = (old.map(|r| self.drawn(r)), new.map(|r| self.drawn(r)));
                    let same = old == new;
                    // A change pair (a removal beside an addition) is
                    // muted; one side alone takes its tone (founder
                    // 2026-11-03).
                    let pair_tone = match (old, new) {
                        (Some(a), Some(b)) if a != b => t.muted,
                        _ => tone(old.or(new)),
                    };
                    railed(
                        q,
                        pair_tone,
                        self.pair_row(
                            l.as_ref(),
                            r.as_ref(),
                            same,
                            k,
                            ctx,
                            num_w,
                            cols,
                            &shown.starts,
                        ),
                    )
                }
                Item::Ctx(g, line, k) => railed(
                    q,
                    t.muted,
                    match self.drawn_ctx(g, line) {
                        Some(l) if shown.split_files.get(self.gaps[g].file) == Some(&true) => self
                            .pair_row(Some(&l), Some(&l), true, k, ctx, num_w, cols, &shown.starts),
                        Some(l) => self.line_row(&l, k, ctx, num_w, cols, &shown.starts),
                        None => Line::default(),
                    },
                ),
                Item::Tail(g) => self.gap_line(g, ctx, num_w),
                Item::NoMatch(a, b) => self.no_match_line((a, b), ctx, wide),
            });
        }
        // The card (NEX-234 part 2) is under the last row of its line on
        // screen: the rows after it move down.
        let card = self.card.as_ref().filter(|_| self.pane.is_none());
        let indent = lead + text_indent(num_w);
        let card = card.map(|c| {
            let rows = c.lines(wide, indent, ctx);
            let on_line = |n: &usize| {
                let item = shown.items.get(top + n);
                item.is_some_and(|it| self.shows_line(*it, c.at))
            };
            let from = self.covered(&shown).min(height);
            // Under the line's last row that leaves room for the card: a
            // long line takes more rows than the screen has (NEX-177).
            let first = (from..height).find(on_line);
            let line = first.map(|first| {
                let last = (first..height).rev().find(on_line).unwrap_or(first);
                let room = height.saturating_sub(rows.len() + 3);
                (first, last.min(room).max(first))
            });
            (line, rows)
        });
        let after = match &card {
            Some((Some((_, n)), rows)) => (*n, rows.len() + 2),
            _ => (usize::MAX, 0),
        };
        let moved = |n: usize| if n > after.0 { n + after.1 } else { n };
        // NEX-301: a hunk's lines and a comment's author link to GitHub,
        // on the rows no sticky line covers.
        let link = |n: usize, found: Option<(String, Page)>| {
            let n = moved(n);
            if n >= height {
                return;
            }
            if let (Some((label, page)), Ok(y)) = (found, u16::try_from(n)) {
                let y = area.y + y;
                ctx.link(
                    Rect {
                        y,
                        height: 1,
                        ..area
                    },
                    label,
                    page,
                );
            }
        };
        for (n, item) in shown.items.iter().skip(top).take(height).enumerate() {
            if n < self.covered(&shown) {
                continue;
            }
            match *item {
                Item::Row(r) if matches!(d.rows[r], Row::Hunk(_)) => link(n, self.lines_link(r)),
                Item::Thread(k) => link(n, self.comment_link(k, 0, ctx.me)),
                Item::Text(k, j) => {
                    if let Some(TextLine::Author(c)) = shown.texts.get(&k).and_then(|t| t.get(j)) {
                        link(n, self.comment_link(k, *c, ctx.me));
                    }
                }
                _ => {}
            }
        }
        // NEX-295: the current hunk's head sticks under the file header
        // once it scrolled off, with how many of its lines are above.
        if let Some((j, r)) = self.sticky_hunk(&shown)
            && let Some(second) = lines.get_mut(1)
        {
            let lines_at = |p: usize| shown.marks[p.min(shown.marks.len() - 1)][3];
            let above = lines_at(top + 2).saturating_sub(lines_at(shown.hunks[j]));
            *second = self.sticky_head(r, above, ctx, num_w);
            link(1, self.lines_link(r));
        }
        // The rows on screen and not covered, for the seen marks after
        // the frame (NEX-258): the sticky file header and hunk head cover
        // the first ones, the `a` menu all of them.
        let covered = self.covered(&shown);
        drop(shown);
        if !matches!(self.row(top), Some(Row::File(_)))
            && let (Some(first), Some(i)) = (lines.first_mut(), self.file_at(top))
        {
            let hidden = self.shown().file_hidden.get(i).copied().unwrap_or(0);
            *first = self.file_line(i, ctx, wide, hidden);
        }
        if let Some((line, rows)) = card {
            let n = line.map_or(covered, |(_, n)| n);
            let high = rows.len() + 2;
            let under = (n + 1).min(lines.len());
            if line.is_some() {
                lines.splice(under..under, (0..high).map(|_| Line::default()));
                lines.truncate(height);
            }
            frame.render_widget(Paragraph::new(lines), area);
            let y = area.y + u16::try_from(under).unwrap_or(u16::MAX);
            let room = area.bottom().saturating_sub(y);
            let rect = Rect {
                y,
                height: u16::try_from(high).unwrap_or(u16::MAX).min(room),
                ..area
            };
            if rect.height > 0 {
                Card::render(rows, frame, rect, indent, t);
            }
            if let Some((first, n)) = line {
                ctx.select_row(area, first);
                let cells = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
                let rows = Rect {
                    y: area.y + cells(first),
                    height: cells(n + 1 - first),
                    ..area
                };
                let shown = rows.intersection(area);
                frame.buffer_mut().set_style(shown, t.selected);
            }
            return;
        }
        frame.render_widget(Paragraph::new(lines), area);
        self.render_picked(frame, area, ctx, lead, cols);
        if self.menu.is_none() {
            self.drawn_rows
                .set(Some((top + covered, height.saturating_sub(covered))));
        }
    }

    /// The file tree (NEX-156): folders first, then files, each with its
    /// line counts and threads; a file shows its Viewed mark (unknown
    /// when not read). The file in view is selected and kept on screen;
    /// while the pane has the keys, the row under its cursor (NEX-298).
    /// Its head says how many files and their order (NEX-258, round 2
    /// mockup 5); `/`'s input takes its place.
    fn render_tree(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let Some(d) = self.diff.as_ref() else {
            return;
        };
        let focus = self.pane.as_ref();
        let area = if area.height < 2 {
            area
        } else if let Some(p) = focus.filter(|p| p.typing) {
            let [head, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
            // With no text the stops hold the group and no folded file.
            let all = d.files().len();
            let shown = if p.filter.query().is_empty() {
                all
            } else {
                p.stops.len()
            };
            let count = format!("  {shown} of {all} ");
            let w = u16::try_from(width(&count))
                .unwrap_or(u16::MAX)
                .min(head.width / 2);
            let [input, right] =
                Layout::horizontal([Constraint::Fill(1), Constraint::Length(w)]).areas(head);
            p.filter
                .render_input(frame, input, Span::styled(" /", t.key));
            frame.render_widget(
                crate::components::text::Row(Line::styled(count, t.muted)),
                right,
            );
            rest
        } else {
            let [head, rest] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
            let title = if focus.is_some() { t.title } else { t.head() };
            let left = vec![
                Span::styled(" FILES ", title),
                Span::styled(d.files().len().to_string(), t.muted),
            ];
            // GitHub's Viewed count, as the header says it without the
            // pane (NEX-258): only when the marks are for this head.
            let mut line = left;
            let to_send =
                (self.to_send()).map(|text| Span::styled(format!(" · {text}"), t.pending));
            let right = [
                Span::styled("order ", t.faint),
                Span::raw(d.order.label()),
                Span::raw(" "),
            ];
            let room = usize::from(head.width);
            let w = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
            // The counts first, then the order when it fits: a fact before
            // a mode, which `O`'s note also says (review of #368).
            if let Some(m) = self.marks_said() {
                let used = w(&line) + to_send.as_ref().map_or(0, span_width);
                let count = m.viewed.to_string();
                let (words, age) = m.said(&count, room.saturating_sub(used + 3), ctx.now_ms);
                line.push(Span::styled(format!(" · {words}"), t.muted));
                line.extend(age.map(|a| Span::styled(format!(" {a}"), t.warn)));
            }
            line.extend(to_send);
            if let Some(gap) = room.checked_sub(w(&line) + w(&right) + 1) {
                line.push(Span::raw(" ".repeat(gap + 1)));
                line.extend(right);
            }
            frame.render_widget(Paragraph::new(Line::from(line)), head);
            rest
        };
        // The legend under the rows when there is room (NEX-258, founder
        // 2026-11-02: one seen column, GitHub's Viewed as a faint `V`).
        let i = &t.icons;
        let legend = Line::styled(
            format!(
                " {} seen here  {} partly  {} not yet  {} viewed on GitHub",
                i.ok, i.partly, i.expected, i.viewed
            ),
            t.faint,
        );
        // A generated file's row shows while `z` opens them; else its
        // group stands for it. The filter lists the files it finds.
        let named = focus.is_some_and(|p| !p.filter.query().is_empty());
        let open = self.open_generated || named;
        let built;
        let visible: &[usize] = match focus {
            Some(p) => &p.rows,
            None => {
                built = tree_shown(d, open, "").0;
                &built
            }
        };
        // A versions diff has no seen or Viewed marks to explain.
        let with_legend = area.height >= 6 && self.versions.is_none();
        let height = usize::from(area.height) - usize::from(with_legend);
        let cols = usize::from(area.width);
        let here = match focus {
            Some(p) => p.stops.get(p.filter.chosen()).copied(),
            None => self
                .file_at(self.top.get())
                .and_then(|f| self.tree_row(f))
                .and_then(|row| visible.iter().position(|k| *k == row)),
        };
        let start = here
            .map_or(0, |h| h.saturating_sub(height / 2))
            .min(visible.len().saturating_sub(height));
        // Per file: its hunks seen and all its hunks (NEX-258), in one
        // pass over the hunks.
        let mut per_file = vec![(0usize, 0usize); d.files().len()];
        {
            let seen = self.seen.borrow();
            for h in &self.hunk_ids {
                if let Some(c) = per_file.get_mut(h.file) {
                    c.0 += usize::from(seen.contains(&h.hash));
                    c.1 += 1;
                }
            }
        }
        let mut lines: Vec<Line> = visible
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(at, &k)| {
                let row = &d.tree[k];
                let indent = "  ".repeat(row.depth);
                let (mut spans, right) = match &row.node {
                    // Folders are quiet: a muted name, no sums.
                    TreeNode::Folder { name, .. } => (
                        vec![Span::styled(format!(" {indent}{}/", clean(name)), t.muted)],
                        Vec::new(),
                    ),
                    TreeNode::Generated {
                        files,
                        additions,
                        deletions,
                    } => (
                        vec![Span::styled(
                            format!(
                                " {} generated · {}",
                                if open { i.unfolded } else { i.folded },
                                super::status::count(*files as u64, "file", "files")
                            ),
                            t.faint,
                        )],
                        vec![Span::styled(
                            format!(" +{additions} {}{deletions} ", i.minus),
                            t.faint,
                        )],
                    ),
                    TreeNode::File { index, name } => {
                        let f = &d.files()[*index];
                        let generated = d.generated.get(*index).copied().unwrap_or(false);
                        // How much of the file has been seen (NEX-258); a
                        // file with no hunk to see has no mark.
                        let (mark, mark_style) = match per_file.get(*index).copied() {
                            Some((_, 0)) | None => (" ", Style::new()),
                            Some((0, _)) => (i.expected, t.accent),
                            Some((seen, all)) if seen == all => (i.ok, t.good),
                            Some(_) => (i.partly, t.notable),
                        };
                        let left = vec![
                            Span::raw(format!(" {indent}")),
                            Span::styled(f.status.letter().to_string(), status_style(&f.status, t)),
                            Span::raw(" "),
                            Span::styled(mark, mark_style),
                            Span::raw(" "),
                            Span::styled(
                                clean(name),
                                if generated { t.muted } else { Style::new() },
                            ),
                        ];
                        let threads = self.tree_threads.get(k).copied().unwrap_or(0);
                        // A versions diff's file not read yet, or with no
                        // counts (NEX-347), as its header says.
                        let mut right = if self.waiting(*index) {
                            vec![Span::styled(format!(" {}", i.ellipsis), t.muted)]
                        } else if self.has_counts(*index) {
                            vec![
                                Span::styled(format!(" +{}", f.additions), t.added),
                                Span::styled(format!(" {}{}", i.minus, f.deletions), t.removed),
                            ]
                        } else {
                            Vec::new()
                        };
                        if threads > 0 {
                            right.push(Span::styled(format!(" {}{threads}", i.pending), t.pending));
                        }
                        // GitHub's Viewed: faint, warn when the file
                        // changed since; `?` when the marks for this head
                        // do not say.
                        // Not known (no marks for this head yet) is `?`,
                        // never a blank, which reads as not viewed (review
                        // of #368). A commit's files have none: Viewed is
                        // the PR's (NEX-258), and so have a versions diff's.
                        if self.shown_commit().is_none() && self.versions.is_none() {
                            // A mark that waits has the pending tone: `V`,
                            // or `-` for one taken off (NEX-297).
                            let waits = self.waits_for(*index);
                            right.push(match self.file_viewed.get(*index).copied().flatten() {
                                _ if waits == Some(true) => {
                                    Span::styled(format!(" {}", i.viewed), t.pending)
                                }
                                _ if waits == Some(false) => {
                                    Span::styled(format!(" {}", i.none), t.pending)
                                }
                                Some(Viewed::Viewed) => {
                                    Span::styled(format!(" {}", i.viewed), t.faint)
                                }
                                Some(Viewed::Changed) => {
                                    Span::styled(format!(" {}", i.viewed), t.warn)
                                }
                                Some(Viewed::Unviewed) => Span::raw("  "),
                                None => Span::styled(format!(" {}", i.unknown), t.faint),
                            });
                        }
                        (left, right)
                    }
                };
                let mut right = right;
                if !right.is_empty() {
                    right.push(Span::raw(" "));
                }
                let used: usize = right.iter().map(|s| width(&s.content)).sum();
                let room = cols.saturating_sub(used);
                // Cut the left to its room. A whole path (another order
                // than path) keeps its file name: the cut is in the middle
                // (review of #347).
                let whole: String = spans.iter().map(|s| s.content.as_ref()).collect();
                if width(&whole) > room {
                    let middle = match row.node {
                        TreeNode::File { index, .. } => {
                            d.order != Order::Path
                                || d.generated.get(index).copied().unwrap_or(false)
                        }
                        _ => false,
                    };
                    let name = spans.pop().expect("a name");
                    let lead: usize = spans.iter().map(|s| width(&s.content)).sum();
                    let rest = room.saturating_sub(lead);
                    let cut = if middle {
                        fit_middle(&name.content, rest, i.ellipsis)
                    } else {
                        fit(&name.content, rest, i.ellipsis)
                    };
                    spans.push(Span::styled(cut, name.style));
                }
                let used_left: usize = spans.iter().map(|s| width(&s.content)).sum();
                spans.push(Span::raw(" ".repeat(room.saturating_sub(used_left))));
                spans.extend(right);
                let line = Line::from(spans);
                match (Some(at) == here, focus) {
                    (true, Some(_)) => super::popup::with_cursor(line, t).style(t.selected),
                    (true, None) => line.style(t.selected),
                    (false, _) => line,
                }
            })
            .collect();
        if named && lines.is_empty() {
            let query = focus.map_or("", |p| p.filter.query());
            let line = super::form::no_match("file", query, "", &[], t);
            lines.extend(super::form::wrap(&line, cols));
        }
        if with_legend {
            lines.resize(height, Line::default());
            lines.push(legend);
        }
        frame.render_widget(Paragraph::new(lines), area);
        if let Some(h) = here.filter(|h| *h >= start && *h - start < height) {
            ctx.select_row(area, h - start);
        }
    }

    /// The `a` menu over the diff: the thread's place, then one row per
    /// write (NEX-231).
    fn render_menu(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, menu: &ThreadMenu) {
        let t = ctx.theme;
        let width = area.width.saturating_sub(4).min(60);
        // Inside the border, after a space.
        let room = usize::from(width).saturating_sub(3);
        let place = self
            .list
            .iter()
            .find(|th| th.node_id == menu.thread)
            .map_or_else(
                || "thread".to_owned(),
                |th| format!("thread at {}", th.place()),
            );
        let mut lines = vec![Line::styled(
            format!(" {}", fit(&place, room, t.icons.ellipsis)),
            t.muted,
        )];
        for (i, kind) in menu.items.iter().enumerate() {
            let word = match kind {
                WriteKind::Reply => "reply",
                WriteKind::Resolve => "resolve",
                WriteKind::Unresolve => "unresolve",
                _ => kind.verb(),
            };
            let row = Line::raw(format!(" {word}"));
            lines.push(if i == menu.choice.get() {
                super::popup::with_cursor(row, t).style(t.selected)
            } else {
                row
            });
        }
        let height = u16::try_from(lines.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(MENU_TITLE, MENU_KEYS)),
            rect,
        );
        // The chosen row, for screen readers (NEX-85).
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        ctx.select_row(inner, menu.choice.get() + 1);
    }
}

/// The tree rows that show, as indexes into `DiffRows::tree`, and the
/// places among them the pane's cursor stops at (NEX-298). A folded
/// generated file's group stands for it. With `name`, the files whose
/// path holds it, with their folders: a generated file shows even while
/// its group folds, and the group is then only a heading.
fn tree_shown(d: &DiffRows, open: bool, name: &str) -> (Vec<usize>, Vec<usize>) {
    let generated = |i: usize| d.generated.get(i).copied().unwrap_or(false);
    let rows: Vec<usize> = if name.is_empty() {
        (0..d.tree.len())
            .filter(|k| match d.tree[*k].node {
                TreeNode::File { index, .. } => open || !generated(index),
                _ => true,
            })
            .collect()
    } else {
        let name = name.to_lowercase();
        // How many files match from each tree row on.
        let mut from = vec![0; d.tree.len() + 1];
        for (k, row) in d.tree.iter().enumerate().rev() {
            let hit = matches!(row.node, TreeNode::File { index, .. }
                if d.files()[index].path.to_lowercase().contains(&name));
            from[k] = from[k + 1] + usize::from(hit);
        }
        (0..d.tree.len())
            .filter(|&k| match d.tree[k].node {
                TreeNode::Folder { end, .. } => from[k + 1] > from[end],
                TreeNode::File { .. } => from[k] > from[k + 1],
                TreeNode::Generated { .. } => from[k + 1] > 0,
            })
            .collect()
    };
    let stops = (0..rows.len())
        .filter(|&at| match d.tree[rows[at]].node {
            TreeNode::File { .. } => true,
            TreeNode::Generated { .. } => name.is_empty(),
            TreeNode::Folder { .. } => false,
        })
        .collect();
    (rows, stops)
}

/// The stop with name `key`; for a file its group folds, the group's.
fn stop_of(d: &DiffRows, rows: &[usize], stops: &[usize], key: &str) -> Option<usize> {
    let on = |want: &str| stops.iter().position(|&s| stop_key(d, rows[s]) == want);
    on(key).or_else(|| {
        let i = d.files().iter().position(|f| f.path == key)?;
        d.generated.get(i).copied().unwrap_or(false).then_some(())?;
        on(GROUP_KEY)
    })
}

/// The name of tree row `k` for the pane's cursor: a file's path.
fn stop_key(d: &DiffRows, k: usize) -> &str {
    match d.tree[k].node {
        TreeNode::File { index, .. } => &d.files()[index].path,
        _ => GROUP_KEY,
    }
}

/// What `/` reads of each thread (NEX-296): who wrote each comment and its
/// text, as the thread shows them; a comment GitHub hid shows no text. A
/// thread this diff does not show has no text.
fn search_texts(
    list: &[ThreadRecord],
    places: &[Option<(usize, Option<usize>)>],
) -> Vec<find::Thread> {
    list.iter()
        .zip(places)
        .map(|(th, place)| match place {
            Some((file, row)) => find::Thread {
                row: *row,
                file: *file,
                texts: th
                    .comments
                    .iter()
                    .flat_map(|c| {
                        let body = (c.minimized != Some(true)).then(|| c.body.clone());
                        c.author_login.clone().into_iter().chain(body)
                    })
                    .collect(),
            },
            None => find::Thread {
                row: None,
                file: usize::MAX,
                texts: Vec::new(),
            },
        })
        .collect()
}

/// The gaps of each file (NEX-206): the unchanged lines before each hunk,
/// from the end of the hunk above (or line 1), and the tail after the last
/// hunk. A removed file has no lines at the head; a file with a hunk
/// header that does not parse gets none, as its lines are not known.
fn find_gaps(d: &DiffRows) -> Vec<Gap> {
    let mut gaps = Vec::new();
    for (i, f) in d.files().iter().enumerate() {
        if f.status == FileStatus::Removed {
            continue;
        }
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let mut found = Vec::new();
        let mut last: Option<HunkSpan> = None;
        let mut whole = true;
        for (r, row) in d.rows.iter().enumerate().take(end).skip(start) {
            let Row::Hunk(h) = row else { continue };
            let Some(span) = HunkSpan::of(h) else {
                whole = false;
                break;
            };
            let from = last.as_ref().map_or(1, |l| l.new_end() + 1);
            let old_first = if span.old_len == 0 {
                span.old_start + 1
            } else {
                span.old_start
            };
            found.push(Gap {
                file: i,
                k: found.len(),
                from,
                to: Some(span.new_first().saturating_sub(1).max(from - 1)),
                offset: i64::from(old_first) - i64::from(span.new_first()),
                section: clean(&span.section),
                hunk: Some(r),
            });
            last = Some(span);
        }
        let Some(l) = last.filter(|_| whole) else {
            continue;
        };
        found.push(Gap {
            file: i,
            k: found.len(),
            from: l.new_end() + 1,
            to: None,
            offset: i64::from(l.old_end()) - i64::from(l.new_end()),
            section: String::new(),
            hunk: None,
        });
        gaps.extend(found);
    }
    gaps
}

/// A hunk's identity for its seen mark (NEX-258): the rows of its first
/// and last line, its hash (`seen::hunk_hash`, of its file's path and its
/// lines), and the lines it adds and removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HunkId {
    file: usize,
    first: usize,
    last: usize,
    hash: u64,
    changed: u32,
}

/// The hunks of `d` with their identities, in order. A hunk with no line
/// has none.
fn hunk_ids(d: &DiffRows) -> Vec<HunkId> {
    let mut out = Vec::new();
    for i in 0..d.file_rows.len() {
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        // A generated file is folded and not reviewed: no marks.
        if d.generated.get(i).copied().unwrap_or(false) {
            continue;
        }
        let mut r = start;
        while r < end {
            if !matches!(d.rows[r], Row::Hunk(_)) {
                r += 1;
                continue;
            }
            let next = (r + 1..end)
                .find(|k| matches!(d.rows[*k], Row::Hunk(_)))
                .unwrap_or(end);
            let lines: Vec<&gic_core::diff::rows::LineRow> = (r + 1..next)
                .filter_map(|k| match &d.rows[k] {
                    Row::Line(l) => Some(l),
                    _ => None,
                })
                .collect();
            let first = (r + 1..next).find(|k| matches!(d.rows[*k], Row::Line(_)));
            let last = (r + 1..next)
                .rev()
                .find(|k| matches!(d.rows[*k], Row::Line(_)));
            // Hashed when the rows were built, off the UI loop (NEX-275).
            if let (Some(first), Some(last), Some(hash)) = (first, last, d.hunk_hash(r)) {
                let changed = lines
                    .iter()
                    .filter(|l| matches!(l.kind, LineKind::Added | LineKind::Removed))
                    .count();
                out.push(HunkId {
                    file: i,
                    first,
                    last,
                    hash,
                    changed: u32::try_from(changed).unwrap_or(u32::MAX),
                });
            }
            r = next;
        }
    }
    out
}

/// Each hunk row's place in its file and the file's count of hunks
/// (NEX-258), for every file, a removed one too.
fn hunk_places(d: &DiffRows) -> HashMap<usize, (usize, usize, usize)> {
    let mut out = HashMap::new();
    for i in 0..d.file_rows.len() {
        let start = d.file_rows[i];
        let end = d.file_rows.get(i + 1).copied().unwrap_or(d.rows.len());
        let hunks: Vec<usize> = (start..end)
            .filter(|r| matches!(d.rows[*r], Row::Hunk(_)))
            .collect();
        for (k, r) in hunks.iter().enumerate() {
            out.insert(*r, (k, hunks.len(), i));
        }
    }
    out
}

/// The overview rail's running counts over `items` (`Shown::marks`). A
/// file that shows no lines (folded, too large) counts by GitHub's
/// counts for it, when `counted`: a versions diff has none (NEX-233).
fn marks(items: &[Item], d: &DiffRows, counted: bool) -> Vec<[u32; 4]> {
    let kind = |r: Option<usize>| match r.and_then(|r| d.rows.get(r)) {
        Some(Row::Line(l)) => Some(l.kind),
        _ => None,
    };
    let mut acc = [0u32; 4];
    let mut out = Vec::with_capacity(items.len() + 1);
    out.push(acc);
    let mut file = None;
    for item in items {
        // The first row of a line of code (NEX-295).
        acc[3] += u32::from(match *item {
            Item::Row(r) => matches!(d.rows.get(r), Some(Row::Line(_))),
            Item::Pair(_, _, 0) | Item::Ctx(_, _, 0) => true,
            _ => false,
        });
        let mut add = |k: Option<LineKind>| match k {
            Some(LineKind::Added) => acc[0] += 1,
            Some(LineKind::Removed) => acc[1] += 1,
            _ => {}
        };
        match *item {
            Item::Row(r) => match d.rows.get(r) {
                Some(Row::File(i)) => file = d.files().get(*i),
                Some(Row::Folded | Row::Note(_)) if counted => {
                    if let Some(f) = file {
                        add((f.additions > 0).then_some(LineKind::Added));
                        add((f.deletions > 0).then_some(LineKind::Removed));
                    }
                }
                _ => add(kind(Some(r))),
            },
            Item::Wrap(r, _) => add(kind(Some(r))),
            Item::Pair(old, new, _) => {
                add(kind(old));
                if new != old {
                    add(kind(new));
                }
            }
            Item::Thread(_) => acc[2] += 1,
            Item::Text(..) | Item::Moved(_) | Item::Ctx(..) | Item::Tail(_) | Item::NoMatch(..) => {
            }
        }
        out.push(acc);
    }
    out
}

/// The overview rail (NEX-258): one cell per screen row, each for an
/// equal stretch of all `n` rows. `here` where the screen is, then a
/// thread, then what the stretch changes; `marks` as `Shown::marks`.
fn rail(marks: &[[u32; 4]], top: usize, height: usize, t: &crate::Theme) -> Vec<Line<'static>> {
    let n = marks.len().saturating_sub(1);
    if n == 0 || height == 0 {
        return Vec::new();
    }
    (0..height)
        .map(|i| {
            let a = i * n / height;
            let b = ((i + 1) * n / height).clamp(a + 1, n);
            let count = |k: usize| marks[b][k] - marks[a][k];
            let (glyph, style) = if a < top + height && b > top {
                (t.icons.rail_here, t.accent)
            } else if count(2) > 0 {
                (t.icons.pending, t.pending)
            } else {
                match (count(0) > 0, count(1) > 0) {
                    (true, true) => (t.icons.rail_both, t.warn),
                    (true, false) => ("+", t.added),
                    (false, true) => (t.icons.minus, t.removed),
                    (false, false) => (t.icons.rail_track, t.faint),
                }
            };
            Line::styled(glyph, style)
        })
        .collect()
}

/// The diff rows a row on screen shows: a split row shows two.
fn item_rows(it: Item) -> [Option<usize>; 2] {
    match it {
        Item::Row(r) | Item::Wrap(r, _) => [Some(r), None],
        Item::Pair(old, new, _) => [old, new],
        _ => [None, None],
    }
}

/// `lines 82-86`, as a hunk's head names them.
fn line_words(first: u32, len: u32) -> String {
    match len {
        1 => format!("line {first}"),
        _ => format!("lines {first}-{}", first + len.saturating_sub(1)),
    }
}

/// The column where code starts: the thread mark, two line numbers and
/// the sign (`row_line`).
fn text_indent(num_w: usize) -> usize {
    1 + 2 * num_w + 2 + 2
}

/// `+15 −4`: a change's size.
pub(crate) fn size(s: Size, minus: &str) -> String {
    format!("+{} {minus}{}", s.additions, s.deletions)
}

/// `(was +12 −3)`: the PR's own change at the older version (NEX-247).
pub(crate) fn was(s: Size, minus: &str) -> String {
    format!("(was {})", size(s, minus))
}

/// The cell before a line's numbers: hidden characters (NEX-242), else a
/// review thread, else blank. Hidden characters win: nothing else on the
/// line says they are there, and a thread has its own row under it.
fn gutter(l: Option<&Drawn<'_>>, t: &crate::theme::Theme) -> Span<'static> {
    match l {
        Some(l) if l.hidden_chars => Span::styled(t.icons.hidden, t.notable),
        Some(l) if l.thread => Span::styled(t.icons.pending, t.pending),
        _ => Span::raw(" "),
    }
}

/// A line's sign and the space after it, in its line's colour. On a
/// patch of patches' line (NEX-247) a changed sign is in reverse video, so
/// it never reads as the patch's own `+` or `-` that starts the text (as
/// `git range-diff`'s dual colour).
fn sign(l: &Drawn<'_>, mark: &str, style: Style, t: &crate::theme::Theme) -> Vec<Span<'static>> {
    match (l.inner, l.kind) {
        (Some(_), LineKind::Added | LineKind::Removed) => vec![
            Span::styled(mark.to_owned(), style.add_modifier(Modifier::REVERSED)),
            Span::styled(" ", style),
        ],
        _ if l.moved && !l.space => vec![
            Span::styled(mark.to_owned(), t.new),
            Span::styled(" ", style),
        ],
        _ => vec![Span::styled(format!("{mark} "), style)],
    }
}

/// The colour of a patch of patches' line (NEX-247), by what it is in its
/// patch: added and removed lines in the diff's colours, a hunk's start
/// in the hunk colour.
fn inner_style(inner: Inner, t: &crate::theme::Theme) -> Style {
    match inner {
        Inner::Added => t.added,
        Inner::Removed => t.removed,
        Inner::Context => Style::new(),
        Inner::NoNewline => t.muted,
        Inner::Hunk => t.hunk,
    }
}

/// `line_style` of a drawn line: a change that only touches whitespace,
/// while `_` hides them, keeps its sign but is faint (NEX-258).
fn drawn_style(l: &Drawn<'_>, t: &crate::theme::Theme) -> (&'static str, Style, Style) {
    let (mark, style, numbers) = line_style(l.kind, t);
    if l.space {
        (mark, t.faint, t.faint)
    } else if l.moved {
        (t.icons.moved, style, t.faint)
    } else {
        (mark, style, numbers)
    }
}

/// A line's sign, its colour, and its numbers' colour. A changed line is
/// marked outside its code: its numbers and sign take the line's colour,
/// so syntax colour never hides it (NEX-155).
fn line_style(kind: LineKind, t: &crate::theme::Theme) -> (&'static str, Style, Style) {
    match kind {
        LineKind::Added => ("+", t.added, t.added),
        LineKind::Removed => ("-", t.removed, t.removed),
        LineKind::Context => (" ", Style::new(), t.muted),
        LineKind::NoNewline => (" ", t.muted, t.muted),
    }
}

/// Where a row of `items` that shows the same line or thread as `a` is:
/// the place the line on top moves to when the rows are built again
/// (NEX-177). A piece of a wrapped line goes back to the line's first.
fn place_of(items: &[Item], a: Item) -> Option<usize> {
    let row = match a {
        Item::Thread(k) | Item::Text(k, _) => {
            return items.iter().position(|it| *it == Item::Thread(k));
        }
        Item::Ctx(g, n, _) => {
            return items
                .iter()
                .position(|it| matches!(*it, Item::Ctx(h, m, 0) if h == g && m == n));
        }
        Item::Tail(g) => return items.iter().position(|it| *it == Item::Tail(g)),
        Item::NoMatch(..) => {
            return items.iter().position(|it| matches!(it, Item::NoMatch(..)));
        }
        Item::Moved(r) => {
            if let Some(p) = items.iter().position(|it| *it == a) {
                return Some(p);
            }
            r
        }
        Item::Row(r) | Item::Wrap(r, _) => r,
        Item::Pair(l, r, _) => l.or(r)?,
    };
    items.iter().position(|it| match *it {
        Item::Row(x) => x == row,
        Item::Pair(l, r, 0) => l == Some(row) || r == Some(row),
        _ => false,
    })
}

/// The width of the old side and of the new side of the split view: the
/// thread mark's column, and a bar and a space between them, take the rest
/// (NEX-177).
fn side_width(cols: usize) -> (usize, usize) {
    let both = cols.saturating_sub(3);
    (both / 2, both - both / 2)
}

/// The column where code starts on one side of the split view: a line
/// number and the sign.
fn side_indent(num_w: usize) -> usize {
    num_w + 1 + 2
}

/// How many rows a line takes when wrapped to `room` cells (NEX-177).
#[derive(Debug, PartialEq, Eq)]
enum Pieces {
    /// Known without measuring: a plain ASCII line takes one cell per
    /// byte, and a line of at most `room` bytes takes one row.
    Rows(usize),
    /// Measured unit by unit: where each row starts (char, byte). One
    /// more start than `WRAP_ROWS` says the line goes on past the last row.
    Measured(Vec<(usize, usize)>),
}

impl Pieces {
    fn of(text: &str, room: usize) -> Self {
        if room == 0 {
            return Self::Rows(1);
        }
        if text.is_ascii() {
            return Self::Rows(text.len().div_ceil(room).clamp(1, WRAP_ROWS));
        }
        // No text takes more cells than bytes (test
        // `a_line_counted_as_one_row_is_drawn_in_one_row`). Not chars:
        // a Khmer sign takes 3 cells (#688).
        if text.len() <= room {
            return Self::Rows(1);
        }
        Self::Measured(starts(text, room))
    }
}

/// The char where each row of `text` starts when wrapped to `room` cells:
/// 0, then the char after each cut, at most `WRAP_ROWS` + 1 of them (the
/// last one says there is more). Rows break between the units ratatui
/// draws (`text::units`, #688). A unit wider than `room` still takes a
/// row of its own, so every row moves on. Only the rows it may show are
/// measured (NEX-146).
fn starts(text: &str, room: usize) -> Vec<(usize, usize)> {
    let mut at = vec![(0, 0)];
    if room == 0 {
        return at;
    }
    // The chars before byte `counted`: a unit's first char.
    let (mut used, mut i, mut counted) = (0, 0, 0);
    for (b, _, w) in units(&Span::raw(text), room) {
        i += text[counted..b].chars().count();
        counted = b;
        if used + w > room && used > 0 {
            at.push((i, b));
            if at.len() > WRAP_ROWS {
                break;
            }
            used = 0;
        }
        used += w;
    }
    at
}

/// Step `i` of an unfolded thread's lines (NEX-205, #744), put after
/// `out`: who wrote comment `i`, then its text wrapped to `room`, cleaned;
/// a comment GitHub hid says so, without its text. When gic read fewer
/// comments than the thread has, the last step adds a line that says how
/// many. The steps `0..steps(th)` in order are the thread's lines. Gives
/// the bytes it counts toward a frame's share: the comment's, and 64 for
/// the lines it has with no text.
fn text_step(
    th: &ThreadRecord,
    i: usize,
    code: &BodiesCode,
    room: usize,
    out: &mut Vec<TextLine>,
) -> usize {
    let room = room.max(10);
    let bytes = th.comments.get(i).map_or(0, |c| c.body.len()) + 64;
    match th.comments.get(i) {
        Some(comment) if comment.minimized == Some(true) => out.push(TextLine::Hidden(i)),
        Some(comment) => {
            let blocks = code.thread_comments.get(&comment.db_id);
            comment_lines(comment, i, blocks.map_or(&[], Vec::as_slice), room, out);
        }
        None => {}
    }
    let read = th.comments.len() as u64;
    if i + 1 >= steps(th) && th.comments_total > read {
        // NEX-332: `o` opens the PR's files on GitHub, with the whole
        // thread. A versions diff, whose `o` opens a range, has no threads.
        // A thread reads its first comments (NEX-393).
        let text = format!(
            "the first {read} of {} comments · {} opens the PR on GitHub",
            th.comments_total, KEYS[BROWSE].hint
        );
        out.extend(wrap(&text, room).into_iter().map(TextLine::Cut));
    }
    bytes
}

/// The steps of `text_step` for thread `th`: one per comment, at least one.
fn steps(th: &ThreadRecord) -> usize {
    th.comments.len().max(1)
}

/// Comment `c`'s lines: who wrote it, then its text wrapped to `room`.
/// The code blocks that hold hidden characters say so (NEX-243): `blocks`
/// are found off the UI loop, as to find them can parse the whole text.
fn comment_lines(
    comment: &CommentRecord,
    c: usize,
    blocks: &[HiddenCode],
    room: usize,
    out: &mut Vec<TextLine>,
) {
    out.push(TextLine::Author(c));
    let mut next = 0;
    for (i, line) in comment.body.trim_end().lines().enumerate() {
        while let Some(b) = blocks.get(next).filter(|b| b.start <= i) {
            out.push(TextLine::Note(b.words(), b.suggestion));
            next += 1;
        }
        let line = clean(line);
        if line.trim().is_empty() {
            out.push(TextLine::Body(String::new()));
            continue;
        }
        // Blocks do not overlap: only the last one begun can hold it.
        let marked = blocks[..next].last().is_some_and(|b| b.on(i) > 0);
        for (p, piece) in wrap(&line, room).into_iter().enumerate() {
            out.push(if marked && p == 0 {
                TextLine::Marked(piece)
            } else {
                TextLine::Body(piece)
            });
        }
    }
}

/// The row under a thread's lines while the rest of them wraps (#744),
/// in the words of a file that is read (`status::reading`).
fn wrapping_row(num_w: usize, t: &crate::theme::Theme) -> Line<'static> {
    let indent = " ".repeat(text_indent(num_w) + 2);
    Line::styled(
        format!(
            "{indent}Wrapping the rest of this thread{}",
            t.icons.ellipsis
        ),
        t.muted,
    )
}

impl Component for DiffView {
    fn take_action(&mut self) -> Option<Action> {
        let read = self.opens_since.as_mut()?.take()?;
        self.opens_since = None;
        Some(Action::Send(read))
    }

    fn name(&self) -> &'static str {
        NAME
    }

    /// The wait label's next step, while the first read is on its way
    /// (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, _theme: &crate::theme::Theme) -> Option<i64> {
        let wait = (self.diff.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        // NEX-295: while a hunk on screen is not seen, a frame when the
        // next rows have stayed long enough; none when nothing waits.
        let seen = self
            .waits
            .get()
            .then(|| {
                self.windows
                    .borrow()
                    .iter()
                    .map(|&(at, ..)| at + SEEN_AFTER_MS)
                    .find(|&due| due > now_ms)
            })
            .flatten();
        let card = self.card.as_ref().and_then(|c| c.next_frame_ms(now_ms));
        // #657: thread text still waits: the next frame wraps more.
        let wrap = self.wrapping.get().then_some(now_ms);
        wait.into_iter().chain(seen).chain(card).chain(wrap).min()
    }

    fn share_file_picks(&mut self, picks: &FilePicks) {
        self.picks = Rc::clone(picks);
    }

    /// The hunks seen since the last save (NEX-258), for the local state.
    fn share_viewed(&mut self, waiting: &WaitingMarks, read_only: bool) {
        self.waiting = Rc::clone(waiting);
        self.read_only = read_only;
    }

    fn marks_to_send(&self) -> Option<PrId> {
        let waits = self.waiting.borrow().contains_key(self.id());
        (waits && self.versions.is_none()).then(|| self.id().clone())
    }

    fn saves(&self) -> Option<Command> {
        if !self.fresh.replace(false) {
            return None;
        }
        // The diff's hunks seen, in their order, with all its hunks and
        // its head: a hunk a push replaced goes, another window's marks
        // stay (`seen::put`).
        let seen = self.seen.borrow();
        // While a commit shows, the PR's own hunks and head: a save
        // keeps the PR's marks, never the commit's (NEX-258).
        // While the change since my review shows, the PR's own hunks. A
        // range not known, or still on its way, shows the whole PR: its
        // hunks are this diff's (review of #421).
        let head = |pr: &Option<(Arc<DiffRows>, bool)>| {
            pr.as_ref()
                .map(|(d, _)| &d.diff.head_oid)
                .or(self.diff.as_ref().map(|d| &d.diff.head_oid))
                .cloned()
        };
        let (ids, head) = match (&self.commit, &self.since) {
            (Some(c), _) => (&c.pr_hunks, head(&c.pr)),
            (None, Some(s)) if self.narrowed() => (&s.pr_hunks, head(&s.pr)),
            _ => (&self.hunk_ids, head(&None)),
        };
        Some(Command::SeenHunks {
            id: self.id().clone(),
            head: head.unwrap_or_default(),
            shown: ids.iter().map(|h| h.hash).collect(),
            hunks: ids
                .iter()
                .map(|h| h.hash)
                .filter(|h| seen.contains(h))
                .collect(),
        })
    }

    /// Colour still queued for this diff waits for nobody (NEX-169), and
    /// a versions diff's files are read for nobody (NEX-347).
    fn on_leave(&self) -> Option<Command> {
        // `-`, `A`, `L` and `:` leave with the keys in the pane.
        self.keep_pick(false);
        // The compare puts its cursor on the file in view (NEX-347).
        if let Some(at) = &self.left_at {
            *at.borrow_mut() = self.path_in_view().map(str::to_owned);
        }
        Some(Command::DiffLeft(self.id().clone()))
    }

    /// Requests that got no answer may have been dropped while the view
    /// was hidden (the session drops the colours of a PR the user left,
    /// NEX-149): ask for them again at the next frame.
    fn came_back(&mut self) {
        // Rows count toward seen marks from now on (NEX-295): the time
        // away was not on screen.
        self.windows.borrow_mut().clear();
        let coloured = &self.coloured;
        self.asked.retain(|p| coloured.contains(p));
        self.ahead.retain(|p| coloured.contains(p));
        // Another PR's card, or the diff's leave, can have stopped the
        // card's read: ask again. What is kept comes at once.
        self.card_asks = self.card.as_ref().is_some_and(Card::reading);
    }

    fn take_message(&mut self) -> Option<Message> {
        self.said.take().map(|(text, bad)| {
            if bad {
                Message::failure(text)
            } else {
                Message::info(text)
            }
        })
    }

    /// How fresh the diff is (NEX-157). A diff is of one head and does
    /// not change, so it is never stale; a moved PR reads the new one.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let at_ms = self.diff.as_ref().map(|d| d.diff.fetched_at_ms);
        Fresh {
            at_ms,
            // A file's text for the lines around its hunks, too (NEX-206).
            reading: self.reading.is_some()
                || self.error.is_none() && (!self.current || at_ms.is_none()),
            connecting: false,
            failed: self.error.as_ref().map(|_| super::status::SYNC_FAILED),
            stale_after_ms: i64::MAX,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    fn typing(&self) -> bool {
        self.pane.as_ref().is_some_and(|p| p.typing)
            || self.menu.is_some()
            || self.search.as_ref().is_some_and(FilterLine::editing)
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        if let Some(p) = self.pane.as_ref().filter(|p| p.typing) {
            return Some(if p.by_alias {
                &PANE_TYPING_F
            } else {
                &PANE_TYPING
            });
        }
        self.search
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    /// The card's read, when the view is back with one that still reads
    /// (NEX-234 part 2). A versions diff still read (NEX-370): the file in
    /// view, when it is not read yet and was not told before.
    fn wants_read_next(&mut self) -> Option<Command> {
        if std::mem::take(&mut self.card_asks)
            && let Some(read) = self.card.as_ref().and_then(Card::read_again)
        {
            return Some(read);
        }
        let v = self.versions.as_ref()?;
        self.compared.as_ref().filter(|w| w.reading)?;
        let i = self.file_at(self.top.get())?;
        if !self.waiting(i) || self.read_next == Some(i) {
            return None;
        }
        self.read_next = Some(i);
        Some(Command::CompareDiffAt {
            id: self.id().clone(),
            a: v.a.clone(),
            b: v.b.clone(),
            file: i,
        })
    }

    fn stopped(&mut self) -> Option<Command> {
        std::mem::take(&mut self.card_left).then(|| Command::LineLeft(self.id().clone()))
    }

    /// The `/` filter's search (NEX-296), when its query, its rows or the
    /// threads changed since the last one.
    fn wants_search(&mut self) -> Option<Command> {
        let q = self.search.as_ref().filter(|q| !q.applied().is_empty())?;
        let rows = self.diff.clone()?;
        let query = q.text().to_owned();
        let (list, places) = (&self.list, &self.thread_places);
        let threads = Arc::clone(
            self.search_threads
                .get_or_insert_with(|| Arc::new(search_texts(list, places))),
        );
        let done = |a: &Asked| a.is_for(&query, &rows, &threads);
        if self.search_asked.as_ref().is_some_and(done)
            || self.found.as_ref().is_some_and(|(a, _)| done(a))
            || self.search_failed.as_ref().is_some_and(done)
        {
            return None;
        }
        let seq = SEARCHES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        self.search_asked = Some(Asked {
            seq,
            query: query.clone(),
            rows: Arc::clone(&rows),
            threads: Arc::clone(&threads),
        });
        Some(Command::DiffSearch {
            seq,
            rows,
            threads,
            query,
        })
    }

    /// NEX-291: the files and their lines, and in the PR's diff how much
    /// was seen here and viewed on GitHub. GitHub's marks for another
    /// head are not known, never "unviewed".
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        let Some(d) = &self.diff else {
            return ["files", "seen", "viewed"]
                .map(|l| Fact::new(l, NOT_KNOWN))
                .to_vec();
        };
        let files = self.files();
        // A versions diff's files not read yet, or with no lines, have no
        // counts: never a sum that holds them as 0 (NEX-347).
        let waiting = (0..files.len()).filter(|&i| self.waiting(i)).count();
        let uncounted = (0..files.len())
            .filter(|&i| !self.waiting(i) && !self.has_counts(i))
            .count();
        let shown = if waiting > 0 {
            format!("{}, {} read", files.len(), files.len() - waiting)
        } else if uncounted > 0 {
            format!("{}, {uncounted} without counts", files.len())
        } else if d.diff.complete() {
            let (adds, dels) = files
                .iter()
                .fold((0, 0), |(a, r), f| (a + f.additions, r + f.deletions));
            format!("{}, +{adds} {}{dels}", files.len(), ctx.theme.icons.minus)
        } else {
            // Lines of the files GitHub listed are not the PR's.
            format!("{} of {}", files.len(), d.diff.files_total)
        };
        // A commit or a versions diff: the PR's progress is not its.
        if self.versions.is_some() || self.shown_commit().is_some() || self.narrowed() {
            return vec![Fact::new("files", shown)];
        }
        // As the header: a moved PR's diff is of an older head.
        let files = Fact::new("files", shown).old_head(!self.current);
        // The header has the lines, and a line of its own the older head.
        let mut facts = vec![files.rest_on_screen()];
        facts.push(Fact::new(
            "seen",
            self.seen_counts().map_or_else(
                || "no lines to see".to_owned(),
                |(done, all, ..)| format!("{done} of {all} files"),
            ),
        ));
        let viewed = match self.marks_said() {
            // The header and the pane say how old they are (#977).
            Some(m) if !m.whole => format!("at least {} of {}", m.viewed, m.files),
            Some(m) if m.not_known > 0 => {
                format!("{} of {}, {} ?", m.viewed, m.files, m.not_known)
            }
            Some(m) => format!("{} of {}", m.viewed, m.files),
            None => NOT_KNOWN.to_owned(),
        };
        facts.push(Fact::new("viewed", viewed));
        facts
    }

    fn crumb(&self) -> Option<super::Crumb> {
        let crumb = super::Crumb::of_pr("diff", self.id());
        Some(match self.range_label() {
            Some(range) => crumb.with(range),
            None => crumb,
        })
    }

    fn thread_place(&self, pr: &PrId, thread: &str) -> Option<String> {
        if pr != self.id() {
            return None;
        }
        self.list
            .iter()
            .find(|th| th.node_id == thread)
            .map(ThreadRecord::place)
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn reopen(&self) -> Option<Command> {
        // A commit still on its way is asked again (review of #370).
        if let Some(c) = self.commit.as_ref().filter(|c| c.reading) {
            return Some(Command::CommitDiff {
                id: self.id().clone(),
                oid: c.asked.clone(),
            });
        }
        // So is the change since my review (NEX-299).
        if let Some(s) = self.since.as_ref().filter(|s| s.reading) {
            return Some(Command::SinceDiff {
                id: self.id().clone(),
                from: s.from.clone(),
                to: s.to.clone(),
            });
        }
        self.read_versions()
            .or_else(|| Some(Command::OpenDiff(self.id().clone())))
    }

    /// A diff read again goes to its file's start; its PR's updates
    /// reach it while hidden.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn subject(&self) -> Subject<'_> {
        // The line cursor's file, while it is on.
        let file = self
            .file_at(self.picked_row().unwrap_or(self.top.get()))
            .and_then(|i| self.files().get(i));
        let path = file.map(|f| (self.pr.pr_ref.full_name.as_str(), f.path.as_str()));
        if let Some(card) = &self.card {
            return card.subject(path);
        }
        Subject {
            path,
            ..Subject::of_pr(&self.pr)
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        match (&self.pane, self.picked.get()) {
            (Some(_), _) => PANE_KEYS,
            (None, Some(_)) if self.picked_pair() => SPLIT_LINE_KEYS,
            (None, Some(_)) => LINE_KEYS,
            (None, None) => KEYS,
        }
    }

    fn available(&self, index: usize) -> bool {
        // The `a` menu takes every key: the header names none of the
        // diff's.
        if self.menu.is_some() {
            return false;
        }
        // The card's Enter opens its PR: it names its own keys.
        if self.card.is_some() && index == UNFOLD {
            return false;
        }
        // The pane's own table (NEX-298).
        if let Some(p) = &self.pane {
            return match index {
                PANE_FOLD => self.has_generated(),
                PANE_NAMES | PANE_BACK | PANE_TREE | PANE_HUNK => true,
                _ => !p.stops.is_empty(),
            };
        }
        // A versions diff is not the PR's: no writes, no Viewed marks
        // (NEX-233).
        if self.versions.is_some() && matches!(index, APPROVE | COMMENT | ACT | UNVIEWED | MARK) {
            return false;
        }
        // A commit's diff is not the PR's either: no line writes, no
        // Viewed marks, no lines around hunks or other order, which read
        // the PR's head (NEX-258).
        if self.commit.is_some()
            && matches!(
                index,
                APPROVE | COMMENT | ACT | UNVIEWED | MARK | ORDER | MORE | WHOLE | UNFOLD
            )
        {
            return false;
        }
        // The change since my review is not the PR's: no lines around
        // hunks or other order, which read the PR's head (NEX-299).
        if self.narrowed() && matches!(index, ORDER | MORE | WHOLE) {
            return false;
        }
        match index {
            COMMITS => return self.versions.is_none() && self.diff.is_some(),
            // Where it can act: a review of mine or a head I looked at
            // (NEX-280); pressed with neither, it says so (`answers`).
            SINCE => {
                return self.versions.is_none()
                    && self.diff.is_some()
                    && (self.since.is_some() || self.since_start().is_some());
            }
            STEP => {
                return self
                    .commit
                    .as_ref()
                    .is_some_and(|c| c.at.is_some() && c.steps.len() > 1);
            }
            _ => {}
        }
        match index {
            // NEX-296: once there are rows to search; Esc while it filters.
            SEARCH => self.diff.is_some(),
            CLEAR => self.search.is_some() || self.picked.get().is_some(),
            LINES => self.has_lines(),
            // While `/` filters, a hunk with a match (NEX-296).
            HUNK => {
                let s = self.shown();
                s.hunks.iter().any(|h| !self.search_folds(s.items[*h]))
            }
            MORE => self.shown().gaps > 0,
            WHOLE => !self.gaps.is_empty(),
            // One file (a versions diff has one): no other file to go
            // to or pick (NEX-280). While `/` filters, one shown.
            PANE | PICK => self.files().len() > 1,
            FILE => (0..self.files().len())
                .filter(|&i| self.file_place(i).is_some())
                .nth(1)
                .is_some(),
            TREE | PATH => !self.files().is_empty(),
            UNVIEWED => self.viewed_known(),
            UNSEEN => !self.hunk_ids.is_empty(),
            // A PR's diff, in the session's order; a versions diff is built
            // in the view's own (NEX-233).
            ORDER => self.versions.is_none() && self.files().len() > 1,
            FOLD => self.has_generated(),
            THREAD => self.shown().threads > 0,
            // Since my review, only threads (NEX-299).
            UNFOLD if self.narrowed() => self.shown().threads > 0,
            ALL_TEXT => self.shown().threads > 0,
            UNFOLD => self.shown().threads > 0 || self.shown().gaps > 0,
            OPEN_THREAD => self.shown().open > 0,
            // A wrapped line shows whole: nothing to scroll (NEX-177).
            SIDEWAYS => !self.wrap || self.picked_pair(),
            // As in the PR view: once the PR's host ID is known, and a
            // review only on an open PR (NEX-231).
            APPROVE => {
                self.node_id.is_some()
                    && super::pr_detail::offered(WriteKind::Approve, &self.pr, self.me.as_deref())
            }
            COMMENT => self.node_id.is_some(),
            // For the head the PR has, as far as gic knows (NEX-297).
            MARK => {
                !self.read_only
                    && self.node_id.is_some()
                    && self.current
                    && !self.files().is_empty()
                    && self.file_here().is_none_or(|i| self.markable(i))
            }
            ACT => self.node_id.is_some() && self.shown().threads > 0,
            WHY => self.says_why() && !self.files().is_empty(),
            _ => true,
        }
    }

    /// `{` and `}` in a diff of one file say it is the first or the
    /// last file.
    fn answers(&self, index: usize) -> bool {
        let free = self.menu.is_none() && self.pane.is_none();
        match index {
            FILE => free && !self.files().is_empty(),
            // `i` says why it has nothing to narrow to (NEX-299).
            SINCE => free && self.versions.is_none() && self.diff.is_some(),
            // In a scope that is not the whole PR, `p` says so.
            WHY => free && !self.says_why(),
            // On a file that is not the PR's, `V` says so.
            MARK => free && self.mark_hidden_here(),
            _ => false,
        }
    }

    /// `V` keeps its cell on a file it cannot mark, so no key moves.
    fn reserved(&self, index: usize) -> bool {
        index == MARK && self.pane.is_none() && self.menu.is_none() && self.mark_hidden_here()
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        self.said = None;
        if self.menu.is_some() {
            return self.menu_key(key);
        }
        if self.card.is_some()
            && let Some(action) = self.card_key(key)
        {
            return action;
        }
        if self.pane.as_ref().is_some_and(|p| p.typing) {
            return self.pane_filter_key(key);
        }
        // The `/` input takes the keys while it has them (NEX-296).
        if self.search.as_ref().is_some_and(FilterLine::editing) {
            let on = self.found().is_some();
            let values = gic_core::complete::Values::default();
            let step = match self.search.as_mut() {
                Some(q) => q.key(key, &values),
                None => filter_line::Step::Kept,
            };
            return self.search_step(step, on);
        }
        // Esc leaves commit steps for the whole PR (founder 2026-11-02);
        // while `/` filters, it clears the filter first.
        if key.code == KeyCode::Esc
            && key.modifiers.is_empty()
            && self.commit.is_some()
            && self.search.is_none()
            && self.pane.is_none()
        {
            self.leave_commits();
            return Action::Consumed;
        }
        // So does Esc since my review (NEX-299), as `C`'s.
        if key.code == KeyCode::Esc
            && key.modifiers.is_empty()
            && self.since.is_some()
            && self.picked.get().is_none()
            && self.search.is_none()
            && self.pane.is_none()
        {
            self.leave_since();
            return Action::Consumed;
        }
        let action = keys::dispatch(self, key);
        // Thread text near the new place wraps before the next key
        // (#657): each key moves over true rows.
        self.wrap_near(None);
        // A key of the diff, on the pane: say why it did nothing (NEX-298).
        // `None`, as no table here runs it.
        if self.pane.is_some()
            && keys::find(PANE_KEYS, &key).is_none()
            && keys::find(KEYS, &key).is_some()
        {
            self.note(PANE_NOTE);
        }
        action
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.menu.is_some() {
            // The menu takes no text, and nothing under it gets it.
            return Action::Consumed;
        }
        if self.search.as_ref().is_some_and(FilterLine::editing) {
            let on = self.found().is_some();
            let step = match self.search.as_mut() {
                Some(q) => q.paste(text),
                None => filter_line::Step::Kept,
            };
            return self.search_step(step, on);
        }
        match self.pane.as_mut().filter(|p| p.typing) {
            Some(p) => {
                p.filter.paste(text);
                self.fill_pane(None);
                Action::Consumed
            }
            None => Action::None,
        }
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        // The user leads now: the diff never moves to resume (NEX-295).
        self.resume = false;
        let top = self.top.get();
        let picked = self.picked.get().is_some();
        if self.pane.is_some() {
            let action = self.run_pane(index, key);
            self.follow_screen();
            self.say_no_line(picked);
            return action;
        }
        let action = self.act(index, key);
        // Where the line cursor goes with the other keys' moves. A commit
        // or another scope has other lines: it ends there.
        match index {
            _ if self.picked.get().is_none() => {}
            SCROLL | LINES | HUNK | UNSEEN | COMMENT => {}
            COMMITS | SINCE => self.picked.set(None),
            THREAD | OPEN_THREAD => self.follow_thread(),
            FILE | UNVIEWED if self.top.get() != top => self.pick_from(self.top.get()),
            ENDS if matches!(key.code, KeyCode::Char('g') | KeyCode::Home) => self.pick_from(0),
            ENDS => self.pick_last(),
            _ => self.follow_screen(),
        }
        self.say_no_line(picked && !matches!(index, CLEAR | COMMITS | SINCE));
        action
    }

    fn update(&mut self, event: &AppEvent) {
        if let (Update::LineOrigin(origin), Some(card)) = (event, &mut self.card) {
            card.take(origin);
            return;
        }
        // NEX-296: a versions diff searches too.
        if let Update::DiffSearched { seq, found } = event {
            self.take_found(*seq, found);
            return;
        }
        if self.versions.is_some() {
            self.update_versions(event);
            return;
        }
        if let Update::Diff {
            id,
            diff,
            current: true,
        } = event
            && id == self.id()
        {
            self.drop_old_marks(&diff.diff.head_oid);
        }
        match event {
            // While a commit shows, the PR's diff waits for `C` or Esc.
            Update::Diff { id, diff, current } if id == self.id() && self.commit.is_some() => {
                if let Some(c) = self.commit.as_mut()
                    && c.at.is_some()
                {
                    c.pr = Some((Arc::clone(diff), *current));
                    c.pr_hunks = hunk_ids(diff);
                    // The answer to `r` came: the commit on screen is as
                    // read as it gets (review of #370).
                    self.current = true;
                } else {
                    self.set_diff(Arc::clone(diff), *current);
                }
            }
            // While the change since my review shows, the PR's diff waits
            // for `i` or Esc (NEX-299).
            Update::Diff { id, diff, current } if id == self.id() && self.narrowed() => {
                if let Some(s) = self.since.as_mut() {
                    s.pr = Some((Arc::clone(diff), *current));
                    s.pr_hunks = hunk_ids(diff);
                }
            }
            Update::Diff { id, diff, current } if id == self.id() => {
                self.set_diff(Arc::clone(diff), *current);
                if self.opens_since == Some(None) {
                    self.opens_since = match self.enter_since() {
                        Action::Send(read) => Some(Some(read)),
                        _ => None,
                    };
                }
            }
            Update::DiffLooked { id, looked } if id == self.id() => {
                // `r` opens the diff again: by then its head is the one
                // looked at. The first answer holds.
                if self.looked_before.is_none() {
                    self.looked_before = Some(looked.clone());
                }
            }
            Update::SinceDiff {
                id,
                from,
                to,
                since,
            } if id == self.id()
                && self
                    .since
                    .as_ref()
                    .is_some_and(|s| s.reading && s.from == *from && s.to == *to) =>
            {
                self.take_since(since);
            }
            Update::SinceDiffFailed {
                id,
                from,
                to,
                message,
            } if id == self.id()
                && self
                    .since
                    .as_ref()
                    .is_some_and(|s| s.reading && s.from == *from && s.to == *to) =>
            {
                self.since = None;
                self.said = Some((
                    format!("the change since your review not read: {}", clean(message)),
                    true,
                ));
            }
            // NEX-258: a commit of the PR, in commit steps.
            Update::CommitDiff {
                id,
                steps,
                at,
                total,
                diff,
            } if id == self.id() && self.commit.is_some() => {
                let (pr, current) = (self.diff.clone(), self.current);
                let hunks = self.hunk_ids.clone();
                if let Some(c) = self.commit.as_mut() {
                    if c.pr.is_none() {
                        c.pr = pr.map(|d| (d, current));
                        c.pr_hunks = hunks;
                    }
                    c.steps = Arc::clone(steps);
                    c.at = Some(*at);
                    c.total = *total;
                    c.reading = false;
                }
                self.set_diff(Arc::clone(diff), true);
                self.top.set(0);
            }
            Update::CommitDiffFailed { id, message, .. }
                if id == self.id() && self.commit.is_some() =>
            {
                self.said = Some((format!("commit not read: {}", clean(message)), true));
                if let Some(c) = self.commit.as_mut() {
                    c.reading = false;
                }
                // Nothing shown yet: back to the whole PR.
                if self.commit.as_ref().is_some_and(|c| c.at.is_none()) {
                    self.commit = None;
                }
            }
            Update::DiffSeen { id, hunks } if id == self.id() => {
                self.seen.borrow_mut().extend(hunks.iter().copied());
                self.seen_read = true;
                self.try_resume();
            }
            Update::DiffFailed { id, message } if id == self.id() => {
                self.error = Some(message.clone());
            }
            // The PR's detail, read after the diff opened, or fresher:
            // its threads show at their lines (NEX-158, NEX-205). A thread
            // keeps its fold, by its ID.
            // The PR's state and host ID too: the writes follow them
            // (NEX-231).
            Update::Pr(view) if view.summary.id == *self.id() => {
                self.pr = view.summary.clone();
                self.node_id = Some(view.node_id.clone());
                let Some(detail) = &view.detail else { return };
                self.thread_commits.clone_from(&detail.thread_commits);
                if detail.threads != self.list {
                    self.list.clone_from(&detail.threads);
                    self.code = view.code.clone();
                    self.wrapped.borrow_mut().clear();
                    if let Some(diff) = self.diff.clone() {
                        self.mark_rows(&diff);
                    }
                }
                // An open menu offers what the thread takes now. The
                // chosen write stays chosen, never its row: a resolve
                // that became an unresolve must not run on Enter.
                if let Some(menu) = self.menu.take() {
                    let chosen = menu.choice.of(menu.items.len()).map(|i| menu.items[i]);
                    let Some(th) = self.list.iter().find(|th| th.node_id == menu.thread) else {
                        self.note("the thread is no longer in the PR");
                        return;
                    };
                    let items = thread_writes(th);
                    match chosen.and_then(|k| items.iter().position(|i| *i == k)) {
                        Some(at) => {
                            let mut choice = Choice::default();
                            for _ in 0..at {
                                choice.down(items.len());
                            }
                            self.menu = Some(ThreadMenu {
                                thread: menu.thread,
                                items,
                                choice,
                            });
                        }
                        None => {
                            self.note("the thread changed on GitHub: a shows what it takes now")
                        }
                    }
                }
            }
            Update::Colours {
                id,
                head_oid,
                files,
            } if id == self.id()
                && self.shown_commit().is_none()
                && !self.narrowed()
                && self
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.diff.head_oid == *head_oid) =>
            {
                self.colour_error = None;
                for (path, lines) in files {
                    self.set_colours(path, lines);
                }
            }
            Update::ColoursFailed { id, message } if id == self.id() => {
                self.colour_error = Some(message.clone());
            }
            // The account's choices: wrap or cut long lines (NEX-177), and
            // the files pane (NEX-258).
            Update::Prefs(prefs) => {
                self.hide_files = prefs.hide_diff_files;
                if self.hide_space != prefs.diff_hide_space {
                    self.hide_space = prefs.diff_hide_space;
                    self.reshow();
                }
                if self.wrap == prefs.diff_no_wrap {
                    self.wrap = !prefs.diff_no_wrap;
                    self.left = 0;
                    self.reshow();
                }
            }
            Update::Viewed { id, viewed } if id == self.id() => {
                self.viewed = Some(Arc::clone(viewed));
                self.viewed_error = None;
                self.map_viewed();
            }
            Update::ViewedFailed { id, message } if id == self.id() => {
                self.viewed_error = Some(message.clone());
            }
            // A file's text for the lines around its hunks (NEX-206).
            Update::Context {
                id,
                head_oid,
                path,
                text,
            } if id == self.id()
                && self
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.diff.head_oid == *head_oid) =>
            {
                let want = self.reading.take_if(|(p, _)| p == path).map(|(_, w)| w);
                let Some(i) = self.files().iter().position(|f| f.path == *path) else {
                    return;
                };
                if !self.text_fits(i, text) {
                    self.said = Some(("the file's text does not match its diff".into(), true));
                    return;
                }
                self.texts.insert(path.clone(), Arc::clone(text));
                match want {
                    Some(want) => self.show_more(i, want),
                    None => self.reshow(),
                }
            }
            Update::ContextFailed { id, path, message } if id == self.id() => {
                if self.reading.as_ref().is_some_and(|(p, _)| p == path) {
                    self.reading = None;
                }
                self.said = Some((format!("lines not read: {}", clean(message)), true));
            }
            _ => {}
        }
    }

    /// The files in view and on the next page, in the user lane; the next
    /// files after them, read ahead in the background lane (NEX-156). A
    /// folded file shows no lines and is not asked for.
    fn wants_colour(&mut self) -> Option<Command> {
        // A versions diff's colours come with it (NEX-233); a commit's
        // lines stay plain: the session's colours are of the PR's head
        // (NEX-258).
        if self.versions.is_some() || self.commit.is_some() || self.narrowed() {
            return None;
        }
        let d = self.diff.clone()?;
        let files = d.files();
        let first = self.file_at(self.top.get()).unwrap_or(0);
        let last = self
            .file_at(self.top.get() + 2 * self.page.get())
            .unwrap_or(first);
        let shown = |i: &usize| self.open_generated || !d.generated[*i];
        let wanted = |f: &FileDiff| f.patch.is_some() && !self.coloured.contains(&f.path);
        let paths: Vec<String> = (first..=last.min(files.len().saturating_sub(1)))
            .filter(shown)
            .map(|i| &files[i])
            .filter(|f| wanted(f) && !self.asked.contains(&f.path))
            .map(|f| f.path.clone())
            .collect();
        let ahead: Vec<String> = (last + 1..files.len())
            .filter(shown)
            .map(|i| &files[i])
            .filter(|f| f.patch.is_some())
            .take(AHEAD)
            .filter(|f| wanted(f) && !self.asked.contains(&f.path) && !self.ahead.contains(&f.path))
            .map(|f| f.path.clone())
            .collect();
        if paths.is_empty() && ahead.is_empty() {
            return None;
        }
        self.asked.extend(paths.iter().cloned());
        self.ahead.extend(ahead.iter().cloned());
        Some(Command::Colour {
            id: self.id().clone(),
            paths,
            ahead,
        })
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        // A frame that draws no rows wraps none (#657).
        self.wrapping.set(false);
        // The tree beside the diff when there is room; else in its place,
        // only while it has the keys (NEX-298). From `FILES_PANE` columns
        // it shows unless hidden (NEX-258); the keys show it too.
        self.body_w.set(body.width);
        // A versions diff holds every file of the compare (NEX-347): it
        // shows the pane as the PR's diff does.
        let open = if body.width >= FILES_PANE {
            !self.hide_files
        } else {
            self.tree
        };
        let beside = body.width >= TREE_BESIDE;
        let pane = self.pane.is_some() || (open && beside);
        let diff_area = match (pane, beside) {
            (false, _) => Some(body),
            (true, false) => {
                self.render_tree(frame, body, ctx);
                None
            }
            (true, true) => {
                let side = (body.width / 3).clamp(24, 48);
                let [tree, gap, rest] = Layout::horizontal([
                    Constraint::Length(side),
                    Constraint::Length(1),
                    Constraint::Fill(1),
                ])
                .areas(body);
                self.render_tree(frame, tree, ctx);
                let bar = vec![Line::raw(ctx.theme.icons.border.vertical_left); height];
                frame.render_widget(Paragraph::new(bar).style(ctx.theme.muted), gap);
                Some(rest)
            }
        };
        if let Some(area) = diff_area {
            self.render_rows(frame, area, ctx);
        }
        // After the rows: they set the width the header's layout is for.
        // While `/` has the keys, its input and what it found (NEX-296).
        match self.search.as_ref().filter(|q| q.editing()) {
            Some(q) => {
                let count = format!("  {} ", self.search_words(ctx.theme));
                let w = u16::try_from(width(&count))
                    .unwrap_or(u16::MAX)
                    .min(head.width / 2);
                let [input, right] =
                    Layout::horizontal([Constraint::Fill(1), Constraint::Length(w)]).areas(head);
                q.render_input(
                    frame,
                    input,
                    ctx.theme,
                    &gic_core::complete::Values::default(),
                );
                frame.render_widget(
                    crate::components::text::Row(Line::styled(count, ctx.theme.warn)),
                    right,
                );
            }
            None => {
                let cols = usize::from(head.width);
                let line = self.header_line(ctx, cols, pane);
                let line = crate::components::text::cut_line(line, cols, ctx.theme.icons.ellipsis);
                frame.render_widget(crate::components::text::Row(line), head);
            }
        }
        if let Some(menu) = &self.menu {
            self.render_menu(frame, body, ctx, menu);
        }
        // After the whole frame, its header too: it shows what was seen
        // before it, and the next one counts what this one showed. A
        // frame that showed no rows (a popup, the tree in their place)
        // breaks every row's time on screen (NEX-295).
        let (from, len) = self.drawn_rows.take().unwrap_or((0, 0));
        self.see(&self.shown().items, from, len, ctx.now_ms);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn viewed_counts_name_github_even_when_marks_are_incomplete() {
        let marks = super::MarksSaid {
            viewed: 1,
            files: 5,
            not_known: 2,
            whole: false,
            old_at: None,
        };
        assert_eq!(marks.said("1/5", 80, 0).0, "at least 1/5 viewed on GitHub");
        let marks = super::MarksSaid {
            whole: true,
            ..marks
        };
        assert_eq!(
            marks.said("1/5", 80, 0).0,
            "1/5 viewed on GitHub, 2 not known"
        );
    }

    use super::*;
    use gic_core::config::IconSet;

    impl Lines {
        fn to_vec(&self) -> Vec<TextLine> {
            self.pieces.iter().flat_map(|p| p.iter().cloned()).collect()
        }
    }
    use gic_core::diff::{FileStatus, PrDiff};
    use gic_proto::{Host, PrRef, PrState};

    /// A view with `threads` and the blocks the cache finds in them.
    pub(super) fn view_with(threads: &[ThreadRecord]) -> DiffView {
        let code = BodiesCode {
            thread_comments: gic_core::cache::threads_code(threads),
            ..BodiesCode::default()
        };
        DiffView::new(pr(), threads, Arc::new(code))
    }

    fn pr() -> PrSummary {
        PrSummary {
            id: PrId {
                host: Host::github_com(),
                repo_db_id: 1,
                number: 2,
            },
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: "o/r".into(),
                number: 2,
            },
            title: "t".into(),
            author_login: None,
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        }
    }

    fn file(path: &str, patch: &str) -> FileDiff {
        FileDiff {
            path: path.into(),
            previous_path: None,
            status: FileStatus::Modified,
            additions: 1,
            deletions: 1,
            patch: Some(patch.into()),
            blob_oid: None,
        }
    }

    /// The rows as core builds them off the UI loop.
    fn rows(diff: PrDiff) -> Arc<DiffRows> {
        Arc::new(DiffRows::new(diff))
    }

    fn view() -> DiffView {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+q"),
                    file("c.rs", "@@ -1 +1 @@\n-m\n+n"),
                ],
                files_total: 3,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    fn press(v: &mut DiffView, code: KeyCode) {
        v.handle_key(KeyEvent::from(code));
    }

    fn said(v: &DiffView) -> Option<&str> {
        v.said.as_ref().map(|(s, _)| s.as_str())
    }

    /// NEX-258: a file too large to show has no line rows, but the rail
    /// still marks what it changes, from GitHub's counts. A versions
    /// diff has no counts for it: nothing is marked.
    #[test]
    fn the_rail_counts_a_file_without_lines() {
        let mut big = file("big.json", "");
        big.patch = None;
        big.deletions = 0;
        let d = rows(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![big],
            files_total: 1,
            fetched_at_ms: 0,
            blob_oids_known: true,
        });
        let items: Vec<Item> = (0..d.rows.len()).map(Item::Row).collect();
        assert!(matches!(d.rows.last(), Some(Row::Note(_))), "{:?}", d.rows);
        assert_eq!(marks(&items, &d, true).last(), Some(&[1, 0, 0, 0]));
        assert_eq!(marks(&items, &d, false).last(), Some(&[0, 0, 0, 0]));
    }

    /// NEX-300: the path in a move's head is host text, so it is
    /// cleaned. A renamed file's removed lines had its old name.
    #[test]
    fn a_moves_head_cleans_its_path() {
        let line = "let total = compute_the_total();";
        let mut old = file("new\u{202e}.rs", &format!("@@ -1,2 +1 @@\n x\n-{line}"));
        old.previous_path = Some("old\u{202e}\u{1b}[31m.rs".into());
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![old, file("b.rs", &format!("@@ -1 +1,2 @@\n x\n+{line}"))],
                files_total: 2,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let theme = crate::theme::Theme::new(IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        let m = v.diff.as_ref().unwrap().moves.list[0];
        let words = |row| v.moved_line(row, &ctx, 1, 120).to_string();
        let head = words(m.new.row);
        assert!(head.contains("⇄ moved from old"), "{head:?}");
        assert!(head.ends_with(" 2"), "{head:?}");
        assert!(!head.contains(['\u{202e}', '\u{1b}']), "{head:?}");
        assert!(words(m.old.row).ends_with("⇄ moved to b.rs 2"));
    }

    /// NEX-257 audit: the same diff again (a fresh fetch after the stored
    /// copy, `r`) keeps the line on top, not the file's header. A line the
    /// new diff no longer has falls back to its file's header.
    #[test]
    fn a_new_copy_of_the_diff_keeps_the_line_on_top() {
        let mut v = view();
        let again = |v: &mut DiffView, patch: &str| {
            v.set_diff(
                rows(PrDiff {
                    head_oid: "a".repeat(40),
                    base_oid: "b".repeat(40),
                    base_ref: None,
                    files: vec![
                        file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                        file("b.rs", patch),
                        file("c.rs", "@@ -1 +1 @@\n-m\n+n"),
                    ],
                    files_total: 3,
                    fetched_at_ms: 0,
                    blob_oids_known: true,
                }),
                true,
            );
        };
        v.top.set(7);
        assert!(matches!(v.row(7), Some(Row::Line(_))), "a line of b.rs");
        again(&mut v, "@@ -5 +5 @@\n-p\n+q");
        assert_eq!(v.top.get(), 7, "the same line stays on top");
        again(&mut v, "@@ -50 +50 @@\n-p\n+q");
        assert_eq!(v.top.get(), 5, "the line is gone: b.rs's header");
    }

    /// NEX-258: `O` asks for the next order, and the diff in that order
    /// keeps the line on top: the session builds the rows again with
    /// every file index in the new order. A versions diff has no `O`.
    #[test]
    fn the_order_key_keeps_the_line_on_top() {
        let mut v = view();
        v.top.set(7);
        let Some(Row::Line(before)) = v.row(7).cloned() else {
            panic!("a line of b.rs")
        };
        let sent = v.handle_key(KeyEvent::from(KeyCode::Char('O')));
        assert!(
            matches!(
                sent,
                Action::Send(Command::DiffOrder {
                    order: Order::Largest,
                    ..
                })
            ),
            "{sent:?}"
        );
        assert_eq!(said(&v), Some("file order: largest first"));
        v.set_diff(ordered(Order::Largest), true);
        let paths: Vec<&str> = v.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["c.rs", "a.rs", "b.rs"]);
        assert_eq!(v.row(v.top.get()), Some(&Row::Line(before)), "b.rs's line");
        assert_eq!(v.file_at(v.top.get()), Some(2));
        press(&mut v, KeyCode::Char('}'));
        assert_eq!(said(&v), Some("this is the last file"));
        let sent = v.handle_key(KeyEvent::from(KeyCode::Char('O')));
        assert!(
            matches!(
                sent,
                Action::Send(Command::DiffOrder {
                    order: Order::TestsLast,
                    ..
                })
            ),
            "{sent:?}"
        );
    }

    /// The sample diff with a larger `c.rs`, in `order`.
    fn ordered(order: Order) -> Arc<DiffRows> {
        let mut big = file("c.rs", "@@ -1 +1 @@\n-m\n+n");
        big.additions = 9;
        Arc::new(DiffRows::ordered(
            PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+q"),
                    big,
                ],
                files_total: 3,
                fetched_at_ms: 0,
                blob_oids_known: true,
            },
            order,
        ))
    }

    /// Review of #347: a new order of the same old diff keeps the failed
    /// fetch's reason (the header must not say "updating" while nothing
    /// runs) and the syntax colour, which moves with its file. At the very
    /// top the new first file shows. `r` clears the failure.
    #[test]
    fn a_new_order_keeps_the_failure_and_the_colour() {
        let run = || {
            Some(vec![gic_core::syntax::Run {
                start: 0,
                end: 1,
                colour: Colour {
                    index: Some(3),
                    role: gic_core::syntax::Role::Type,
                },
            }])
        };
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(ordered(Order::Path), false);
        v.error = Some("rate limited".into());
        v.set_colours("c.rs", &[run(), run()]);
        assert!(
            v.paint[11..13].iter().all(Option::is_some),
            "c.rs's lines, last"
        );
        assert_eq!(v.top.get(), 0);
        v.set_diff(ordered(Order::Largest), false);
        assert_eq!(v.files()[0].path, "c.rs");
        assert_eq!(v.error.as_deref(), Some("rate limited"));
        assert!(
            v.paint[2..4].iter().all(Option::is_some),
            "c.rs's lines, first"
        );
        assert!(v.paint[4..].iter().all(Option::is_none));
        assert!(v.coloured.contains("c.rs"), "not asked again");
        assert_eq!(v.top.get(), 0, "the new first file");
        let sent = v.handle_key(KeyEvent::from(KeyCode::Char('r')));
        assert!(
            matches!(sent, Action::Send(Command::OpenDiff(_))),
            "{sent:?}"
        );
        assert_eq!((v.error.as_deref(), v.current), (None, false));
    }

    /// NEX-156: `}` and `{` always go to the next or the previous file's
    /// header, also from inside a file. At the last or the first file
    /// nothing moves and the header says so.
    #[test]
    fn braces_jump_between_files() {
        let mut v = view();
        assert_eq!(v.layout().files, [0, 5, 9]);
        press(&mut v, KeyCode::Char('}'));
        assert_eq!(v.top.get(), 5);
        press(&mut v, KeyCode::Char('}'));
        assert_eq!((v.top.get(), said(&v)), (9, None));
        press(&mut v, KeyCode::Char('}'));
        assert_eq!((v.top.get(), said(&v)), (9, Some("this is the last file")));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top.get(), 5, "inside a file: to the file before");
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top.get(), 0);
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!((v.top.get(), said(&v)), (1, Some("this is the first file")));
    }

    /// NEX-156: `]` and `[` move between hunks, across files; the hunk
    /// shows on the second line, under the file's header. From inside a
    /// file they go to the next or the previous hunk of the scroll; at the
    /// ends nothing moves and the header says so.
    #[test]
    fn brackets_jump_between_hunks() {
        let mut v = view();
        assert_eq!(v.layout().hunks, [1, 6, 10]);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(v.top.get(), 5);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(v.top.get(), 9);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!((v.top.get(), said(&v)), (9, Some("this is the last hunk")));
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top.get(), 5);
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top.get(), 0);
        press(&mut v, KeyCode::Char('['));
        assert_eq!((v.top.get(), said(&v)), (0, Some("this is the first hunk")));

        // Two hunks in one file: from inside the first, to the second.
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                files: vec![file("a.rs", "@@ -1 +1 @@\n-a\n+b\n@@ -10 +10 @@\n-c\n+d")],
                files_total: 1,
                ..view().diff.unwrap().diff.clone()
            }),
            true,
        );
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(v.top.get(), 3, "hunk 2 shows under the header");
        assert!(matches!(v.row(v.top.get() + 1), Some(Row::Hunk(_))));
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top.get(), 0);
    }

    /// NEX-258: a hunk is seen once its first and last lines have been on
    /// screen; the next frame marks it, `saves` hands its hash over once,
    /// and `U` goes to the next hunk not seen. Stored marks count; a hunk
    /// whose lines changed is new again.
    #[test]
    fn hunks_on_screen_are_seen_and_u_goes_to_the_next_unseen() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        // Each screen stays long enough to count (NEX-295): a frame, and
        // one more `SEEN_AFTER_MS` later.
        let clock = Cell::new(0);
        let draw = |v: &DiffView, rows: u16| {
            let mut term = Terminal::new(TestBackend::new(60, rows)).unwrap();
            let links = crate::components::Links::default();
            let selection = Cell::new(None);
            for _ in 0..2 {
                let ctx = Ctx {
                    me: None,
                    theme: &theme,
                    now_ms: clock.get(),
                    account: None,
                    narrow: false,
                    links: &links,
                    blocked: None,
                    selection: &selection,
                    follows: None,
                };
                term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
                clock.set(clock.get() + SEEN_AFTER_MS);
            }
            term.backend().to_string()
        };
        let hash = |path: &str, lines: &[(char, &str)]| {
            gic_core::seen::hunk_hash(path, lines.iter().copied())
        };
        let a = hash("a.rs", &[(' ', "x"), ('-', "y"), ('+', "z")]);
        let b = hash("b.rs", &[('-', "p"), ('+', "q")]);
        let mut v = view();
        // The header and a.rs: its header, its hunk's head and three lines.
        let first = draw(&v, 6);
        assert!(first.contains("not seen"), "{first}");
        // All the diff's hunks and its head go along (`seen::put`).
        let shown: Vec<u64> = v.hunk_ids.iter().map(|h| h.hash).collect();
        assert!(shown.contains(&b), "{shown:?}");
        assert_eq!(
            v.saves(),
            Some(Command::SeenHunks {
                id: v.id().clone(),
                head: "a".repeat(40),
                shown,
                hunks: vec![a],
            })
        );
        assert_eq!(v.saves(), None, "saved once");
        let again = draw(&v, 6);
        assert!(again.contains("✓ seen"), "{again}");
        press(&mut v, KeyCode::Char('U'));
        assert_eq!(v.top.get(), 7 - 2, "b.rs's first line on the third row");
        let _ = draw(&v, 6);
        assert_eq!(
            v.saves()
                .map(|c| matches!(c, Command::SeenHunks { hunks, .. } if hunks == [a, b])),
            Some(true)
        );
        press(&mut v, KeyCode::Char('U'));
        let _ = draw(&v, 6);
        let _ = v.saves();
        press(&mut v, KeyCode::Char('U'));
        assert_eq!(said(&v), Some("every hunk is seen"));

        // Stored marks: b.rs is seen, so `U` goes past it.
        let mut v = view();
        v.update(&Update::DiffSeen {
            id: v.id().clone(),
            hunks: vec![a, b],
        });
        press(&mut v, KeyCode::Char('U'));
        assert_eq!(v.top.get(), 11 - 2, "c.rs's first line on the third row");
        // A hunk whose lines changed is another hunk.
        assert_ne!(b, hash("b.rs", &[('-', "p"), ('+', "Q")]));
    }

    /// NEX-258: the files tree says how much of each file has been seen:
    /// all its hunks, some, or none.
    #[test]
    fn the_tree_shows_each_files_seen_hunks() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        let mut v = view();
        let a = gic_core::seen::hunk_hash("a.rs", [(' ', "x"), ('-', "y"), ('+', "z")]);
        v.update(&Update::DiffSeen {
            id: v.id().clone(),
            hunks: vec![a],
        });
        press(&mut v, KeyCode::Char('t'));
        let mut term = Terminal::new(TestBackend::new(60, 8)).unwrap();
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let screen = term.backend().to_string();
        let row = |name: &str| {
            screen
                .lines()
                .find(|l| l.contains(name))
                .unwrap_or_default()
                .to_owned()
        };
        // NEX-258: the seen mark comes before the name (B1).
        assert!(row("a.rs").contains("✓ a.rs"), "{screen}");
        assert!(row("b.rs").contains("◦ b.rs"), "{screen}");
    }

    /// NEX-258 review: a jump past a long hunk's middle does not see it;
    /// scrolling through it does. The row under the sticky file header is
    /// not on screen.
    #[test]
    fn a_jump_past_a_long_hunk_does_not_see_it() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        // Each screen stays long enough to count (NEX-295).
        let clock = Cell::new(0);
        let draw = |v: &DiffView| {
            let mut term = Terminal::new(TestBackend::new(60, 8)).unwrap();
            let links = crate::components::Links::default();
            let selection = Cell::new(None);
            for _ in 0..2 {
                let ctx = Ctx {
                    me: None,
                    theme: &theme,
                    now_ms: clock.get(),
                    account: None,
                    narrow: false,
                    links: &links,
                    blocked: None,
                    selection: &selection,
                    follows: None,
                };
                term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
                clock.set(clock.get() + SEEN_AFTER_MS);
            }
        };
        let long: String = (1..=30).map(|n| format!("\n+l{n}")).collect();
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", &format!("@@ -0,0 +1,30 @@{long}")),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+q"),
                ],
                files_total: 2,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let both = |c: &Option<Command>| matches!(c, Some(Command::SeenHunks { hunks, .. }) if hunks.len() == 2);
        draw(&v);
        // To b.rs's hunk, then back up a few lines: a.rs's last lines are
        // on screen, but its middle never was.
        press(&mut v, KeyCode::Char(']'));
        draw(&v);
        for _ in 0..3 {
            press(&mut v, KeyCode::Char('k'));
            draw(&v);
        }
        let seen = v.saves();
        assert!(!both(&seen), "{seen:?}");
        // Back to the top and down a line at a time: a.rs is seen too.
        press(&mut v, KeyCode::Char('g'));
        for _ in 0..40 {
            draw(&v);
            press(&mut v, KeyCode::Char('j'));
        }
        draw(&v);
        assert!(both(&v.saves()), "both hunks seen after the scroll");
    }

    /// The first line names the file in view, with its place, once its
    /// header has scrolled away (NEX-156).
    #[test]
    fn the_file_in_view_keeps_its_header() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        let screen = |v: &DiffView| {
            let mut term = Terminal::new(TestBackend::new(60, 5)).unwrap();
            let links = crate::components::Links::default();
            let selection = Cell::new(None);
            let ctx = Ctx {
                me: None,
                theme: &theme,
                now_ms: 0,
                account: None,
                narrow: false,
                links: &links,
                blocked: None,
                selection: &selection,
                follows: None,
            };
            term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
            let buf = term.backend().buffer().clone();
            (0..5)
                .map(|y| {
                    (0..60)
                        .map(|x| buf[(x, y)].symbol().to_owned())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let mut v = view();
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('j'));
        let rows = screen(&v);
        assert!(
            rows[1].starts_with("─ M b.rs  +1 −1 · not seen · file 2/3 ──"),
            "{rows:?}"
        );
        assert!(rows[2].contains("+ q"), "{rows:?}");
    }

    /// NEX-298: `f` is `/` in the pane: text, Enter, and the diff jumps.
    #[test]
    fn f_filters_the_names_and_jumps() {
        let mut v = view();
        press(&mut v, KeyCode::Char('f'));
        for c in "c.r".chars() {
            press(&mut v, KeyCode::Char(c));
        }
        press(&mut v, KeyCode::Enter);
        assert!(v.pane.is_none());
        assert_eq!(v.top.get(), 9);
    }

    /// Far down a long list, the pane shows the rows around its cursor,
    /// and Enter jumps to the chosen file (NEX-146, NEX-298).
    #[test]
    fn the_pane_shows_every_row_far_down_the_list() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut v = DiffView::new(pr(), &[], Arc::default());
        let files: Vec<FileDiff> = (0..40)
            .map(|i| file(&format!("f{i:02}.rs"), "@@ -1 +1 @@\n-a\n+b"))
            .collect();
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files,
                files_total: 40,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        press(&mut v, KeyCode::Char('f'));
        for _ in 0..30 {
            press(&mut v, KeyCode::Down);
        }
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        let mut term = Terminal::new(TestBackend::new(80, 30)).unwrap();
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let screen = term.backend().to_string();
        // The rows up to the chosen one, which sits in the middle.
        for i in 18..=30 {
            assert!(screen.contains(&format!("f{i}.rs")), "f{i}.rs:\n{screen}");
        }
        press(&mut v, KeyCode::Enter);
        assert_eq!(v.file_at(v.top.get()), Some(30));
    }

    /// NEX-298: a move in the pane builds none of the diff's rows again:
    /// a key must repaint in 16 ms at any size of diff.
    #[test]
    fn a_move_in_the_pane_builds_no_rows() {
        let mut v = view();
        press(&mut v, KeyCode::Tab);
        drop(v.shown());
        assert!(!v.dirty.get());
        press(&mut v, KeyCode::Char('j'));
        assert_eq!(v.pane.as_ref().map(|p| p.filter.chosen()), Some(1));
        assert!(!v.dirty.get(), "the rows were marked to build again");
    }

    /// A new diff keeps the view on the same file.
    #[test]
    fn a_new_diff_keeps_the_file_in_view() {
        let mut v = view();
        press(&mut v, KeyCode::Char('}'));
        let mut next = v.diff.as_ref().unwrap().diff.clone();
        next.files.insert(0, file("0.rs", "@@ -1 +1 @@\n-a\n+b"));
        v.set_diff(rows(next), true);
        assert_eq!(
            v.file_at(v.top.get())
                .map(|i| v.files()[i].path.clone())
                .as_deref(),
            Some("b.rs")
        );
    }

    #[test]
    fn threads_mark_their_lines_on_the_right_side() {
        let thread = |side: &str, line| ThreadRecord {
            node_id: "T".into(),
            path: "a.rs".into(),
            line: Some(line),
            original_line: None,
            start_line: None,
            diff_side: Some(side.into()),
            is_resolved: false,
            is_outdated: false,
            comments: vec![],
            comments_total: 0,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        };
        let marked = |threads: &[ThreadRecord]| {
            let mut v = view_with(threads);
            v.set_diff(view().diff.unwrap(), true);
            let lines: Vec<(LineKind, bool)> = v
                .diff
                .as_ref()
                .unwrap()
                .rows
                .iter()
                .enumerate()
                .filter_map(|(at, r)| match r {
                    Row::Line(l) => Some((l.kind, v.threads.contains(&at))),
                    _ => None,
                })
                .take(3)
                .collect();
            (lines, v.file_threads[0])
        };
        use LineKind::*;
        // Line 2 of the new file is the added line; of the old, the removed.
        assert_eq!(
            marked(&[thread("RIGHT", 2)]),
            (vec![(Context, false), (Removed, false), (Added, true)], 1)
        );
        assert_eq!(
            marked(&[thread("LEFT", 2)]),
            (vec![(Context, false), (Removed, true), (Added, false)], 1)
        );
    }

    /// A review thread on `path`, with one comment per text.
    pub(super) fn thread_on(
        id: &str,
        path: &str,
        line: Option<u64>,
        resolved: bool,
        texts: &[&str],
    ) -> ThreadRecord {
        ThreadRecord {
            node_id: id.into(),
            path: path.into(),
            line,
            original_line: Some(7),
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: resolved,
            is_outdated: line.is_none(),
            comments: texts
                .iter()
                .enumerate()
                .map(|(i, t)| gic_core::cache::CommentRecord {
                    db_id: i as u64,
                    author_login: Some("lena".into()),
                    author_kind: gic_proto::AuthorKind::User,
                    body: (*t).into(),
                    created_at_ms: 0,
                    published_at_ms: None,
                    diff_hunk: String::new(),
                    author_association: None,
                    state: None,
                    minimized: Some(false),
                    minimized_reason: None,
                })
                .collect(),
            comments_total: texts.len() as u64,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        }
    }

    fn with_threads(threads: &[ThreadRecord]) -> DiffView {
        let mut v = view_with(threads);
        v.set_diff(view().diff.unwrap(), true);
        v
    }

    /// NEX-205: each thread has its own row after the row of its line;
    /// one whose line is not in the diff (outdated) shows under its file's
    /// header. The file header counts threads, not lines with threads.
    #[test]
    fn threads_show_after_their_lines() {
        let v = with_threads(&[
            thread_on("T1", "a.rs", Some(2), false, &["Why z?"]),
            thread_on("T2", "a.rs", Some(2), true, &["Fine."]),
            thread_on("T3", "b.rs", None, false, &["Old."]),
        ]);
        use Item::{Row as R, Thread as T};
        assert_eq!(
            v.shown().items,
            [
                R(0),
                R(1),
                R(2),
                R(3),
                R(4),
                T(0),
                T(1),
                R(5),
                T(2),
                R(6),
                R(7),
                R(8),
                R(9),
                R(10),
                R(11),
                R(12)
            ]
        );
        assert_eq!(v.file_threads, [2, 1, 0]);
        // Headers and hunks keep their places among the rows on screen.
        assert_eq!(v.shown().files, [0, 7, 12]);
        assert_eq!(v.shown().hunks, [1, 9, 13]);
    }

    /// NEX-205: a thread's row starts with its first words, past a code
    /// fence such as a suggestion's.
    #[test]
    fn a_thread_row_skips_a_code_fence() {
        let v = with_threads(&[thread_on(
            "T",
            "a.rs",
            Some(2),
            false,
            &["```suggestion\n    let z = 1;\n```"],
        )]);
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        let links = super::super::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        let row = v.thread_row(0, false, false, &ctx, 1, 80);
        let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains(": let z = 1;"), "{text}");
    }

    /// NEX-205: a folded generated file's threads show under its fold, so
    /// folding never hides a thread.
    #[test]
    fn a_folded_file_keeps_its_threads_in_view() {
        let mut v = view_with(&[thread_on("T", "Cargo.lock", Some(1), false, &["Pin it."])]);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("Cargo.lock", "@@ -1 +1 @@\n-a\n+b")],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let items = v.shown().items.clone();
        let fold = v
            .diff
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .position(|r| *r == Row::Folded);
        let at = items.iter().position(|it| *it == Item::Thread(0)).unwrap();
        assert_eq!(items[at - 1], Item::Row(fold.unwrap()), "{items:?}");
    }

    /// NEX-205: `n` and `N` go to open threads only, across files, and
    /// Ctrl-n to any thread; each puts it on the third row and chooses it.
    /// Enter unfolds the chosen thread at the same place, with each
    /// comment's author and text; Enter again folds it.
    #[test]
    fn n_goes_to_open_threads_and_enter_unfolds_them() {
        let mut v = with_threads(&[
            thread_on("T1", "a.rs", Some(2), false, &["Why z?", "Because."]),
            thread_on("T2", "a.rs", Some(2), true, &["Fine."]),
            thread_on("T3", "c.rs", Some(1), false, &["And here?"]),
        ]);
        let place = |v: &DiffView, k: usize| {
            v.shown()
                .items
                .iter()
                .position(|it| *it == Item::Thread(k))
                .unwrap()
        };
        press(&mut v, KeyCode::Char('n'));
        // On the fourth row: the hunk's head sticks over the second, and
        // the thread's line shows on the third (NEX-295).
        assert_eq!(
            (v.top.get() + 3, v.chosen.as_deref()),
            (place(&v, 0), Some("T1"))
        );
        press(&mut v, KeyCode::Char('n'));
        assert_eq!(
            v.chosen.as_deref(),
            Some("T3"),
            "the resolved one is skipped"
        );
        press(&mut v, KeyCode::Char('n'));
        assert_eq!(said(&v), Some("no open thread below"));
        press(&mut v, KeyCode::Char('N'));
        assert_eq!(v.chosen.as_deref(), Some("T1"));
        v.handle_key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL));
        assert_eq!(
            v.chosen.as_deref(),
            Some("T2"),
            "Ctrl-n visits resolved ones"
        );
        press(&mut v, KeyCode::Char('N'));
        assert_eq!(v.chosen.as_deref(), Some("T1"));

        let (top, at) = (v.top.get(), place(&v, 0));
        press(&mut v, KeyCode::Enter);
        assert_eq!((v.top.get(), place(&v, 0)), (top, at), "it stays in place");
        let text: Vec<TextLine> = v.shown().texts[&0].to_vec();
        assert_eq!(
            text,
            [
                TextLine::Author(0),
                TextLine::Body("Why z?".into()),
                TextLine::Author(1),
                TextLine::Body("Because.".into())
            ]
        );
        assert_eq!(v.shown().items[at + 1], Item::Text(0, 0));
        press(&mut v, KeyCode::Enter);
        assert!(v.shown().texts.is_empty(), "folded again");
    }

    /// A view of one file with a 150-char added line, at `cols` columns.
    fn long_view(cols: usize) -> DiffView {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.cols.set(cols);
        let long = format!("+let x = \"{}\";", "y".repeat(140));
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", &format!("@@ -1,2 +1,3 @@\n x\n{long}\n z"))],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    /// NEX-177: a long line wraps into rows of its own, so no change hides
    /// past the right edge; `w` cuts it again (and h/l scroll) and asks the
    /// session to save the choice. The account's saved choice applies.
    /// #688: a wrapped line's rows are counted as ratatui draws them. A
    /// line counted as one row without measuring takes at most `room`
    /// cells (the Khmer sign U+17D8 takes 3 cells: half as many chars as
    /// cells did not fit), and so does each measured row; the rows hold
    /// the whole line. No char takes more cells than bytes, which the
    /// count without measuring stands on.
    #[test]
    fn a_line_counted_as_one_row_is_drawn_in_one_row() {
        for unit in super::super::text::HOSTILE {
            let text = gic_core::text::shown_code(&unit.repeat(3));
            for room in 1..=64 {
                match Pieces::of(&text, room) {
                    Pieces::Rows(1) => assert!(width(&text) <= room, "{text:?} in {room}"),
                    Pieces::Rows(_) => assert!(text.is_ascii(), "{text:?} in {room}"),
                    Pieces::Measured(at) => {
                        let ends = at.iter().skip(1).map(|(_, b)| *b).chain([text.len()]);
                        for ((_, from), to) in at.iter().zip(ends).take(WRAP_ROWS) {
                            let row = &text[*from..to];
                            // One unit wider than the row has a row of
                            // its own (a wide char in a row of 1 cell).
                            let span = Span::raw(row);
                            let drawn = units(&span, room).filter(|u| u.2 > 0);
                            assert!(
                                width(row) <= room || drawn.count() == 1,
                                "{row:?} of {text:?} in {room}"
                            );
                        }
                    }
                }
            }
        }
        for c in (0x80..=0x10FFFF).filter_map(char::from_u32) {
            let text = c.to_string().repeat(4);
            let room = text.len();
            if !c.is_control() {
                assert_eq!(Pieces::of(&text, room), Pieces::Rows(1));
                assert!(width(&text) <= room, "U+{:04X}", c as u32);
            }
        }
    }

    #[test]
    fn long_lines_wrap_and_w_cuts_them() {
        let mut v = long_view(60);
        // 60 columns less the numbers and the sign: 51 per row, so the
        // 150-char line takes 3 rows.
        let wraps = |v: &DiffView| {
            v.shown()
                .items
                .iter()
                .filter(|it| matches!(it, Item::Wrap(..)))
                .count()
        };
        assert_eq!(wraps(&v), 2);
        assert!(!v.available(SIDEWAYS), "nothing to scroll");
        let sent = v.handle_key(KeyEvent::from(KeyCode::Char('w')));
        assert!(matches!(sent, Action::Send(Command::DiffWrap(false))));
        assert_eq!(wraps(&v), 0);
        assert!(v.available(SIDEWAYS));
        let mut prefs = gic_core::prefs::Prefs::default();
        v.update(&Update::Prefs(prefs.clone()));
        assert_eq!(wraps(&v), 2, "the saved choice: wrap");
        prefs.diff_no_wrap = true;
        v.update(&Update::Prefs(prefs));
        assert_eq!(wraps(&v), 0, "the saved choice: cut");
    }

    /// NEX-177: a line longer than `WRAP_ROWS` rows (a minified file)
    /// stops there, and its last row ends in the cut mark, so nothing is
    /// hidden silently. A measured (non-ASCII) line does the same.
    #[test]
    fn a_line_past_the_row_limit_ends_in_the_cut_mark() {
        for lead in ["", "✓"] {
            let mut v = DiffView::new(pr(), &[], Arc::default());
            v.cols.set(60);
            let long = format!("+{lead}{}", "y".repeat(53 * (WRAP_ROWS + 3)));
            v.set_diff(
                rows(PrDiff {
                    head_oid: "a".repeat(40),
                    base_oid: "b".repeat(40),
                    base_ref: None,
                    files: vec![file("a.rs", &format!("@@ -0,0 +1 @@\n{long}"))],
                    files_total: 1,
                    fetched_at_ms: 0,
                    blob_oids_known: true,
                }),
                true,
            );
            let shown = v.shown();
            let wraps: Vec<usize> = shown
                .items
                .iter()
                .filter_map(|it| match it {
                    Item::Wrap(_, k) => Some(*k),
                    _ => None,
                })
                .collect();
            assert_eq!(wraps.len(), WRAP_ROWS - 1, "{lead:?}");
            let l = v.drawn(2);
            assert_eq!(l.kind, LineKind::Added, "the line");
            let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
            let links = super::super::Links::default();
            let selection = Cell::new(None);
            let ctx = Ctx {
                me: None,
                theme: &theme,
                now_ms: 0,
                account: None,
                narrow: false,
                links: &links,
                blocked: None,
                selection: &selection,
                follows: None,
            };
            let text = |piece| {
                let row = v.line_row(&l, piece, &ctx, 1, 60, &shown.starts);
                row.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            };
            assert!(
                text(WRAP_ROWS - 1).ends_with('⋯'),
                "{lead:?}: {}",
                text(WRAP_ROWS - 1)
            );
            assert!(!text(WRAP_ROWS - 2).contains('⋯'), "{lead:?}");
        }
    }

    /// NEX-177: from 160 columns a hunk's removed and added lines pair up
    /// side by side, and a context line is on both sides; a file that only
    /// adds stays unified. `s` cycles auto, unified and split.
    #[test]
    fn wide_diffs_split_and_s_cycles_the_layout() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.cols.set(SPLIT_FROM);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                    file("d.rs", "@@ -0,0 +1 @@\n+new"),
                ],
                files_total: 2,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        use Item::{Pair, Row as R};
        let items = |v: &DiffView| v.shown().items.clone();
        assert_eq!(
            items(&v),
            [
                R(0),
                R(1),
                Pair(Some(2), Some(2), 0),
                Pair(Some(3), Some(4), 0),
                R(5),
                R(6),
                R(7)
            ]
        );
        press(&mut v, KeyCode::Char('s'));
        assert_eq!(items(&v), (0..8).map(R).collect::<Vec<_>>(), "unified");
        press(&mut v, KeyCode::Char('s'));
        v.cols.set(80);
        assert!(v.shown().split, "split, also narrow");
        press(&mut v, KeyCode::Char('s'));
        assert!(!v.shown().split, "auto: unified under 160 columns");
    }

    /// NEX-177: when the width changes, the rows are built again and the
    /// line on top stays on top, though wrapped lines take more or fewer
    /// rows above it.
    #[test]
    fn the_line_on_top_stays_on_top_when_the_width_changes() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.cols.set(60);
        // Three long lines, the line `z`, then twenty short ones.
        let long = format!("+let x = \"{}\";", "y".repeat(140));
        let mut patch = format!("@@ -1,21 +1,24 @@\n{long}\n{long}\n{long}\n z");
        for i in 0..20 {
            patch.push_str(&format!("\n line {i}"));
        }
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", &patch)],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        // `z` is row 5 of the diff.
        let at = v.place_of_row(5).unwrap();
        v.top.set(at);
        v.cols.set(120);
        let shown = v.shown();
        assert_eq!(shown.items[v.top.get()], Item::Row(5));
        assert!(v.top.get() < at, "fewer rows above it");
    }

    /// NEX-155: a file takes syntax colour on every line or on none, so it
    /// never mixes coloured lines with plain ones.
    #[test]
    fn a_file_takes_colour_on_every_line_or_none() {
        let run = || {
            Some(vec![gic_core::syntax::Run {
                start: 0,
                end: 1,
                colour: Colour {
                    index: Some(3),
                    role: gic_core::syntax::Role::Type,
                },
            }])
        };
        let mut v = view();
        v.set_colours("a.rs", &[run(), None, run()]);
        assert!(v.paint.iter().all(Option::is_none));
        v.set_colours("a.rs", &[run(), run(), run()]);
        assert_eq!(v.paint.iter().filter(|p| p.is_some()).count(), 3);
    }

    /// NEX-47: word-level changes are found once, when the diff arrives,
    /// and kept in the rows; a frame only reads them.
    #[test]
    fn changed_words_are_found_when_the_diff_arrives() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", "@@ -1,2 +1,2 @@\n x\n-call(a)\n+call(a, b)")],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let changed: Vec<(LineKind, Vec<(usize, usize)>)> = v
            .diff
            .as_ref()
            .unwrap()
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::Line(l) => {
                    Some((l.kind, l.changed.iter().map(|r| (r.start, r.end)).collect()))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            changed,
            [
                (LineKind::Context, vec![]),
                (LineKind::Removed, vec![]),
                (LineKind::Added, vec![(6, 9)]),
            ]
        );
    }

    fn marks_for(head: &str, files: &[(&str, Viewed)]) -> Update {
        Update::Viewed {
            id: pr().id,
            viewed: Arc::new(ViewedFiles {
                head_oid: head.into(),
                files: files.iter().map(|(p, v)| ((*p).to_owned(), *v)).collect(),
                complete: true,
                fetched_at_ms: 0,
            }),
        }
    }

    /// NEX-156: without marks, or with marks for another head, every file
    /// is unknown and `u` does nothing (`n` until NEX-205). With marks, `u`
    /// goes to the next
    /// file not viewed or changed since, after the last from the first; a
    /// file GitHub gave no mark stays unknown.
    #[test]
    fn viewed_marks_are_unknown_until_read_for_this_head() {
        use Viewed::{Changed, Viewed as Seen};
        let mut v = view();
        assert_eq!(v.file_viewed, [None, None, None]);
        assert!(!v.available(UNVIEWED));
        v.update(&marks_for(&"9".repeat(40), &[("a.rs", Seen)]));
        assert_eq!(v.file_viewed, [None, None, None], "another head");
        assert!(!v.available(UNVIEWED));
        v.update(&marks_for(
            &"a".repeat(40),
            &[("a.rs", Seen), ("c.rs", Changed)],
        ));
        assert_eq!(v.file_viewed, [Some(Seen), None, Some(Changed)]);
        press(&mut v, KeyCode::Char('u'));
        assert_eq!(v.top.get(), 9, "changed since viewed counts as unviewed");
        press(&mut v, KeyCode::Char('u'));
        assert_eq!((v.top.get(), said(&v)), (9, None), "the only one, again");
        v.update(&marks_for(
            &"a".repeat(40),
            &[("a.rs", Seen), ("c.rs", Seen)],
        ));
        press(&mut v, KeyCode::Char('u'));
        assert_eq!(said(&v), Some("no unviewed file; 1 not known"));
        // A new diff for the same head keeps the marks.
        v.set_diff(view().diff.unwrap(), true);
        assert_eq!(v.file_viewed, [Some(Seen), None, Some(Seen)]);
    }

    /// #664: above the first file (the generated files' row), `T`, `E` and
    /// `V` act on the first file on screen; a file `/` folds is not it.
    #[test]
    fn keys_at_the_top_of_a_diff_act_on_the_first_file_on_screen() {
        let mut v = view();
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("Cargo.lock", "@@ -1 +1 @@\n-a\n+b"),
                    file("src/a.rs", "@@ -1 +1 @@\n-m\n+n"),
                ],
                files_total: 2,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v.page.set(20);
        v.top.set(0);
        assert_eq!((v.file_at(0), v.file_here()), (None, Some(0)));
        let action = v.handle_key(KeyEvent::from(KeyCode::Char('T')));
        assert!(matches!(action, Action::Push(_)), "the path view opens");
        press(&mut v, KeyCode::Char('E'));
        assert_ne!(said(&v), Some("no file on screen"));
        v.node_id = Some("PR_1".into());
        press(&mut v, KeyCode::Char('V'));
        assert_ne!(said(&v), Some("no file on screen"));
        // No file header on screen: no file.
        v.top.set(0);
        v.page.set(0);
        assert_eq!(v.file_here(), None);
    }

    /// NEX-156: generated files are folded; `z` shows them and keeps the
    /// row on top, or the header of a file that folds away.
    #[test]
    fn z_shows_and_folds_generated_files() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                files: vec![
                    file("Cargo.lock", "@@ -1 +1 @@\n-a\n+b"),
                    file("src/a.rs", "@@ -1 +1 @@\n-m\n+n"),
                ],
                files_total: 2,
                ..view().diff.unwrap().diff.clone()
            }),
            true,
        );
        assert!(v.available(FOLD));
        assert!(!view().available(FOLD));
        // Folded: count, Cargo.lock, folded, src/a.rs, hunk, m, n.
        assert_eq!(v.layout().files, [1, 3]);
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('j'));
        let row = v.layout().rows[v.top.get()];
        press(&mut v, KeyCode::Char('z'));
        assert!(v.open_generated);
        assert_eq!(v.layout().rows[v.top.get()], row, "the same row on top");
        press(&mut v, KeyCode::Char('{'));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('z'));
        assert_eq!(v.top.get(), 1, "a folded line: its file's header");
    }

    /// NEX-156: colour is asked for the files in view in the user lane,
    /// and for the next two files ahead; a file asked ahead is asked
    /// again in view only if its colour has not come.
    #[test]
    fn colour_is_asked_for_the_view_and_two_files_ahead() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                files: (0..6)
                    .map(|i| file(&format!("{i}.rs"), "@@ -1 +1 @@\n-a\n+b"))
                    .collect(),
                files_total: 6,
                ..view().diff.unwrap().diff.clone()
            }),
            true,
        );
        v.page.set(1);
        let asked = |v: &mut DiffView| match v.wants_colour() {
            Some(Command::Colour { paths, ahead, .. }) => (paths, ahead),
            other => panic!("{other:?}"),
        };
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(asked(&mut v), (names(&["0.rs"]), names(&["1.rs", "2.rs"])));
        assert!(v.wants_colour().is_none());
        v.set_colours("1.rs", &[None, None]);
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('}'));
        // 1.rs came; 2.rs did not: asked again, in view; then two ahead.
        assert_eq!(asked(&mut v), (names(&["2.rs"]), names(&["3.rs", "4.rs"])));
    }

    /// NEX-149: back on top, the view asks again for colours that never
    /// came (the session may have dropped them); not for those that did.
    #[test]
    fn colours_that_never_came_are_asked_again_on_return() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                files: (0..3)
                    .map(|i| file(&format!("{i}.rs"), "@@ -1 +1 @@\n-a\n+b"))
                    .collect(),
                files_total: 3,
                ..view().diff.unwrap().diff.clone()
            }),
            true,
        );
        v.page.set(1);
        let asked = |v: &mut DiffView| match v.wants_colour() {
            Some(Command::Colour { paths, ahead, .. }) => (paths, ahead),
            other => panic!("{other:?}"),
        };
        let names = |n: &[&str]| n.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert_eq!(asked(&mut v), (names(&["0.rs"]), names(&["1.rs", "2.rs"])));
        v.set_colours("1.rs", &[None, None]);
        v.came_back();
        assert_eq!(asked(&mut v), (names(&["0.rs"]), names(&["2.rs"])));
    }

    /// NEX-246: the `a` menu keeps its write per thread, by key only. A
    /// resolve chosen on one thread never preselects resolve on another;
    /// a thread that no longer offers it opens on reply.
    #[test]
    fn the_thread_menu_keeps_its_write_per_thread() {
        let thread = |id: &str, path: &str| ThreadRecord {
            node_id: id.into(),
            path: path.into(),
            line: Some(1),
            original_line: None,
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: false,
            is_outdated: false,
            comments: vec![],
            comments_total: 0,
            viewer_can_resolve: Some(true),
            viewer_can_unresolve: Some(false),
        };
        let mut v = view_with(&[thread("A", "a.rs"), thread("B", "c.rs")])
            .with_node_id(Some("PR_1".into()));
        v.set_diff(view().diff.unwrap(), true);
        let open_on = |v: &mut DiffView, id: &str| {
            v.chosen = Some(id.into());
            v.open_menu();
            let menu = v.menu.as_ref().expect("the menu opens");
            assert_eq!(menu.thread, id);
            menu.items[menu.choice.get()]
        };
        assert_eq!(open_on(&mut v, "A"), WriteKind::Reply);
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Esc);
        assert_eq!(open_on(&mut v, "B"), WriteKind::Reply, "another thread");
        press(&mut v, KeyCode::Esc);
        assert_eq!(open_on(&mut v, "A"), WriteKind::Resolve);
        press(&mut v, KeyCode::Esc);
        v.list[0].is_resolved = true;
        v.list[0].viewer_can_resolve = Some(false);
        v.list[0].viewer_can_unresolve = Some(true);
        assert_eq!(open_on(&mut v, "A"), WriteKind::Reply, "never unresolve");
    }

    /// NEX-156: a folder counts the threads of all its files.
    #[test]
    fn the_tree_counts_threads_per_folder() {
        let thread = |path: &str| ThreadRecord {
            node_id: "T".into(),
            path: path.into(),
            line: Some(1),
            original_line: None,
            start_line: None,
            diff_side: Some("RIGHT".into()),
            is_resolved: false,
            is_outdated: false,
            comments: vec![],
            comments_total: 0,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        };
        let mut v = view_with(&[thread("src/a/x.rs"), thread("src/b.rs")]);
        v.set_diff(
            rows(PrDiff {
                files: ["src/a/x.rs", "src/b.rs", "z.rs"]
                    .map(|p| file(p, "@@ -1 +1 @@\n-a\n+b"))
                    .to_vec(),
                files_total: 3,
                ..view().diff.unwrap().diff.clone()
            }),
            true,
        );
        // src/, a/, x.rs, b.rs, z.rs
        assert_eq!(v.tree_threads, [2, 1, 1, 1, 0]);
        assert_eq!(v.tree_rows, [2, 3, 4]);
    }

    /// A file of 61 lines at the head, with two hunks: lines 30-32 (a
    /// change in `fn mid`) and 50-52 (one line added).
    const GAPPED: &str =
        "@@ -30,3 +30,3 @@ fn mid\n l30\n-old31\n+l31\n l32\n@@ -50,2 +50,3 @@\n l50\n+l51\n l52";

    fn head_text() -> String {
        (1..=61).map(|n| format!("l{n}\n")).collect()
    }

    /// `s`: the first press changes what is on screen at every width, the
    /// second one changes it back, and the third one goes by width.
    #[test]
    fn the_first_s_changes_the_layout_at_every_width() {
        for (cols, by_width) in [(80, false), (SPLIT_FROM - 2, false), (SPLIT_FROM, true)] {
            let mut v = gapped(cols);
            let mut seen = vec![v.splits(cols)];
            for _ in 0..3 {
                press(&mut v, KeyCode::Char('s'));
                seen.push(v.splits(cols));
            }
            let other = !by_width;
            assert_eq!(seen, [by_width, other, by_width, by_width], "{cols}");
            assert_eq!(v.mode, Mode::Auto, "{cols}");
        }
    }

    fn gapped(cols: usize) -> DiffView {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.cols.set(cols);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("m.rs", GAPPED), {
                    let mut f = file("new.rs", "@@ -0,0 +1,2 @@\n+a\n+b");
                    f.status = FileStatus::Added;
                    f
                }],
                files_total: 2,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    fn text_of(path: &str, text: &str) -> Update {
        Update::Context {
            id: pr().id,
            head_oid: "a".repeat(40),
            path: path.into(),
            text: Arc::new(FileText::new(path, text, false)),
        }
    }

    /// The new line numbers the view shows, in order: the diff's lines
    /// and the file's.
    fn new_lines(v: &DiffView) -> Vec<u32> {
        let d = v.diff.clone().unwrap();
        v.shown()
            .items
            .iter()
            .filter_map(|it| match *it {
                Item::Row(r) => match &d.rows[r] {
                    Row::Line(l)
                        if d.rows[..r]
                            .iter()
                            .filter(|r| matches!(r, Row::File(_)))
                            .count()
                            == 1 =>
                    {
                        l.new
                    }
                    _ => None,
                },
                Item::Ctx(_, n, 0) => Some(n),
                _ => None,
            })
            .collect()
    }

    /// NEX-206: each hunk's first row says how many unchanged lines come
    /// before it, from its `@@` line; an added file has none, and a
    /// removed file has no lines at the head.
    #[test]
    fn gaps_are_found_from_the_hunk_lines() {
        let v = gapped(80);
        let g = |k: usize| {
            let g = &v.gaps[k];
            (g.file, g.k, g.from, g.to, g.offset, g.section.as_str())
        };
        assert_eq!(g(0), (0, 0, 1, Some(29), 0, "fn mid"));
        assert_eq!(g(1), (0, 1, 33, Some(49), 0, ""));
        // After the last hunk the old side is one line behind.
        assert_eq!(g(2), (0, 2, 53, None, -1, ""));
        assert_eq!(
            (v.hidden(0), v.hidden(1), v.hidden(2)),
            (Some(29), Some(17), None)
        );
        // The added file: nothing before its hunk.
        assert_eq!(g(3), (1, 0, 1, Some(0), 0, ""));
        assert_eq!(v.hidden(3), Some(0));
        assert_eq!(v.shown().gaps, 2, "the tail shows once the file is read");
        let mut removed = file("gone.rs", "@@ -1,2 +0,0 @@\n-a\n-b");
        removed.status = FileStatus::Removed;
        let d = rows(PrDiff {
            head_oid: "a".repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![removed],
            files_total: 1,
            fetched_at_ms: 0,
            blob_oids_known: true,
        });
        assert!(find_gaps(&d).is_empty());
    }

    /// NEX-206: `e` reads the file's text once, then shows the 20 lines
    /// next to the hunk below the gap, numbered on both sides; the gap's
    /// row says how many stay hidden. The tail shows once the text is
    /// known. Enter, with no thread on screen, shows all of what is hidden
    /// when that is 40 lines or fewer (NEX-301).
    #[test]
    fn e_shows_twenty_more_lines_after_reading_the_file() {
        let mut v = gapped(80);
        let ask = v.handle_key(KeyEvent::from(KeyCode::Char('e')));
        let Action::Send(Command::Context { path, colour, .. }) = ask else {
            panic!("{ask:?}")
        };
        assert_eq!((path.as_str(), colour), ("m.rs", false));
        assert!(v.reading.is_some(), "the header says updating");
        assert!(
            matches!(
                v.handle_key(KeyEvent::from(KeyCode::Char('e'))),
                Action::Consumed
            ),
            "one read at a time"
        );
        assert_eq!(new_lines(&v), [30, 31, 32, 50, 51, 52], "no lines yet");
        v.update(&text_of("m.rs", &head_text()));
        let shown = new_lines(&v);
        assert_eq!(shown[..20], (10..=29).collect::<Vec<_>>()[..]);
        assert_eq!(shown[20..], [30, 31, 32, 50, 51, 52]);
        assert_eq!(v.hidden(0), Some(9));
        let l = v.drawn_ctx(0, 10).unwrap();
        assert_eq!((l.text, l.old, l.new), ("l10", Some(10), Some(10)));
        let tail = v.drawn_ctx(2, 53).map(|l| (l.old, l.new));
        assert_eq!(
            tail,
            Some((Some(52), Some(53))),
            "a line behind after the added one"
        );
        assert_eq!(v.hidden(2), Some(9));
        assert!(v.shown().items.contains(&Item::Tail(2)));
        // No read now: the text is known. The first gap on screen gets
        // its last 9 lines; its row keeps only the section.
        assert!(matches!(
            v.handle_key(KeyEvent::from(KeyCode::Enter)),
            Action::Consumed
        ));
        assert_eq!(v.hidden(0), Some(0));
        assert_eq!(new_lines(&v)[..29], (1..=29).collect::<Vec<_>>()[..]);
    }

    /// NEX-301: Enter on a gap of at most 40 hidden lines shows all of
    /// it, also when its file's text is read first, and of the tail, whose
    /// length comes with the text. A larger gap shows 20, as `e`.
    #[test]
    fn enter_shows_a_small_gap_whole() {
        let mut v = gapped(80);
        let ask = v.handle_key(KeyEvent::from(KeyCode::Enter));
        assert!(
            matches!(ask, Action::Send(Command::Context { .. })),
            "{ask:?}"
        );
        v.update(&text_of("m.rs", &head_text()));
        assert_eq!(v.hidden(0), Some(0), "29 lines at once");
        assert_eq!(v.hidden(1), Some(17), "only that gap");
        // The tail: 9 lines, known now.
        v.top.set(v.shown().items.len());
        while v.top.get() > 0 && !v.shown().items[v.top.get() - 1].eq(&Item::Tail(2)) {
            v.top.set(v.top.get() - 1);
        }
        v.more_lines(2, Want::Enter);
        assert_eq!(v.hidden(2), Some(0));

        // 41 hidden lines are too many, 40 are not.
        for (from, left) in [(42, Some(21)), (41, Some(0))] {
            let mut v = DiffView::new(pr(), &[], Arc::default());
            v.set_diff(
                rows(PrDiff {
                    head_oid: "a".repeat(40),
                    base_oid: "b".repeat(40),
                    base_ref: None,
                    files: vec![file(
                        "m.rs",
                        &format!("@@ -{from},1 +{from},2 @@\n l{from}\n+new"),
                    )],
                    files_total: 1,
                    fetched_at_ms: 0,
                    blob_oids_known: true,
                }),
                true,
            );
            press(&mut v, KeyCode::Enter);
            let text: String = (1..=from)
                .map(|n| format!("l{n}\n"))
                .chain(["new\n".to_owned()])
                .collect();
            v.update(&text_of("m.rs", &text));
            assert_eq!(v.hidden(0), left, "{from}");
        }
    }

    /// NEX-206: `E` shows the whole file, each line once and in order, and
    /// `E` again only its hunks, from the file's header.
    #[test]
    fn capital_e_shows_the_whole_file_and_folds_it_back() {
        let mut v = gapped(80);
        let ask = v.handle_key(KeyEvent::from(KeyCode::Char('E')));
        assert!(
            matches!(ask, Action::Send(Command::Context { .. })),
            "{ask:?}"
        );
        v.update(&text_of("m.rs", &head_text()));
        assert_eq!(new_lines(&v), (1..=61).collect::<Vec<_>>());
        assert!(!v.shown().items.contains(&Item::Tail(2)), "nothing hidden");
        assert_eq!(v.shown().gaps, 0);
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('E'));
        assert_eq!(new_lines(&v), [30, 31, 32, 50, 51, 52]);
        assert_eq!(
            (v.top.get(), said(&v)),
            (0, Some("only the hunks of this file"))
        );
    }

    /// NEX-206: a file's lines past the diff's last number widen the line
    /// numbers while they show, so the columns stay in line.
    #[test]
    fn line_numbers_widen_for_the_files_lines() {
        let mut v = gapped(80);
        assert_eq!(v.shown().num_w, 2);
        press(&mut v, KeyCode::Char('E'));
        let long: String = (1..=120).map(|n| format!("l{n}\n")).collect();
        v.update(&text_of("m.rs", &long));
        assert_eq!(v.shown().num_w, 3);
        press(&mut v, KeyCode::Char('E'));
        assert_eq!(v.shown().num_w, 2, "only the hunks again");
    }

    /// NEX-206: lines shown around hunks must be the file's lines at the
    /// diff's head. A text that differs from the diff's lines, or one for
    /// another head, shows nothing; a failed read says why and the next
    /// key asks again. A new head forgets the text.
    #[test]
    fn only_the_heads_matching_text_shows() {
        let mut v = gapped(80);
        press(&mut v, KeyCode::Char('e'));
        v.update(&text_of("m.rs", &head_text().replace("l31\n", "other\n")));
        assert_eq!(new_lines(&v), [30, 31, 32, 50, 51, 52]);
        assert!(v.texts.is_empty());
        assert_eq!(
            v.said.clone(),
            Some(("the file's text does not match its diff".into(), true))
        );
        let mut other = text_of("m.rs", &head_text());
        if let Update::Context { head_oid, .. } = &mut other {
            *head_oid = "c".repeat(40);
        }
        v.update(&other);
        assert!(v.texts.is_empty(), "another head");
        v.update(&Update::ContextFailed {
            id: pr().id,
            path: "m.rs".into(),
            message: "HTTP 502\u{1b}[31m".into(),
        });
        assert_eq!(
            v.said.clone(),
            Some(("lines not read: HTTP 502 [31m".into(), true))
        );
        let again = v.handle_key(KeyEvent::from(KeyCode::Char('e')));
        assert!(
            matches!(again, Action::Send(Command::Context { .. })),
            "{again:?}"
        );
        v.update(&text_of("m.rs", &head_text()));
        assert_eq!(v.hidden(0), Some(9));
        let mut moved = v.diff.as_ref().unwrap().diff.clone();
        moved.head_oid = "d".repeat(40);
        v.set_diff(rows(moved), true);
        assert!(v.texts.is_empty() && v.opened.is_empty());
        assert_eq!(new_lines(&v), [30, 31, 32, 50, 51, 52]);
    }

    /// NEX-206: split, a file's own lines show on both sides, with the old
    /// and the new number.
    #[test]
    fn shown_lines_are_on_both_sides_when_split() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut v = gapped(SPLIT_FROM);
        press(&mut v, KeyCode::Char('E'));
        v.update(&text_of("m.rs", &head_text()));
        let theme = crate::theme::Theme::new(gic_core::config::IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        v.top.set(
            v.shown()
                .items
                .iter()
                .position(|i| *i == Item::Ctx(2, 55, 0))
                .unwrap(),
        );
        // The diff alone: from 140 columns the files pane would take its
        // width (NEX-258).
        v.hide_files = true;
        let mut term = Terminal::new(TestBackend::new(160, 6)).unwrap();
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let buf = term.backend().buffer().clone();
        // The last column is the overview rail (NEX-258).
        let row: String = (0..159).map(|x| buf[(x, 3)].symbol().to_owned()).collect();
        assert!(v.shown().split, "the rails' columns do not switch the view");
        let sides: Vec<&str> = row.split('│').map(str::trim).collect();
        // The file's header covers the row on top and the hunk's head
        // the next (NEX-295): this is line 57, in the current hunk.
        assert_eq!(sides, ["▌ 56   l57", "57   l57"], "{row:?}");
    }

    /// The rows of a `w`x`h` frame drawn at `now`.
    fn frame_at(v: &DiffView, w: u16, h: u16, now: i64, icons: IconSet) -> Vec<String> {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(icons, false);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: now,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_owned()).collect())
            .collect()
    }

    /// Two hunks in one file: a context line and 12 added lines, then a
    /// change. Rows: 0 the header, 1 the first head, 2 to 14 its lines,
    /// 15 the second head, 16 and 17 its lines.
    fn two_hunks(threads: &[ThreadRecord]) -> DiffView {
        let added: String = (1..=12).map(|n| format!("\n+n{n}")).collect();
        let mut v = view_with(threads);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file(
                    "a.rs",
                    &format!("@@ -1 +1,13 @@ fn one\n x{added}\n@@ -30 +42 @@ fn two\n-p\n+q"),
                )],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    /// NEX-295, D1 (a): the current hunk's lines have `▌` beside them,
    /// other hunks' lines `╎`; heads have none. Once the current hunk's
    /// head scrolled off, it sticks under the file header and says how
    /// many of its lines are above.
    #[test]
    fn the_current_hunk_has_the_rail_and_its_head_sticks() {
        let v = two_hunks(&[]);
        let rows = frame_at(&v, 60, 8, 0, IconSet::Unicode);
        assert!(
            rows[2].starts_with("       lines 1-13 · hunk 1/2"),
            "{rows:#?}"
        );
        assert!(rows[3].starts_with("▌  1  1   x"), "{rows:#?}");
        assert!(rows[7].starts_with("▌     5 + n4"), "{rows:#?}");
        v.top.set(10);
        let rows = frame_at(&v, 60, 8, 0, IconSet::Unicode);
        assert!(rows[1].starts_with("─ M a.rs"), "{rows:#?}");
        // The last column is the overview rail.
        assert_eq!(
            rows[2].chars().take(59).collect::<String>().trim_end(),
            "       lines 1-13 · hunk 1/2 · fn one · 10 lines above",
            "{rows:#?}"
        );
        assert!(rows[3].starts_with("▌    11 + n10"), "{rows:#?}");
        assert!(rows[5].starts_with("▌    13 + n12"), "{rows:#?}");
        assert!(
            rows[6].starts_with("       ⋯ 28 unchanged lines · line 42"),
            "{rows:#?}"
        );
        assert!(rows[7].starts_with("╎ 30    - p"), "{rows:#?}");
        // The second hunk under the first row: it is the current one.
        v.top.set(14);
        let rows = frame_at(&v, 60, 8, 0, IconSet::Unicode);
        assert!(
            rows[2].starts_with("       ⋯ 28 unchanged lines · line 42"),
            "{rows:#?}"
        );
        assert!(rows[3].starts_with("▌ 30    - p"), "{rows:#?}");
        let ascii = {
            v.top.set(10);
            frame_at(&v, 60, 8, 0, IconSet::Ascii)
        };
        assert!(ascii[2].contains("fn one · 10 lines above"), "{ascii:#?}");
        assert!(ascii[3].starts_with("|    11 + n10"), "{ascii:#?}");
        assert!(ascii[7].starts_with(":"), "{ascii:#?}");
    }

    /// NEX-295: the sticky hunk head covers its row, as the file header
    /// does: a thread under it is not the one Enter acts on, and a line
    /// under it is not seen.
    #[test]
    fn the_sticky_hunk_head_covers_its_row() {
        let mut v = two_hunks(&[
            thread_on("T1", "a.rs", Some(4), false, &["first"]),
            thread_on("T2", "a.rs", Some(9), false, &["second"]),
        ]);
        let _ = frame_at(&v, 60, 12, 0, IconSet::Unicode);
        // Row 6 is T1's, under the sticky head.
        assert_eq!(v.shown().items[6], Item::Thread(0));
        v.top.set(5);
        press(&mut v, KeyCode::Enter);
        assert_eq!(v.chosen.as_deref(), Some("T2"));

        // The first line stays under the sticky head while the rest
        // scrolls by: the first hunk is never seen, the second is.
        let mut v = two_hunks(&[]);
        v.top.set(1);
        let mut now = 0;
        for _ in 0..20 {
            for _ in 0..2 {
                let _ = frame_at(&v, 60, 6, now, IconSet::Unicode);
                now += SEEN_AFTER_MS;
            }
            press(&mut v, KeyCode::Char('j'));
        }
        let saved = v.saves();
        assert!(
            matches!(&saved, Some(Command::SeenHunks { hunks, .. }) if hunks.len() == 1),
            "{saved:?}"
        );
        assert!(!v.seen.borrow().contains(&v.hunk_ids[0].hash));
    }

    /// NEX-295, D8: a row counts toward a hunk's seen mark only after
    /// `SEEN_AFTER_MS` on screen. Paging fast sees nothing; the page the
    /// user stops at is seen once its time is over. A frame is asked for
    /// then, and none when nothing waits.
    #[test]
    fn paging_fast_sees_nothing() {
        let files: Vec<FileDiff> = (0..8)
            .map(|k| file(&format!("f{k}.rs"), "@@ -1 +1 @@\n-a\n+b"))
            .collect();
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files,
                files_total: 8,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let mut now = 1_000;
        let _ = frame_at(&v, 60, 8, now, IconSet::Unicode);
        assert_eq!(
            v.next_frame_ms(now, &crate::theme::Theme::new(IconSet::Unicode, false)),
            Some(now + SEEN_AFTER_MS)
        );
        for _ in 0..4 {
            now += 30;
            press(&mut v, KeyCode::PageDown);
            let _ = frame_at(&v, 60, 8, now, IconSet::Unicode);
        }
        assert_eq!(v.saves(), None, "paged past in 30 ms steps");
        // The frames it asks for, until it asks for none.
        let theme = crate::theme::Theme::new(IconSet::Unicode, false);
        let stopped = now;
        let mut frames = 0;
        while let Some(at) = v.next_frame_ms(now, &theme) {
            assert!(at > now && at <= stopped + SEEN_AFTER_MS, "{at}");
            now = at;
            let _ = frame_at(&v, 60, 8, now, IconSet::Unicode);
            frames += 1;
            assert!(frames <= 5, "a frame per page at most");
        }
        assert_eq!(
            now,
            stopped + SEEN_AFTER_MS,
            "the page it stopped at waited"
        );
        let saved = v.saves();
        assert!(
            matches!(&saved, Some(Command::SeenHunks { hunks, .. }) if !hunks.is_empty()),
            "{saved:?}"
        );
    }

    /// NEX-295, D4: with some hunks seen and some not, the diff opens at
    /// the first hunk not seen and says so; with none seen, or all, it
    /// stays at the top. A thread's line, or a key first, wins.
    #[test]
    fn a_diff_resumes_at_the_first_hunk_not_seen() {
        let a = gic_core::seen::hunk_hash("a.rs", [(' ', "x"), ('-', "y"), ('+', "z")]);
        let b = gic_core::seen::hunk_hash("b.rs", [('-', "p"), ('+', "q")]);
        let c = gic_core::seen::hunk_hash("c.rs", [('-', "m"), ('+', "n")]);
        let seen = |v: &mut DiffView, hunks: Vec<u64>| {
            let id = v.id().clone();
            v.update(&Update::DiffSeen { id, hunks });
        };
        let mut v = view();
        seen(&mut v, vec![a]);
        // b.rs's head (row 6) on the second row.
        assert_eq!(v.top.get(), 5);
        assert_eq!(said(&v), Some("resumed at hunk 2/3 · g top"));

        // The marks first, then the diff.
        let mut v = DiffView::new(pr(), &[], Arc::default());
        seen(&mut v, vec![a, b]);
        v.set_diff(view().diff.unwrap(), true);
        assert_eq!(v.top.get(), 9, "c.rs's head on the second row");

        for hunks in [vec![], vec![a, b, c]] {
            let mut v = view();
            seen(&mut v, hunks);
            assert_eq!(v.top.get(), 0);
            assert_eq!(said(&v), None);
        }

        // A thread's line wins.
        let mut v = DiffView::new(pr(), &[], Arc::default()).at_line("a.rs", true, Some(2));
        v.set_diff(view().diff.unwrap(), true);
        let goal = v.top.get();
        seen(&mut v, vec![a]);
        assert_eq!(v.top.get(), goal);
        // So does a key pressed before the marks came.
        let mut v = view();
        press(&mut v, KeyCode::Char('j'));
        seen(&mut v, vec![a]);
        assert_eq!(v.top.get(), 1);
    }

    /// One file of one hunk with `body` (patch lines after the head).
    fn one_hunk(head: &str, body: &str) -> DiffView {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", &format!("{head}\n{body}"))],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    /// Review of #388: a page moves one row less when the sticky hunk
    /// head covers the second row, so PgDn and Space page through a long
    /// hunk with no row skipped, and it is seen. PgUp keeps the row above
    /// the old screen's first uncovered row.
    #[test]
    fn paging_through_a_long_hunk_sees_it() {
        let body: Vec<String> = (1..=40).map(|n| format!("+l{n}")).collect();
        for key in [KeyCode::PageDown, KeyCode::Char(' ')] {
            let v = &mut one_hunk("@@ -0,0 +1,40 @@", &body.join("\n"));
            let mut now = 0;
            for _ in 0..12 {
                let _ = frame_at(v, 60, 8, now, IconSet::Unicode);
                now += 600;
                let _ = frame_at(v, 60, 8, now, IconSet::Unicode);
                press(v, key);
            }
            assert!(
                v.seen.borrow().contains(&v.hunk_ids[0].hash),
                "{key:?}: paged through, seen"
            );
        }
        let v = &mut one_hunk("@@ -0,0 +1,40 @@", &body.join("\n"));
        let _ = frame_at(v, 60, 8, 0, IconSet::Unicode);
        v.top.set(20);
        assert_eq!(v.covered(&v.shown()), 2);
        press(v, KeyCode::PageUp);
        // The new screen's last row is the one above row 22, the old
        // screen's first uncovered row.
        assert_eq!(v.top.get() + v.page.get(), 21);
    }

    /// Review of #388: when the row under the file header is in no hunk
    /// (a file's header), the current hunk is the first whose head is on
    /// screen.
    #[test]
    fn the_first_hunk_on_screen_is_current_after_a_file_header() {
        let v = view();
        // Row 5 is b.rs's header, row 6 its head, row 7 its first line.
        v.top.set(4);
        let rows = frame_at(&v, 60, 8, 0, IconSet::Unicode);
        assert!(rows[2].starts_with("─ M b.rs"), "{rows:#?}");
        assert!(rows[4].starts_with("▌ 5   - p"), "{rows:#?}");
    }

    /// Review of #388: the stored diff can be of a head a push replaced.
    /// The fresh diff resumes again, until a key; a resume at hunk 1
    /// that does not move says nothing.
    #[test]
    fn a_new_head_resumes_again() {
        let a = gic_core::seen::hunk_hash("a.rs", [(' ', "x"), ('-', "y"), ('+', "z")]);
        let b = gic_core::seen::hunk_hash("b.rs", [('-', "p"), ('+', "q")]);
        let seen = |v: &mut DiffView, hunks: Vec<u64>| {
            let id = v.id().clone();
            v.update(&Update::DiffSeen { id, hunks });
        };
        // b.rs's hunk changed in the push: it is not seen.
        let pushed = || {
            rows(PrDiff {
                head_oid: "c".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+z"),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+Q"),
                    file("c.rs", "@@ -1 +1 @@\n-m\n+n"),
                ],
                files_total: 3,
                fetched_at_ms: 0,
                blob_oids_known: true,
            })
        };
        let mut v = view();
        seen(&mut v, vec![a, b]);
        assert_eq!(v.top.get(), 9, "c.rs on the stored head");
        v.said = None;
        v.set_diff(pushed(), true);
        assert_eq!(v.top.get(), 5, "b.rs, changed by the push");
        assert_eq!(said(&v), Some("resumed at hunk 2/3 · g top"));
        // After a key, a new head keeps the view.
        let mut v = view();
        seen(&mut v, vec![a, b]);
        press(&mut v, KeyCode::Char('j'));
        v.set_diff(pushed(), true);
        assert_eq!(v.top.get(), 9, "c.rs, the file on top");
        // The first hunk not seen is the first: no move, no note.
        let mut v = view();
        seen(&mut v, vec![b]);
        assert_eq!((v.top.get(), said(&v)), (0, None));
        // A push changed every hunk the stored head resumed past: back
        // to the top.
        let mut v = view();
        seen(&mut v, vec![a, b]);
        v.said = None;
        v.set_diff(
            rows(PrDiff {
                head_oid: "c".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![
                    file("a.rs", "@@ -1,2 +1,2 @@\n x\n-y\n+Z"),
                    file("b.rs", "@@ -5 +5 @@\n-p\n+Q"),
                    file("c.rs", "@@ -1 +1 @@\n-m\n+N"),
                ],
                files_total: 3,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        assert_eq!((v.top.get(), said(&v)), (0, None));
    }

    /// Review of #388: rows count toward seen marks from the frame after
    /// a rebuild (other rows at the same places) and after the view
    /// comes back on top, never from a time they were not on screen.
    #[test]
    fn rows_count_from_a_rebuild_and_from_coming_back() {
        let saved = |v: &DiffView| matches!(v.saves(), Some(Command::SeenHunks { hunks, .. }) if !hunks.is_empty());
        // A new head with other rows at the same places.
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(view().diff.unwrap(), true);
        let _ = frame_at(&v, 60, 6, 0, IconSet::Unicode);
        let _ = v.saves();
        v.set_diff(
            rows(PrDiff {
                head_oid: "c".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("d.rs", "@@ -1 +1 @@\n-d\n+D")],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        let _ = frame_at(&v, 60, 6, 250, IconSet::Unicode);
        let _ = frame_at(&v, 60, 6, 300, IconSet::Unicode);
        assert!(!saved(&v), "d.rs was on screen 50 ms");
        let _ = frame_at(&v, 60, 6, 550, IconSet::Unicode);
        assert!(saved(&v));
        // Back on top after 10 s away.
        let mut v = view();
        let _ = frame_at(&v, 60, 6, 0, IconSet::Unicode);
        v.came_back();
        let _ = frame_at(&v, 60, 6, 10_000, IconSet::Unicode);
        assert!(!saved(&v), "the time away was not on screen");
        let _ = frame_at(&v, 60, 6, 10_300, IconSet::Unicode);
        assert!(saved(&v));
    }

    /// Review of #388: the sticky head in the split view and with wrapped
    /// lines counts lines of code, not rows. In split rows the rail is
    /// muted for a change pair and in the side's tone for a side alone.
    #[test]
    fn the_sticky_head_counts_lines_in_split_and_wrapped_rows() {
        use ratatui::style::Color;
        let pairs: String = (1..=12)
            .map(|n| format!("-o{n}\n"))
            .chain((1..=12).map(|n| format!("+n{n}\n")))
            .collect();
        let mut v = one_hunk("@@ -1,12 +1,12 @@ fn s", pairs.trim_end());
        // The diff alone: from 140 columns the files pane takes width.
        v.hide_files = true;
        v.top.set(5);
        let rows = frame_at(&v, SPLIT_FROM as u16, 8, 0, IconSet::Unicode);
        assert!(v.shown().split);
        assert!(
            rows[2].starts_with("       lines 1-12 · fn s · 5 lines above  "),
            "{rows:#?}"
        );
        let long = format!("+{}\n+b\n+c\n+d\n+e", "w".repeat(200));
        let v = one_hunk("@@ -0,0 +1,5 @@ fn w", &long);
        // Rows: header, head, the long line's pieces, then b to e.
        v.top.set(3);
        let rows = frame_at(&v, 60, 8, 0, IconSet::Unicode);
        assert!(rows[2].contains("fn w · 1 line above  "), "{rows:#?}");

        // The rail's tone in split rows, with colour.
        let mut v = one_hunk("@@ -1,4 +1,3 @@", " c1\n-o1\n-o2\n+n1\n c2");
        v.hide_files = true;
        let theme = crate::theme::Theme::new(IconSet::Unicode, true);
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(SPLIT_FROM as u16, 8))
                .unwrap();
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let buf = term.backend().buffer().clone();
        let row = |y: u16| {
            (0..40)
                .map(|x| buf[(x, y)].symbol().to_owned())
                .collect::<String>()
        };
        // Rows: 3 c1, 4 o1 beside n1, 5 o2 alone, 6 c2.
        assert!(
            row(4).contains("o1") && row(5).contains("o2"),
            "{:?}",
            row(5)
        );
        let (context, pair, alone) = (&buf[(0, 3)], &buf[(0, 4)], &buf[(0, 5)]);
        assert_eq!(pair.symbol(), "▌");
        assert_eq!((pair.fg, pair.modifier), (context.fg, context.modifier));
        assert_eq!(alone.fg, Color::Red);
    }

    /// Three files (NEX-296): `a.rs` has two hunks, the guard in the
    /// second; `b.rs` and `lock.rs` have none. Rows: 0 `a.rs`, 1 its first
    /// head, 2 to 4 its lines, 5 the second head, 6 to 8 its lines; 9
    /// `b.rs`, 10 its head, 11 and 12; 13 `lock.rs`, 14 its head, 15, 16.
    fn search_view(threads: &[ThreadRecord]) -> DiffView {
        let mut v = view_with(threads);
        v.set_diff(rows(search_diff("a")), true);
        v
    }

    fn search_diff(head: &str) -> PrDiff {
        PrDiff {
            head_oid: head.repeat(40),
            base_oid: "b".repeat(40),
            base_ref: None,
            files: vec![
                file(
                    "a.rs",
                    "@@ -1,2 +1,2 @@ fn one\n x\n-y\n+z\n@@ -10,1 +10,2 @@ fn two\n-let _guard = l();\n+let guard = l();\n+drop(guard);",
                ),
                file("b.rs", "@@ -5 +5 @@\n-p\n+q"),
                file("lock.rs", "@@ -1 +1 @@\n-m\n+n"),
            ],
            files_total: 3,
            fetched_at_ms: 0,
            blob_oids_known: true,
        }
    }

    /// `/`, `text` typed and Enter.
    fn type_search(v: &mut DiffView, text: &str) {
        press(v, KeyCode::Char('/'));
        for c in text.chars() {
            press(v, KeyCode::Char(c));
        }
        press(v, KeyCode::Enter);
    }

    /// The search the view asks for after a frame, and the session's
    /// answer to it, found as the session finds it.
    pub(super) fn asked(v: &mut DiffView) -> (u64, Update) {
        let Some(Command::DiffSearch {
            seq,
            rows,
            threads,
            query,
        }) = v.wants_search()
        else {
            panic!("no search asked");
        };
        let found = find::search(&rows, &threads, &query);
        (
            seq,
            Update::DiffSearched {
                seq,
                found: Ok(Arc::new(found)),
            },
        )
    }

    fn search_for(v: &mut DiffView, text: &str) {
        type_search(v, text);
        let (_, answer) = asked(v);
        v.update(&answer);
    }

    fn items(v: &DiffView) -> Vec<Item> {
        v.shown().items.clone()
    }

    /// NEX-296, D2 (a): `/` filters as the list's `/`. Only the hunk with
    /// a match shows its lines; the other folds to its head, which says
    /// so; files with none fold into one last row. The header counts what
    /// it found, and the first match is on top.
    #[test]
    fn slash_filters_to_the_hunks_with_a_match() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        use Item::Row;
        assert_eq!(
            items(&v),
            vec![
                Row(0),
                Row(1),
                Row(5),
                Row(6),
                Row(7),
                Row(8),
                Item::NoMatch(2, 0)
            ]
        );
        assert_eq!(
            v.search_words(&crate::theme::Theme::new(IconSet::Unicode, false)),
            "3 matches in 1 of 4 hunks, 1 of 3 files"
        );
        // `]` puts the hunk with the match under the file's header.
        assert_eq!(v.top.get(), 1);
        let rows = frame_at(&v, 100, 12, 0, IconSet::Unicode);
        assert!(rows[0].contains("/guard"), "{rows:#?}");
        assert!(
            rows[0].contains("3 matches in 1 of 4 hunks, 1 of 3 files"),
            "{rows:#?}"
        );
        assert!(
            rows[1].contains("a.rs") && rows[1].contains("3 matches"),
            "{rows:#?}"
        );
        assert!(rows[2].contains("lines 10-11"), "{rows:#?}");
        // The folded head, and the last row.
        v.top.set(0);
        let rows = frame_at(&v, 100, 12, 0, IconSet::Unicode);
        assert!(
            rows[2].contains("lines 1-2 · hunk 1/2 · fn one · no match, folded"),
            "{rows:#?}"
        );
        assert!(
            rows[7].contains("2 files have no match, folded · esc shows them"),
            "{rows:#?}"
        );
        // `]` goes to hunks with a match only.
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(v.top.get(), 1);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(said(&v), Some("this is the last hunk"));
    }

    /// A path matches as its header shows it: the file shows, its hunks
    /// with no match folded. Smart case: an upper-case letter makes case
    /// matter.
    #[test]
    fn paths_match_with_smart_case() {
        let mut v = search_view(&[]);
        search_for(&mut v, "lock");
        assert_eq!(
            items(&v),
            vec![Item::Row(13), Item::Row(14), Item::NoMatch(2, 0)]
        );
        assert_eq!(v.file_at(0), Some(2));
        // The row of folded files is in no file and no hunk.
        assert_eq!((v.file_at(2), v.shown().hunk_at(2)), (None, None));
        let rows = frame_at(&v, 100, 12, 0, IconSet::Unicode);
        assert!(
            rows[1].contains("lock.rs") && rows[1].contains("1 match "),
            "{rows:#?}"
        );
        press(&mut v, KeyCode::Esc);
        search_for(&mut v, "Lock");
        assert_eq!(items(&v), vec![Item::NoMatch(3, 0)]);
    }

    /// Thread text matches: its hunk shows, and the thread unfolds to
    /// show the match. Esc folds it again and shows every file.
    #[test]
    fn thread_text_matches_and_unfolds() {
        let mut v = search_view(&[thread_on(
            "T1",
            "lock.rs",
            Some(1),
            false,
            &["Hold the mutex briefly."],
        )]);
        search_for(&mut v, "mutex");
        let shown = items(&v);
        assert_eq!(
            &shown[..5],
            &[
                Item::Row(13),
                Item::Row(14),
                Item::Row(15),
                Item::Row(16),
                Item::Thread(0)
            ]
        );
        assert!(shown.contains(&Item::Text(0, 1)), "{shown:?}");
        assert_eq!(shown.last(), Some(&Item::NoMatch(2, 0)));
        press(&mut v, KeyCode::Esc);
        let all = items(&v);
        assert!(!all.iter().any(|i| matches!(i, Item::Text(..))), "{all:?}");
        assert!(all.contains(&Item::Row(9)));
    }

    /// No match anywhere: one row says every file is folded, and the
    /// header says there is no match.
    #[test]
    fn no_match_folds_every_file() {
        let mut v = search_view(&[]);
        search_for(&mut v, "nowhere");
        assert_eq!(items(&v), vec![Item::NoMatch(3, 0)]);
        let rows = frame_at(&v, 100, 8, 0, IconSet::Ascii);
        assert!(rows[0].contains("/nowhere (no match)"), "{rows:#?}");
        assert!(
            rows[1].contains("3 files have no match, folded · esc shows them"),
            "{rows:#?}"
        );
        // Moving keys have nothing to move to.
        press(&mut v, KeyCode::Char('}'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top.get(), 0);
    }

    /// Esc clears the filter, and the line on top stays on top.
    #[test]
    fn esc_keeps_the_line_on_top() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        v.top.set(4);
        assert_eq!(items(&v)[4], Item::Row(7));
        press(&mut v, KeyCode::Esc);
        assert!(v.search.is_none());
        assert_eq!(items(&v)[v.top.get()], Item::Row(7));
        assert_eq!(v.top.get(), 7);
    }

    /// Esc while typing a new filter clears it too; on a refined filter
    /// it puts the last one back, as in the list (NEX-271).
    #[test]
    fn esc_while_typing_works_as_in_the_list() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        press(&mut v, KeyCode::Char('/'));
        press(&mut v, KeyCode::Backspace);
        press(&mut v, KeyCode::Esc);
        assert_eq!(v.search.as_ref().map(FilterLine::text), Some("guard"));
        assert!(!v.typing());
        press(&mut v, KeyCode::Esc);
        assert!(v.search.is_none());
        press(&mut v, KeyCode::Char('/'));
        press(&mut v, KeyCode::Char('x'));
        press(&mut v, KeyCode::Esc);
        assert!(v.search.is_none());
    }

    /// NEX-149: an answer names its search; a late one for an older query
    /// is dropped, and the newest applies.
    #[test]
    fn a_late_answer_for_an_old_query_is_dropped() {
        let mut v = search_view(&[]);
        press(&mut v, KeyCode::Char('/'));
        press(&mut v, KeyCode::Char('l'));
        let (_, old) = asked(&mut v);
        press(&mut v, KeyCode::Char('o'));
        let (_, new) = asked(&mut v);
        assert!(v.wants_search().is_none(), "asked once per query");
        v.update(&old);
        assert!(v.found().is_none(), "the old query's answer");
        let t = crate::theme::Theme::new(IconSet::Unicode, false);
        assert_eq!(v.search_words(&t), "searching⋯");
        v.update(&new);
        assert_eq!(v.search_words(&t), "1 match in 0 of 4 hunks, 1 of 3 files");
        assert_eq!(
            items(&v),
            vec![Item::Row(13), Item::Row(14), Item::NoMatch(2, 0)]
        );
    }

    /// A new head brings new rows: the old answer never applies to them,
    /// a late one for the old rows is dropped, and the search runs again
    /// on the new rows.
    #[test]
    fn a_new_head_searches_again() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        press(&mut v, KeyCode::Char('/'));
        press(&mut v, KeyCode::Char('s'));
        let (_, late) = asked(&mut v);
        // The new head moves the guard into the first hunk.
        let mut next = search_diff("c");
        next.files[0].patch =
            Some("@@ -1,2 +1,2 @@ fn one\n x\n-y\n+guard\n@@ -10,1 +10,1 @@ fn two\n-a\n+b".into());
        v.set_diff(rows(next), true);
        v.update(&late);
        assert!(v.found().is_none(), "no answer for these rows yet");
        press(&mut v, KeyCode::Backspace);
        press(&mut v, KeyCode::Enter);
        let (_, answer) = asked(&mut v);
        v.update(&answer);
        assert_eq!(
            items(&v),
            vec![
                Item::Row(0),
                Item::Row(1),
                Item::Row(2),
                Item::Row(3),
                Item::Row(4),
                Item::Row(5),
                Item::NoMatch(2, 0)
            ]
        );
    }

    /// A hunk the filter folds is not seen: only its head is on screen.
    /// The hunk with the match is.
    #[test]
    fn folded_hunks_are_not_seen() {
        let mut v = search_view(&[]);
        v.seen_read = true;
        search_for(&mut v, "guard");
        v.top.set(0);
        let _ = frame_at(&v, 100, 20, 0, IconSet::Unicode);
        let _ = frame_at(&v, 100, 20, SEEN_AFTER_MS, IconSet::Unicode);
        let seen = v.seen.borrow();
        assert!(
            seen.contains(&v.hunk_ids[1].hash),
            "the hunk with the match"
        );
        assert!(!seen.contains(&v.hunk_ids[0].hash), "the folded hunk");
    }

    /// Matches in code are underlined, in the warn tone with colour; never
    /// reverse video, which marks changed words.
    #[test]
    fn matches_are_marked_in_code() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        use ratatui::style::Color;
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        for colour in [false, true] {
            let theme = crate::theme::Theme::new(IconSet::Unicode, colour);
            let mut term = Terminal::new(TestBackend::new(100, 12)).unwrap();
            let links = crate::components::Links::default();
            let selection = Cell::new(None);
            let ctx = Ctx {
                me: None,
                theme: &theme,
                now_ms: 0,
                account: None,
                narrow: false,
                links: &links,
                blocked: None,
                selection: &selection,
                follows: None,
            };
            term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
            let buf = term.backend().buffer().clone();
            let row: String = (0..100).map(|x| buf[(x, 5)].symbol().to_owned()).collect();
            let byte = row.find("drop(guard)").expect("the line");
            let at = row[..byte].chars().count() as u16 + 5;
            let cell = &buf[(at, 5)];
            assert_eq!(cell.symbol(), "g");
            assert!(cell.modifier.contains(Modifier::UNDERLINED), "{colour}");
            assert!(!cell.modifier.contains(Modifier::REVERSED), "{colour}");
            if colour {
                assert_eq!(cell.fg, Color::Yellow);
            }
            let before = &buf[(at - 1, 5)];
            assert!(!before.modifier.contains(Modifier::UNDERLINED));
        }
    }

    /// Review of #395: `u` looks only at files on screen. `/` folds `b.rs`,
    /// the next unviewed file: `u` goes on to `lock.rs`. With only folded
    /// ones left it says so, and with none it says that.
    #[test]
    fn u_skips_the_files_slash_folds() {
        let mut v = search_view(&[]);
        search_for(&mut v, "l");
        let marks = |a, b, c| vec![Some(a), Some(b), Some(c)];
        let (done, todo) = (Viewed::Viewed, Viewed::Unviewed);
        v.file_viewed = marks(done, todo, todo);
        v.top.set(0);
        v.next_unviewed();
        assert_eq!(v.file_at(v.top.get()), Some(2));
        assert_eq!(said(&v), None);
        v.file_viewed = marks(done, todo, done);
        v.next_unviewed();
        assert_eq!(
            said(&v),
            Some("unviewed files have no match · esc shows them")
        );
        v.file_viewed = marks(done, done, done);
        v.next_unviewed();
        assert_eq!(said(&v), Some("no unviewed file"));
    }

    /// Review of #395: a folded head shows no lines around it, so `e` and
    /// Enter have nothing to open there and read no file. A head with a
    /// match still offers its gap.
    #[test]
    fn a_folded_head_offers_no_hidden_lines() {
        let mut v = search_view(&[]);
        search_for(&mut v, "z");
        assert!(items(&v).contains(&Item::Row(5)));
        assert_eq!(v.gap_at(Item::Row(5)), None);
        assert_eq!(v.shown().gaps, 0);
        assert!(!v.available(MORE));
        assert!(v.enter().is_none(), "no file read");
        assert_eq!(v.reading, None);
        press(&mut v, KeyCode::Esc);
        search_for(&mut v, "guard");
        assert!(v.gap_at(Item::Row(5)).is_some());
        assert_eq!(v.shown().gaps, 1);
    }

    /// Review of #395: the same head again (the stored copy, then the
    /// fetched one; `r`) has the same rows: the answer holds for them, so
    /// no frame shows the diff unfiltered and nothing moves.
    #[test]
    fn the_same_head_again_keeps_the_filter() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        v.top.set(4);
        let before = items(&v);
        v.set_diff(rows(search_diff("a")), true);
        assert!(v.found().is_some(), "no unfiltered frame");
        assert_eq!(items(&v), before);
        assert_eq!(v.top.get(), 4);
        let frame = frame_at(&v, 100, 12, 0, IconSet::Unicode);
        assert!(frame[0].contains("3 matches in 1 of 4 hunks"), "{frame:#?}");
        // A head on top, which no line number finds, stays too.
        v.top.set(1);
        v.set_diff(rows(search_diff("a")), true);
        assert_eq!(v.top.get(), 1);
        // Other rows under the same head are not the same rows.
        let mut more = search_diff("a");
        more.files.push(file("d.rs", "@@ -1 +1 @@\n-a\n+b"));
        v.set_diff(rows(more), true);
        assert!(v.found().is_none());
    }

    /// Review of #395: Esc with a folded head on top whose gap is open:
    /// the gap's first line goes on top, and no other place.
    #[test]
    fn esc_on_a_folded_head_goes_to_its_first_line() {
        let mut v = DiffView::new(pr(), &[], Arc::default());
        let mut d = search_diff("a");
        d.files = vec![file(
            "a.rs",
            "@@ -1,2 +1,2 @@ fn one\n x\n-y\n+z\n@@ -10,1 +10,1 @@ fn two\n-p\n+q\n@@ -20,1 +20,1 @@ fn three\n-r\n+guard",
        )];
        v.set_diff(rows(d), true);
        press(&mut v, KeyCode::Char('E'));
        let text: Vec<String> = (1..=20)
            .map(|n| match n {
                1 => "x".to_owned(),
                2 => "z".to_owned(),
                10 => "q".to_owned(),
                20 => "guard".to_owned(),
                n => format!("line {n}"),
            })
            .collect();
        v.update(&text_of("a.rs", &text.join("\n")));
        search_for(&mut v, "guard");
        // Above it, the first hunk folds: its place here is not its place
        // in the whole diff.
        assert_eq!(items(&v)[2], Item::Row(5));
        v.top.set(2);
        let _ = v.shown();
        press(&mut v, KeyCode::Esc);
        let all = items(&v);
        assert!(
            matches!(all[v.top.get()], Item::Ctx(_, 3, 0)),
            "{:?}",
            all[v.top.get()]
        );
    }

    /// Review of #395: Esc with the row of folded files on top goes to
    /// the end, where those files were.
    #[test]
    fn esc_on_the_folded_row_goes_to_the_end() {
        let mut v = search_view(&[]);
        search_for(&mut v, "guard");
        v.top.set(items(&v).len() - 1);
        let _ = v.shown();
        press(&mut v, KeyCode::Esc);
        let all = items(&v);
        assert_eq!(v.top.get(), all.len() - 1);
        assert_eq!(all[v.top.get()], Item::Row(16));
    }

    /// Review of #395: a file with no lines is not a file with no match.
    /// The last row counts it apart.
    #[test]
    fn a_file_with_no_lines_is_counted_apart() {
        let mut big = file("big.json", "");
        big.patch = None;
        let mut d = search_diff("a");
        d.files.push(big);
        d.files_total = 4;
        let mut v = DiffView::new(pr(), &[], Arc::default());
        v.set_diff(rows(d), true);
        search_for(&mut v, "guard");
        assert_eq!(items(&v).last(), Some(&Item::NoMatch(2, 1)));
        v.top.set(0);
        let frame = frame_at(&v, 100, 12, 0, IconSet::Unicode);
        assert!(
            frame.iter().any(|l| l
                .contains("2 files have no match, 1 no lines to search, folded · esc shows them")),
            "{frame:#?}"
        );
        press(&mut v, KeyCode::Esc);
        search_for(&mut v, "nowhere");
        assert_eq!(items(&v), vec![Item::NoMatch(3, 1)]);
    }

    /// Review of #395: no thread is ever hidden. A thread on a folded hunk
    /// shows under its head; a file without a match keeps its header for
    /// its thread. `n` reaches them, and the head does not stick.
    #[test]
    fn threads_stay_while_slash_filters() {
        let on = |id, path, line| thread_on(id, path, Some(line), false, &["Why?"]);
        let mut v = search_view(&[
            on("T1", "a.rs", 2),
            on("T2", "b.rs", 5),
            on("T3", "b.rs", 5),
            on("T4", "b.rs", 5),
        ]);
        search_for(&mut v, "guard");
        use Item::Row;
        assert_eq!(
            items(&v),
            vec![
                Row(0),
                Row(1),
                Item::Thread(0),
                Row(5),
                Row(6),
                Row(7),
                Row(8),
                Row(9),
                Row(10),
                Item::Thread(1),
                Item::Thread(2),
                Item::Thread(3),
                Item::NoMatch(1, 0)
            ]
        );
        v.top.set(0);
        v.chosen = None;
        press(&mut v, KeyCode::Char('n'));
        assert_eq!(v.chosen.as_deref(), Some("T2"), "{:?}", said(&v));
        // The head of a folded hunk is only its head: it does not stick.
        v.top.set(8);
        assert!(v.sticky_hunk(&v.shown()).is_none());
        // The file with a thread shows, though it has no match.
        assert_eq!(v.file_place(1), Some(7));
        // With every hunk folded, `]` has nothing to go to.
        assert!(v.available(HUNK));
        press(&mut v, KeyCode::Esc);
        search_for(&mut v, "nowhere");
        assert!(items(&v).contains(&Item::Thread(1)));
        assert!(!v.available(HUNK));
    }

    /// Review of #395: the comments are copied for the search only while
    /// `/` is on: a thread update copies no text.
    #[test]
    fn thread_text_is_copied_only_while_slash_is_on() {
        let th = thread_on("T1", "a.rs", Some(2), false, &["Why?"]);
        let mut v = search_view(std::slice::from_ref(&th));
        assert!(v.search_threads.is_none());
        search_for(&mut v, "why");
        assert!(v.search_threads.is_some());
        press(&mut v, KeyCode::Esc);
        assert!(v.search_threads.is_none());
        let d = v.diff.clone().unwrap();
        v.mark_rows(&d);
        assert!(v.search_threads.is_none());
    }

    /// The cells of `v` drawn with colour off.
    fn cells(v: &DiffView, w: u16, h: u16) -> ratatui::buffer::Buffer {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(IconSet::Unicode, false);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        term.backend().buffer().clone()
    }

    /// Whether every cell of `text` on screen is underlined.
    fn underlined(b: &ratatui::buffer::Buffer, text: &str) -> bool {
        (0..b.area.height).any(|y| {
            let row: String = (0..b.area.width)
                .map(|x| b[(x, y)].symbol().to_owned())
                .collect();
            row.find(text).is_some_and(|byte| {
                let x = row[..byte].chars().count() as u16;
                (x..x + text.chars().count() as u16)
                    .all(|x| b[(x, y)].modifier.contains(Modifier::UNDERLINED))
            })
        })
    }

    /// Review of #395: thread text is underlined by the rule that counts
    /// it, where lower case is not ASCII too.
    #[test]
    fn thread_marks_follow_the_search() {
        let mut v = search_view(&[thread_on(
            "T1",
            "lock.rs",
            Some(1),
            false,
            &["Kein ÄRGER hier."],
        )]);
        search_for(&mut v, "ärger");
        assert!(underlined(&cells(&v, 100, 16), "ÄRGER"));
    }

    /// Review of #395: a hunk's section is searched and marked, in the
    /// head it shows in.
    #[test]
    fn a_section_matches_and_is_marked() {
        let mut v = search_view(&[]);
        search_for(&mut v, "fn one");
        assert_eq!(
            items(&v)[..5],
            [
                Item::Row(0),
                Item::Row(1),
                Item::Row(2),
                Item::Row(3),
                Item::Row(4)
            ]
        );
        v.top.set(0);
        assert!(underlined(&cells(&v, 100, 16), "fn one"));
    }

    /// Twelve files of 30 added lines for #657: rows 32 f to 32 f + 31
    /// are file f, its hunk's head and its lines. Each file has threads of
    /// long text (40 lines, more than a page) and of short text: two on
    /// line 3, one on line 4, one on line 20, one on its last line, and
    /// one under its header. A frame may wrap `share` bytes of it.
    fn long_threads(share: usize) -> DiffView {
        let lines: String = (1..=30).map(|n| format!("\n+line {n}")).collect();
        let long: String = (0..40).map(|n| format!("text {n}\n")).collect();
        let on = [
            (Some(3), long.as_str()),
            (Some(3), "short"),
            (Some(4), long.as_str()),
            (Some(20), "short"),
            (Some(30), long.as_str()),
            (None, "old"),
        ];
        let threads: Vec<ThreadRecord> = (0..12)
            .flat_map(|f| {
                on.iter().enumerate().map(move |(i, (line, text))| {
                    let (id, path) = (format!("T{f}-{i}"), format!("f{f}.rs"));
                    thread_on(&id, &path, *line, i % 2 == 1, &[text, "A reply."])
                })
            })
            .collect();
        let mut v = view_with(&threads);
        v.wrap_share = share;
        v.wrap_left.set(share);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: (0..12)
                    .map(|f| file(&format!("f{f}.rs"), &format!("@@ -0,0 +1,30 @@{lines}")))
                    .collect(),
                files_total: 12,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    /// #657: past a frame's share, thread text wraps near the screen
    /// first and the rest in the frames after. Every key then shows what
    /// it shows when all the text wraps at once: the same rows on the
    /// same lines, for scrolls, pages, jumps and the ends, with or
    /// without a frame between two keys, also at a new width. Only the
    /// overview rail, the last column, is of the rows known so far. When
    /// the rest has come, the line on top is the same.
    #[test]
    fn thread_text_that_waits_moves_no_row_on_screen() {
        // One byte: each frame wraps the threads near the screen and
        // one more.
        let (mut lazy, mut whole) = (long_threads(1), long_threads(usize::MAX));
        let key = |c: char| KeyEvent::from(KeyCode::Char(c));
        let ctrl = |c: char| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        let (up, down) = (
            KeyEvent::from(KeyCode::PageUp),
            KeyEvent::from(KeyCode::PageDown),
        );
        let screen = |v: &DiffView, w: u16| -> Vec<String> {
            frame_at(v, w, 20, 0, IconSet::Unicode)
                .into_iter()
                .map(|row| row.chars().take(usize::from(w) - 1).collect())
                .collect()
        };
        // Keys with no frame after them, as a held key sends them.
        let press = |lazy: &mut DiffView, whole: &mut DiffView, keys: &[KeyEvent]| {
            for k in keys {
                lazy.handle_key(*k);
                whole.handle_key(*k);
            }
        };
        let same = |lazy: &mut DiffView, whole: &mut DiffView, k: KeyEvent, w: u16| {
            press(lazy, whole, &[k]);
            assert_eq!(screen(lazy, w), screen(whole, w), "after {k:?} at {w}");
            assert!(whole.shown().waiting.is_empty());
        };
        let waiting = |v: &DiffView| v.shown().waiting.len();
        assert_eq!(screen(&lazy, 100), screen(&whole, 100));
        same(&mut lazy, &mut whole, key('b'), 100);
        assert!(waiting(&lazy) > 60, "most threads wait");
        // A thread's row keeps its line when text over it comes.
        same(&mut lazy, &mut whole, key('n'), 100);
        same(&mut lazy, &mut whole, key('n'), 100);
        // A page down to a file's last line, which has a long thread: the
        // sticky hunk head counts on the rows under the new top. To file
        // 8's header, then down until its last line is the last on
        // screen; no key came near that thread before.
        let on_top = |v: &DiffView| v.shown().items[v.top.get()];
        press(&mut lazy, &mut whole, &[key('}'); 8]);
        assert_eq!(on_top(&lazy), Item::Row(32 * 8));
        let line_17 = Item::Row(32 * 8 + 1 + 17);
        let mut steps = 0;
        while on_top(&lazy) != line_17 {
            press(&mut lazy, &mut whole, &[key('j')]);
            steps += 1;
            assert!(steps < 200, "line 17 of file 8 never comes on top");
        }
        same(&mut lazy, &mut whole, down, 100);
        // Two files down and a page up, with no frame between: the page
        // over the header is the end of a long thread's text.
        press(&mut lazy, &mut whole, &[key('}'); 2]);
        same(&mut lazy, &mut whole, up, 100);
        same(&mut lazy, &mut whole, up, 100);
        same(&mut lazy, &mut whole, key('k'), 100);
        // A hunk's head on the second line: the line over it is the end
        // of a thread's text.
        same(&mut lazy, &mut whole, key(']'), 100);
        same(&mut lazy, &mut whole, key(']'), 100);
        // The end is the end of the last thread's text.
        same(&mut lazy, &mut whole, key('G'), 100);
        for k in [key('k'), up, ctrl('u'), ctrl('p'), ctrl('d')] {
            same(&mut lazy, &mut whole, k, 100);
        }
        assert!(waiting(&lazy) > 20, "{} wait", waiting(&lazy));
        // A new width wraps every thread again: a thread on top, with
        // rows under it, keeps its text under its row.
        for k in [key('g'), key('n'), key('n')] {
            same(&mut lazy, &mut whole, k, 100);
        }
        while !matches!(on_top(&lazy), Item::Thread(_)) {
            same(&mut lazy, &mut whole, key('j'), 100);
        }
        for k in [key('j'), key('G'), up, key('N'), key('g'), key('n')] {
            same(&mut lazy, &mut whole, k, 80);
        }
        // `b` folds them all. At one more width, `b` on a chosen thread
        // under two others: its row keeps its line.
        same(&mut lazy, &mut whole, key('b'), 80);
        assert!(lazy.shown().texts.is_empty());
        for k in [key('g'), key('n'), key('n'), key('b')] {
            same(&mut lazy, &mut whole, k, 90);
        }
        assert_eq!(lazy.chosen.as_deref(), Some("T0-2"));
        // Into a thread's text, while most threads wait.
        for _ in 0..6 {
            same(&mut lazy, &mut whole, key('j'), 90);
        }
        assert!(waiting(&lazy) > 20, "{} wait", waiting(&lazy));
        let top = on_top(&lazy);
        assert!(matches!(top, Item::Text(..)), "{top:?}");
        // The frames the view asks for wrap the rest: no row moves.
        let mut frames = 0;
        while lazy.wrapping.get() {
            assert_eq!(screen(&lazy, 90), screen(&whole, 90), "frame {frames}");
            frames += 1;
            assert!(frames < 200, "the text never ends wrapping");
        }
        assert!(frames > 20, "{frames}");
        assert_eq!(waiting(&lazy), 0);
        assert_eq!(lazy.shown().items, whole.shown().items);
        assert_eq!(lazy.top.get(), whole.top.get());
        // With the rail too.
        assert_eq!(
            frame_at(&lazy, 90, 20, 0, IconSet::Unicode),
            frame_at(&whole, 90, 20, 0, IconSet::Unicode)
        );
    }

    /// The thread's lines as `thread_text` built them in one go before
    /// #744: the steps of a build over frames, joined, must be the same.
    fn thread_text(th: &ThreadRecord, room: usize) -> Vec<TextLine> {
        let room = room.max(10);
        let mut out = Vec::new();
        for (c, comment) in th.comments.iter().enumerate() {
            if comment.minimized == Some(true) {
                out.push(TextLine::Hidden(c));
                continue;
            }
            out.push(TextLine::Author(c));
            // NEX-243: code blocks that hold hidden characters say so.
            #[allow(clippy::disallowed_methods)] // The lines a view must show.
            let blocks = gic_core::markdown::hidden_code(&comment.body);
            let mut next = 0;
            for (i, line) in comment.body.trim_end().lines().enumerate() {
                while let Some(b) = blocks.get(next).filter(|b| b.start <= i) {
                    out.push(TextLine::Note(b.words(), b.suggestion));
                    next += 1;
                }
                let line = clean(line);
                if line.trim().is_empty() {
                    out.push(TextLine::Body(String::new()));
                    continue;
                }
                let marked = blocks.iter().any(|b| b.on(i) > 0);
                for (p, piece) in wrap(&line, room).into_iter().enumerate() {
                    out.push(if marked && p == 0 {
                        TextLine::Marked(piece)
                    } else {
                        TextLine::Body(piece)
                    });
                }
            }
        }
        let read = th.comments.len() as u64;
        if th.comments_total > read {
            // NEX-332: `o` opens the PR's files on GitHub, with the whole
            // thread. A versions diff, whose `o` opens a range, has no threads.
            // A thread reads its first comments (NEX-393).
            let text = format!(
                "the first {read} of {} comments · {} opens the PR on GitHub",
                th.comments_total, KEYS[BROWSE].hint
            );
            out.extend(wrap(&text, room).into_iter().map(TextLine::Cut));
        }
        out
    }

    /// A view of `threads` on a file of 30 added lines (rows: 0 the
    /// header, 1 the hunk's head, 1 + n line n), where a frame wraps
    /// `near` bytes of thread text near the screen and `far` bytes of the
    /// rest.
    fn wrap_view(threads: &[ThreadRecord], far: usize, near: usize) -> DiffView {
        let lines: String = (1..=30).map(|n| format!("\n+line {n}")).collect();
        let mut v = view_with(threads);
        v.wrap_share = far;
        v.near_share = near;
        v.wrap_left.set(far);
        v.near_left.set(near);
        v.set_diff(
            rows(PrDiff {
                head_oid: "a".repeat(40),
                base_oid: "b".repeat(40),
                base_ref: None,
                files: vec![file("a.rs", &format!("@@ -0,0 +1,30 @@{lines}"))],
                files_total: 1,
                fetched_at_ms: 0,
                blob_oids_known: true,
            }),
            true,
        );
        v
    }

    /// A thread on line 5 of `n` comments of five rows each at 80 columns.
    fn comments(n: usize) -> ThreadRecord {
        let texts: Vec<String> = (0..n)
            .map(|c| format!("Comment {c} starts here.\n{}", "word ".repeat(30)))
            .collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        thread_on("T1", "a.rs", Some(5), false, &texts)
    }

    /// One frame at 80x20: its rows without the overview rail, which
    /// shows the rows known so far.
    fn wrap_screen(v: &DiffView) -> Vec<String> {
        frame_at(v, 80, 20, 0, IconSet::Unicode)
            .into_iter()
            .map(|row| row.chars().take(79).collect())
            .collect()
    }

    /// #744: a thread's lines built step by step, a share in each frame,
    /// are the lines `thread_text` built at once: for hostile text, long
    /// and short comments, one GitHub hid, code blocks with hidden
    /// characters, a thread with comments not read and one with none, at
    /// many widths and shares.
    #[test]
    fn lines_wrapped_over_frames_are_the_thread_text() {
        let long = format!(
            "{}\n\n{}",
            "A long line of prose für Größe, a naïve one. ".repeat(60),
            "x".repeat(500)
        );
        let hidden = "Look:\n```rust\nlet a\u{202e} = 1;\nlet b = 2;\n```\n```suggestion\nlet c\u{200b} = 3;\n```\nAfter.";
        let mut texts: Vec<&str> = crate::components::text::HOSTILE.to_vec();
        texts.extend([long.as_str(), "short", hidden, "", "\n\n", "the end"]);
        let mut th = thread_on("T", "a.rs", Some(1), false, &texts);
        th.comments[3].minimized = Some(true);
        let n = th.comments.len();
        let mut threads = vec![thread_on("T0", "a.rs", Some(1), false, &[])];
        for total in [n as u64, n as u64 + 7] {
            th.comments_total = total;
            threads.push(th.clone());
        }
        threads[0].comments_total = 2;
        for th in &threads {
            for room in [0, 12, 40, 80, 190] {
                let want = thread_text(th, room);
                for share in [1, 300, 5_000, usize::MAX] {
                    for must in [true, false] {
                        let v = view_with(std::slice::from_ref(th));
                        v.wrap_left.set(share);
                        v.near_left.set(share);
                        let mut frames = 0;
                        let lines = loop {
                            if let (Some(l), _) = v.lines_of(0, room, must)
                                && l.whole
                            {
                                break l;
                            }
                            v.wrap_left.set(share);
                            v.near_left.set(share);
                            frames += 1;
                            assert!(frames < 1_000, "it never ends");
                        };
                        let got: Vec<TextLine> = (0..lines.len())
                            .filter_map(|j| lines.get(j).cloned())
                            .collect();
                        assert_eq!(got, want, "{} at {room}, {share}", th.node_id);
                        assert_eq!(lines.get(lines.len()), None);
                        if share == 1 {
                            assert_eq!(frames + 1, n.max(1).min(th.comments.len().max(1)));
                        }
                    }
                }
            }
        }
    }

    /// #744: a long thread unfolded near the screen shows the comments
    /// that wrapped in the frame's share, and under them one row that says
    /// the rest wraps. The rows above the thread stay on their lines;
    /// those under it move down as the text comes. When all of it came,
    /// the screen is that of a view that wrapped it at once.
    #[test]
    fn a_long_thread_wraps_over_frames_under_its_row() {
        let th = comments(6);
        let mut lazy = wrap_view(std::slice::from_ref(&th), 0, 1);
        let mut whole = wrap_view(&[th], usize::MAX, usize::MAX);
        assert_eq!(wrap_screen(&lazy), wrap_screen(&whole));
        press(&mut lazy, KeyCode::Enter);
        press(&mut whole, KeyCode::Enter);
        let (shown, all) = (wrap_screen(&lazy), wrap_screen(&whole));
        let at = |rows: &[String], text: &str| rows.iter().position(|r| r.contains(text));
        // The first comment, then the row that says the rest wraps.
        let first = at(&shown, "Comment 0 starts here").expect("the first comment shows");
        let wrapping = at(&shown, "Wrapping").expect("the rest wraps");
        assert_eq!(
            shown[wrapping].trim_end(),
            "▌           Wrapping the rest of this thread⋯"
        );
        assert_eq!(at(&shown, "Comment 1 starts"), None);
        assert_eq!(at(&all, "Wrapping"), None);
        // Each frame: the rows above the thread's text stay; the row
        // that says it wraps, and line 6 under it, move down.
        let above = first - 1;
        assert_eq!(shown[..above], all[..above]);
        let mut under = wrapping;
        let mut frames = 0;
        loop {
            let shown = wrap_screen(&lazy);
            assert_eq!(shown[..above], all[..above], "frame {frames}");
            let next = at(&shown, "Wrapping")
                .or_else(|| at(&shown, "line 6"))
                .unwrap_or(20);
            assert!(next >= under, "the rows under it went up at frame {frames}");
            under = next;
            frames += 1;
            if !lazy.wrapping.get() {
                break;
            }
            assert!(frames < 50, "the text never ends wrapping");
        }
        assert_eq!(frames, 5, "a comment a frame");
        assert!(under > wrapping, "the rows under it moved down");
        assert_eq!(lazy.shown().items, whole.shown().items);
        assert_eq!(wrap_screen(&lazy), wrap_screen(&whole));
    }

    /// #744: while a thread's text wraps, a row on top stays on top: in
    /// the thread's text, and on a line under the thread whose text comes
    /// in over it.
    #[test]
    fn a_row_on_top_stays_while_a_thread_wraps() {
        let on_top = |v: &DiffView| v.shown().items[v.top.get()];
        // A line of the thread's text on top: the comments come under it.
        let mut v = wrap_view(&[comments(40)], 0, 1);
        wrap_screen(&v);
        press(&mut v, KeyCode::Enter);
        while on_top(&v) != Item::Text(0, 2) {
            press(&mut v, KeyCode::Char('j'));
            assert!(v.top.get() < 20, "the text never comes on top");
        }
        let first = wrap_screen(&v);
        assert!(v.wrapping.get(), "it still wraps");
        let mut frames = 0;
        while v.wrapping.get() {
            assert_eq!(on_top(&v), Item::Text(0, 2));
            assert_eq!(wrap_screen(&v)[..3], first[..3], "frame {frames}");
            frames += 1;
        }
        assert!(frames > 20, "{frames}");
        // Line 6 on top, under the thread whose text is still to come
        // over it: no row on screen moves.
        let mut v = wrap_view(&[comments(40)], 1, 1);
        wrap_screen(&v);
        press(&mut v, KeyCode::Enter);
        let at = v.shown().items.iter().position(|it| *it == Item::Row(7));
        v.top.set(at.expect("line 6 shows"));
        let first = wrap_screen(&v);
        assert!(v.wrapping.get(), "it still wraps");
        let mut frames = 0;
        while v.wrapping.get() {
            assert_eq!(on_top(&v), Item::Row(7));
            assert_eq!(wrap_screen(&v), first, "frame {frames}");
            frames += 1;
            assert!(frames < 100, "the text never ends wrapping");
        }
        assert!(frames > 20, "{frames}");
        assert_eq!(on_top(&v), Item::Row(7));
    }

    /// #744: `/` searches the comments' text, not the rows that wrapped:
    /// a word in a thread's last comment is a match while the thread
    /// still wraps, never "no match", and it shows once all came.
    #[test]
    fn a_search_finds_a_word_in_a_thread_that_still_wraps() {
        let texts: Vec<String> = (0..6)
            .map(|c| format!("Comment {c}.\n{}", "word ".repeat(30)))
            .chain(["The last one says zebra.".to_owned()])
            .collect();
        let texts: Vec<&str> = texts.iter().map(String::as_str).collect();
        let mut v = search_view(&[thread_on("T1", "lock.rs", Some(1), false, &texts)]);
        (v.wrap_share, v.near_share) = (0, 1);
        v.wrap_left.set(0);
        v.near_left.set(1);
        search_for(&mut v, "zebra");
        let screen = |v: &DiffView| frame_at(v, 100, 60, 0, IconSet::Unicode).join("\n");
        let shown = screen(&v);
        assert!(shown.contains("/zebra (1 match in "), "{shown}");
        assert!(
            shown.contains("Wrapping the rest of this thread"),
            "{shown}"
        );
        assert!(!shown.contains("says zebra"), "{shown}");
        let mut frames = 0;
        while v.wrapping.get() {
            let shown = screen(&v);
            assert!(
                shown.contains("/zebra (1 match in "),
                "frame {frames}: {shown}"
            );
            frames += 1;
            assert!(frames < 50, "the text never ends wrapping");
        }
        let shown = screen(&v);
        assert!(shown.contains("The last one says zebra."), "{shown}");
        assert!(!shown.contains("Wrapping"), "{shown}");
    }
}
