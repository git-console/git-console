//! A PR's diff (NEX-29): every file in one scroll, a header per file, and
//! `f` to jump to a file. Read-only by design: review comments belong in
//! the browser (founder, 2026-09-25).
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

use std::cell::{Cell, Ref, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ngt_core::cache::{PrSummary, ThreadRecord};
use ngt_core::diff::rows::{DiffRows, Layout as Rows, LineRow, Row, TreeNode};
use ngt_core::diff::{FileDiff, LineKind, Viewed, ViewedFiles};
use ngt_core::session::{Command, Update};
use ngt_core::syntax::{LineColours, Run};
use ngt_core::web::Page;
use ngt_proto::PrId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::popup::{Filter, Look, Step};
use super::status::{Fresh, Message};
use super::text::{clean, clean_code_from, fit, fit_middle, visible, width, wrap};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{self, Entry, HELP_ONLY, Key};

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
    },
    Entry {
        keys: &[Key::char(']'), Key::char('[')],
        hint: "]/[",
        label: "next/previous hunk",
        priority: 2,
    },
    Entry {
        keys: &[Key::char('}'), Key::char('{')],
        hint: "}/{",
        label: "next/previous file",
        priority: 2,
    },
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "files",
        priority: 3,
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "file tree",
        priority: 3,
    },
    Entry {
        keys: &[Key::char('u')],
        hint: "u",
        label: "next unviewed file",
        priority: 4,
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "show/fold generated files",
        priority: 4,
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
    },
    Entry {
        keys: &[Key::char('h'), Key::char('l'), Key::char('0')],
        hint: "h/l/0",
        label: "scroll sideways",
        // Shown when there is room: a cut line ends in the ellipsis glyph.
        priority: 5,
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 4,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 5,
    },
    // NEX-161: as in the PR view, where they visit every thread.
    Entry {
        keys: &[Key::ctrl('n'), Key::ctrl('p')],
        hint: "ctrl-n/ctrl-p",
        label: "next/previous thread",
        priority: HELP_ONLY,
    },
    // NEX-205: as in the PR view.
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous open thread",
        priority: 2,
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open/fold a thread",
        priority: 3,
    },
    // NEX-177.
    Entry {
        keys: &[Key::char('w')],
        hint: "w",
        label: "wrap or cut long lines",
        priority: 4,
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "split, unified or by width",
        priority: 4,
    },
    crate::keys::COPY,
];

const SCROLL: usize = 0;
const HUNK: usize = 1;
const FILE: usize = 2;
const PICK: usize = 3;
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

/// Columns `h` and `l` move.
const SIDE_STEP: usize = 8;

/// Files read ahead for syntax colour, after the ones in view (NEX-156).
const AHEAD: usize = 2;

/// From this width the file tree shows beside the diff; narrower, it
/// takes the whole body.
const TREE_BESIDE: u16 = 100;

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
    /// Line `k` of an unfolded thread's text.
    Text(usize, usize),
    /// Piece `k` (1, 2, …) of a wrapped line, by its row (NEX-177).
    Wrap(usize, usize),
    /// A row of the split view (NEX-177): the old side's row and the new
    /// side's (a context line is on both), and the piece of a wrapped pair
    /// (0 first).
    Pair(Option<usize>, Option<usize>, usize),
}

/// Where the rows of measured wrapped lines start (`Shown::starts`): the
/// char and its byte, so a row is drawn without walking the line before
/// it.
type Starts = HashMap<(usize, usize), Vec<(usize, usize)>>;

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

/// A wrapped line takes at most this many rows; the last one then ends in
/// the cut mark (NEX-177). A minified file can hold a line of megabytes:
/// 45,000 rows of it help no reader, and `w` cuts it so h/l scroll it.
const WRAP_ROWS: usize = 100;

/// One line of an unfolded thread, cut to the screen's width.
#[derive(Debug, Clone, PartialEq, Eq)]
enum TextLine {
    /// Who wrote comment `c`, and when (the age is drawn with the frame).
    Author(usize),
    /// A piece of a comment's text, cleaned.
    Body(String),
    /// GitHub hid comment `c` (minimized): why.
    Hidden(usize),
    /// Not every comment was read.
    Cut(String),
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
    texts: HashMap<usize, Vec<TextLine>>,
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
}

pub struct DiffView {
    pr: PrSummary,
    /// The diff and its rows, built by core (NEX-109).
    diff: Option<Arc<DiffRows>>,
    /// The diff is for the PR's latest known head.
    current: bool,
    error: Option<String>,
    /// Rows (indices into the diff's rows) with a review thread on their
    /// line.
    threads: HashSet<usize>,
    /// The PR's review threads, as its detail last brought them.
    list: Vec<ThreadRecord>,
    /// The threads after each row with a thread on its line, by row.
    after_row: HashMap<usize, Vec<usize>>,
    /// Per file: the threads on its lines, and those whose line is not in
    /// the diff (outdated), which show under the file's header.
    on_lines: Vec<Vec<usize>>,
    off_lines: Vec<Vec<usize>>,
    /// Unfolded threads, by node ID: a new detail keeps them.
    unfolded: HashSet<String>,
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
    /// Threads per file, by index.
    file_threads: Vec<usize>,
    /// Threads per tree row; a folder counts those of all its files.
    tree_threads: Vec<usize>,
    /// The tree row of each file.
    tree_rows: Vec<usize>,
    /// Syntax colour per row (NEX-72): `(start, end, colour)` over the
    /// chars of the line's text. `None` until it arrives, or when the line
    /// stays plain.
    paint: Vec<Option<Vec<(usize, usize, u8)>>>,
    /// Generated files show their lines (`z`, NEX-156).
    open_generated: bool,
    /// The place, in the shown rows, of the first row on screen.
    top: Cell<usize>,
    left: usize,
    /// Rows the last frame showed, for paging.
    page: Cell<usize>,
    /// The `f` file picker: a filter over the files.
    picker: Option<Filter>,
    /// The file tree is open (`t`, NEX-156).
    tree: bool,
    /// GitHub's Viewed marks, as the session last sent them (NEX-156).
    viewed: Option<Arc<ViewedFiles>>,
    /// Each file's mark, when the marks are for this diff's head; `None`
    /// is unknown, never "unviewed".
    file_viewed: Vec<Option<Viewed>>,
    /// Reading the marks failed: why.
    viewed_error: Option<String>,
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
}

impl DiffView {
    /// `threads`: the PR's review threads, to mark their lines. The PR's
    /// detail can bring them later (NEX-158: `d` in the list).
    pub fn new(pr: PrSummary, threads: &[ThreadRecord]) -> Self {
        Self {
            pr,
            diff: None,
            current: false,
            error: None,
            threads: HashSet::new(),
            list: threads.to_vec(),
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
            file_threads: Vec::new(),
            tree_threads: Vec::new(),
            tree_rows: Vec::new(),
            paint: Vec::new(),
            open_generated: false,
            top: Cell::new(0),
            left: 0,
            page: Cell::new(20),
            picker: None,
            tree: false,
            viewed: None,
            file_viewed: Vec::new(),
            viewed_error: None,
            asked: HashSet::new(),
            ahead: HashSet::new(),
            coloured: HashSet::new(),
            colour_error: None,
            said: None,
            goal: None,
        }
    }

    /// Open at `line` of `path` on one side (a review thread's place,
    /// NEX-161), or at the file when the line is gone (`None`).
    pub fn at_line(mut self, path: &str, right: bool, line: Option<u64>) -> Self {
        self.goal = Some((path.to_owned(), right, line));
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
        let Some(i) = d.files().iter().position(|f| f.path == path) else {
            self.note("the thread's file is not in this diff");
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
        match row.and_then(|r| self.place_of_row(r)) {
            Some(at) => self.top.set(at.saturating_sub(2).max(header)),
            None => {
                self.top.set(header);
                self.note("the thread's line is not in this diff (outdated)");
            }
        }
        self.top.set(self.top.get().min(self.max_top()));
    }

    fn id(&self) -> &PrId {
        &self.pr.id
    }

    /// Take a new diff: its rows are built (NEX-109); only the thread marks
    /// are found here, in the files that have threads. The view keeps its
    /// place: the same file, as near the same row as the new diff allows.
    fn set_diff(&mut self, diff: Arc<DiffRows>, current: bool) {
        let keep = self
            .file_at(self.top.get())
            .map(|i| self.files()[i].path.clone());
        self.mark_rows(&diff);
        self.tree_rows = vec![0; diff.files().len()];
        for (k, t) in diff.tree.iter().enumerate() {
            if let TreeNode::File { index, .. } = t.node
                && let Some(slot) = self.tree_rows.get_mut(index)
            {
                *slot = k;
            }
        }
        self.paint = vec![None; diff.rows.len()];
        self.diff = Some(diff);
        self.reshow();
        self.current = current;
        self.error = None;
        self.map_viewed();
        // New rows have no colour yet: ask again as files come into view.
        self.asked.clear();
        self.ahead.clear();
        self.coloured.clear();
        self.colour_error = None;
        let at = keep.and_then(|p| self.files().iter().position(|f| f.path == p));
        self.top.set(
            at.and_then(|i| self.file_place(i))
                .unwrap_or(0)
                .min(self.max_top()),
        );
        self.go_to_goal();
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
        for (k, th) in self.list.iter().enumerate() {
            let Some(i) = diff.files().iter().position(|f| f.path == th.path) else {
                continue;
            };
            self.file_threads[i] += 1;
            let start = diff.file_rows[i];
            let end = diff
                .file_rows
                .get(i + 1)
                .copied()
                .unwrap_or(diff.rows.len());
            let right = th.diff_side.as_deref() != Some("LEFT");
            let row = th.line.and_then(|n| {
                (start..end).find(|&r| match &diff.rows[r] {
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
        }
        // A folder counts the threads of every file in it.
        self.tree_threads = vec![0; diff.tree.len()];
        let mut open: Vec<(usize, usize)> = Vec::new();
        for (k, t) in diff.tree.iter().enumerate() {
            while open.last().is_some_and(|(_, end)| *end <= k) {
                open.pop();
            }
            match &t.node {
                TreeNode::Folder { end, .. } => open.push((k, *end)),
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
        if let (Some(d), Some(v)) = (&self.diff, &self.viewed)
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
        match (&self.diff, &self.viewed) {
            (Some(d), Some(v)) => v.head_oid == d.diff.head_oid,
            _ => false,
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
                .is_none_or(|s| s.cols != cols);
        if stale {
            let anchor = self
                .shown_cache
                .borrow()
                .as_ref()
                .and_then(|s| s.items.get(self.top.get()).copied());
            let built = self.build_shown(cols);
            if let Some(at) = anchor.and_then(|a| place_of(&built.items, a)) {
                self.top.set(at);
            }
            self.top
                .set(self.top.get().min(built.items.len().saturating_sub(1)));
            self.shown_cache.replace(Some(built));
            self.dirty.set(false);
        }
        Ref::map(self.shown_cache.borrow(), |s| {
            s.as_ref().expect("the rows on screen were just built")
        })
    }

    /// Something the rows on screen depend on changed.
    fn reshow(&self) {
        self.dirty.set(true);
    }

    /// The lines show side by side at `cols` columns (NEX-177).
    fn splits(&self, cols: usize) -> bool {
        match self.mode {
            Mode::Auto => cols >= SPLIT_FROM,
            Mode::Unified => false,
            Mode::Split => true,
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
    fn build_shown(&self, cols: usize) -> Shown {
        let split = self.splits(cols);
        let mut s = Shown {
            cols,
            split,
            ..Shown::default()
        };
        let Some(d) = self.diff.as_ref() else {
            return s;
        };
        let num_w = d.number_width;
        let room = cols.saturating_sub(text_indent(num_w) + 2);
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
        let line = |r: usize| match &d.rows[r] {
            Row::Line(l) => Some(l),
            _ => None,
        };
        let starts = RefCell::new(HashMap::new());
        let count = |r: Option<usize>, width: usize| {
            let Some((r, l)) = r.and_then(|r| line(r).map(|l| (r, l))) else {
                return 1;
            };
            if !self.wrap {
                return 1;
            }
            match Pieces::of(&l.text, width) {
                Pieces::Rows(n) => n,
                Pieces::Measured(at) => {
                    let n = at.len().min(WRAP_ROWS);
                    starts.borrow_mut().insert((r, width), at);
                    n
                }
            }
        };
        let mut file = None;
        let none: &[usize] = &[];
        // A run of removed lines, then of added ones, waiting for its pair.
        let (mut minus, mut plus): (Vec<usize>, Vec<usize>) = (Vec::new(), Vec::new());
        let threads = |s: &mut Shown, after: &[usize]| {
            for &k in after {
                s.items.push(Item::Thread(k));
                s.threads += 1;
                s.open += usize::from(!self.list[k].is_resolved);
                if self.unfolded.contains(&self.list[k].node_id) {
                    let text = thread_text(&self.list[k], room);
                    s.items.extend((0..text.len()).map(|j| Item::Text(k, j)));
                    s.texts.insert(k, text);
                }
            }
        };
        let after = |r: usize| self.after_row.get(&r).map_or(none, Vec::as_slice);
        let flush = |s: &mut Shown, minus: &mut Vec<usize>, plus: &mut Vec<usize>| {
            for k in 0..minus.len().max(plus.len()) {
                let (l, r) = (minus.get(k).copied(), plus.get(k).copied());
                let n = count(l, left_room).max(count(r, right_room));
                s.items.extend((0..n).map(|p| Item::Pair(l, r, p)));
                for side in [l, r].into_iter().flatten() {
                    threads(s, after(side));
                }
            }
            minus.clear();
            plus.clear();
        };
        for &r in &self.layout().rows {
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
            let after = match &d.rows[r] {
                Row::File(i) => {
                    s.files.push(s.items.len());
                    file = Some(*i);
                    self.off_lines.get(*i).map_or(none, Vec::as_slice)
                }
                Row::Hunk(_) => {
                    s.hunks.push(s.items.len());
                    none
                }
                Row::Folded => file
                    .and_then(|i| self.on_lines.get(i))
                    .map_or(none, Vec::as_slice),
                _ => after(r),
            };
            s.items.push(Item::Row(r));
            if line(r).is_some() {
                let n = count(Some(r), unified_room);
                s.items.extend((1..n).map(|p| Item::Wrap(r, p)));
            }
            threads(&mut s, after);
        }
        flush(&mut s, &mut minus, &mut plus);
        s.starts = starts.into_inner();
        s
    }

    /// The row at place `at` of the rows on screen; `None` for a thread.
    fn row(&self, at: usize) -> Option<&Row> {
        let d = self.diff.as_ref()?;
        match self.shown().items.get(at).copied() {
            Some(Item::Row(r) | Item::Wrap(r, _)) => d.rows.get(r),
            Some(Item::Pair(l, r, _)) => l.or(r).and_then(|r| d.rows.get(r)),
            _ => None,
        }
    }

    /// The file whose rows include place `at`.
    fn file_at(&self, at: usize) -> Option<usize> {
        match self.shown().files.binary_search(&at) {
            Ok(i) => Some(i),
            Err(0) => None,
            Err(i) => Some(i - 1),
        }
    }

    /// The place of file `i`'s header on screen.
    fn file_place(&self, i: usize) -> Option<usize> {
        self.shown().files.get(i).copied()
    }

    /// The place of diff row `r` on screen, if it shows.
    fn place_of_row(&self, r: usize) -> Option<usize> {
        place_of(&self.shown().items, Item::Row(r))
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

    /// `}` and `{` (NEX-156): to the next or the previous file's header,
    /// also from inside a file. At the last or first file nothing moves,
    /// and the header says so.
    fn jump_file(&mut self, forward: bool) {
        let target = if forward {
            self.shown()
                .files
                .iter()
                .copied()
                .find(|&f| f > self.top.get())
        } else {
            self.file_at(self.top.get())
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| self.file_place(i))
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
            let hunks = &self.shown().hunks;
            if forward {
                hunks.iter().copied().find(|&h| h > self.top.get() + 1)
            } else {
                hunks.iter().rev().copied().find(|&h| h <= self.top.get())
            }
        };
        match target {
            Some(h) => self.top.set(h.saturating_sub(1)),
            None if forward => self.note("this is the last hunk"),
            None => self.note("this is the first hunk"),
        }
    }

    /// Ctrl-n and Ctrl-p (NEX-161): the next or the previous thread, any
    /// state; `n` and `N` (NEX-205): the next or the previous open one,
    /// across files, as in the PR view. Its row shows on the third line,
    /// and it is the one Enter opens.
    fn jump_thread(&mut self, forward: bool, open_only: bool) {
        let here = self.top.get() + 2;
        let target = {
            let shown = self.shown();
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
                self.chosen = Some(self.list[k].node_id.clone());
            }
            _ if forward => self.note(&format!("no {what} below")),
            _ => self.note(&format!("no {what} above")),
        }
    }

    /// Enter (NEX-205): unfold or fold the chosen thread when it is on
    /// screen, else the first thread on screen, which becomes the chosen
    /// one.
    fn toggle_thread(&mut self) {
        let page = self.page.get().max(1);
        let found = {
            let shown = self.shown();
            let end = (self.top.get() + page + 1).min(shown.items.len());
            let on_screen = |id: Option<&str>| {
                (self.top.get()..end).find_map(|p| match shown.items[p] {
                    Item::Thread(k) if id.is_none_or(|id| self.list[k].node_id == id) => {
                        Some((p, k))
                    }
                    _ => None,
                })
            };
            on_screen(self.chosen.as_deref()).or_else(|| on_screen(None))
        };
        let Some((_, k)) = found else {
            self.note("no thread on screen");
            return;
        };
        // Its text comes after its row: the row keeps its place.
        let id = self.list[k].node_id.clone();
        if !self.unfolded.remove(&id) {
            self.unfolded.insert(id.clone());
        }
        self.chosen = Some(id);
        self.reshow();
    }

    /// `n` (NEX-156): the next file not marked viewed on GitHub, or
    /// changed since; after the last file, from the first.
    fn next_unviewed(&mut self) {
        let n = self.file_viewed.len();
        let start = self.file_at(self.top.get()).map_or(0, |i| i + 1);
        let found = (0..n).map(|k| (start + k) % n).find(|&i| {
            matches!(
                self.file_viewed[i],
                Some(Viewed::Unviewed | Viewed::Changed)
            )
        });
        match found.and_then(|i| self.file_place(i)) {
            Some(at) => self.top.set(at),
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
            Some(Item::Row(r) | Item::Wrap(r, _)) => Some(r),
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

    /// Files matching the picker's text, as indices.
    fn picked(&self, query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        self.files()
            .iter()
            .enumerate()
            .filter(|(_, f)| q.is_empty() || f.path.to_lowercase().contains(&q))
            .map(|(i, _)| i)
            .collect()
    }

    fn picker_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut p) = self.picker.take() else {
            return Action::None;
        };
        match p.key(key, |q| self.picked(q).len()) {
            Step::Open => self.picker = Some(p),
            Step::Closed => {}
            Step::Chosen(row) => {
                if let Some(at) = row
                    .and_then(|r| self.picked(p.query()).get(r).copied())
                    .and_then(|i| self.file_place(i))
                {
                    self.top.set(at);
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
                .and_then(|runs| paint_of(&l.raw, &l.text, runs));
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

    fn header_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(d) = self.diff.as_ref().map(|d| &d.diff) else {
            return match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(
                    format!(
                        " Loading the diff of {}{}",
                        self.pr.pr_ref, t.icons.ellipsis
                    ),
                    t.dim,
                ),
            };
        };
        let (adds, dels) = d
            .files
            .iter()
            .fold((0, 0), |(a, r), f| (a + f.additions, r + f.deletions));
        let head: String = d.head_oid.chars().take(7).collect();
        let mut spans = vec![
            Span::styled(format!(" {} ", self.pr.pr_ref), t.title),
            Span::raw(format!(
                "· {} {} · ",
                d.files_total,
                if d.files_total == 1 { "file" } else { "files" }
            )),
            Span::styled(format!("+{adds}"), t.added),
            Span::raw(" "),
            Span::styled(format!("-{dels}"), t.removed),
            Span::styled(format!(" · on {head}"), t.dim),
        ];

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
        if self.viewed_known() {
            let seen = self
                .file_viewed
                .iter()
                .filter(|v| **v == Some(Viewed::Viewed))
                .count();
            let unknown = self.file_viewed.iter().filter(|v| v.is_none()).count();
            let mut text = format!(" · {seen}/{} viewed", self.file_viewed.len());
            if unknown > 0 {
                text.push_str(&format!(", {unknown} not known"));
            }
            // Before the head and the age: a narrow header keeps it.
            spans.insert(5, Span::raw(text));
        }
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
        // The header says it failed; here is why. A moved PR: the diff on
        // screen is of an older head, so it may be untrue.
        if let Some(e) = &self.error {
            spans.push(Span::styled(
                format!(" · {} update failed: {}", t.icons.bad, clean(e)),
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
        spans.push(Span::styled(format!(" · {layout}{cut}"), t.dim));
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
        starts: &Starts,
    ) -> Line<'static> {
        let t = ctx.theme;
        match row {
            Row::File(i) => self.file_line(*i, ctx, cols),
            Row::Generated(n) => {
                let files = if *n == 1 { "file" } else { "files" };
                let text = if self.open_generated {
                    format!(
                        "   {n} generated {files} shown · {} folds them",
                        KEYS[FOLD].hint
                    )
                } else {
                    format!(
                        "   {n} generated {files} folded · {} shows them",
                        KEYS[FOLD].hint
                    )
                };
                Line::styled(text, t.dim)
            }
            Row::Folded => Line::styled("   generated file, folded", t.dim),
            Row::Note(text) => Line::styled(format!("   {}", clean(text)), t.dim),
            Row::Hunk(h) => Line::styled(format!(" {}", clean(h)), t.hunk),
            Row::Line(l) => self.line_row(at, l, 0, ctx, num_w, cols, starts),
        }
    }

    /// Line row `at` in the unified view, or piece `piece` of it when long
    /// lines wrap (NEX-177): the rest of a line has no numbers, and the
    /// wrap mark in place of the sign.
    #[allow(clippy::too_many_arguments)]
    fn line_row(
        &self,
        at: usize,
        l: &LineRow,
        piece: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
        starts: &Starts,
    ) -> Line<'static> {
        let t = ctx.theme;
        let (mark, style, numbers) = line_style(l.kind, t);
        let num = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
        let room = cols.saturating_sub(text_indent(num_w));
        let mut spans = if piece == 0 {
            let gutter = if self.threads.contains(&at) {
                Span::styled(t.icons.pending, t.warn)
            } else {
                Span::raw(" ")
            };
            vec![
                gutter,
                Span::styled(
                    format!("{:>num_w$} {:>num_w$} ", num(l.old), num(l.new)),
                    numbers,
                ),
                Span::styled(format!("{mark} "), style),
            ]
        } else {
            vec![
                Span::raw(" ".repeat(1 + 2 * num_w + 2)),
                Span::styled(format!("{} ", t.icons.wrapped), t.dim),
            ]
        };
        let at_starts = starts.get(&(at, room)).map(Vec::as_slice);
        spans.extend(self.code(at, l, piece, room, ctx, at_starts));
        Line::from(spans)
    }

    /// A row of the split view (NEX-177): the old side's line, a bar, the
    /// new side's line; piece `piece` of each when long lines wrap. A side
    /// with no line, or with fewer pieces, is blank.
    #[allow(clippy::too_many_arguments)]
    fn pair_row(
        &self,
        old: Option<usize>,
        new: Option<usize>,
        piece: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        cols: usize,
        starts: &Starts,
    ) -> Line<'static> {
        let t = ctx.theme;
        let (left, right) = side_width(cols);
        // A thread's mark sits beside the side its line is on.
        let mark = |r: Option<usize>| {
            if piece == 0 && r.is_some_and(|r| self.threads.contains(&r)) {
                Span::styled(t.icons.pending, t.warn)
            } else {
                Span::raw(" ")
            }
        };
        // A context line is on both sides: its mark once, on the left.
        let new_mark = if new == old {
            Span::raw(" ")
        } else {
            mark(new)
        };
        let mut spans = vec![mark(old)];
        spans.extend(self.side(old, false, piece, left, ctx, num_w, starts));
        spans.push(Span::styled(t.icons.border.vertical_left, t.dim));
        spans.push(new_mark);
        spans.extend(self.side(new, true, piece, right, ctx, num_w, starts));
        Line::from(spans)
    }

    /// One side of a split row, `cols` wide: the old side shows the old
    /// line number, the new side the new one.
    #[allow(clippy::too_many_arguments)]
    fn side(
        &self,
        row: Option<usize>,
        new_side: bool,
        piece: usize,
        cols: usize,
        ctx: &Ctx<'_>,
        num_w: usize,
        starts: &Starts,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let line = row.and_then(|at| match self.diff.as_ref().map(|d| &d.rows[at]) {
            Some(Row::Line(l)) => Some((at, l)),
            _ => None,
        });
        let room = cols.saturating_sub(side_indent(num_w));
        let blank = vec![Span::raw(" ".repeat(cols))];
        let Some((at, l)) = line else {
            return blank;
        };
        let at_starts = starts.get(&(at, room)).map(Vec::as_slice);
        // A side with fewer rows than its pair is blank below them. A
        // measured line has its starts; any other is counted without
        // measuring.
        if piece > 0 {
            let rows = match at_starts {
                Some(s) => s.len().min(WRAP_ROWS),
                None => match Pieces::of(&l.text, room) {
                    Pieces::Rows(n) => n,
                    Pieces::Measured(_) => 1,
                },
            };
            if !self.wrap || piece >= rows {
                return blank;
            }
        }
        let (mark, style, numbers) = line_style(l.kind, t);
        let n = if new_side { l.new } else { l.old };
        let mut spans = if piece == 0 {
            vec![
                Span::styled(
                    format!("{:>num_w$} ", n.map_or(String::new(), |n| n.to_string())),
                    numbers,
                ),
                Span::styled(format!("{mark} "), style),
            ]
        } else {
            vec![
                Span::raw(" ".repeat(num_w + 1)),
                Span::styled(format!("{} ", t.icons.wrapped), t.dim),
            ]
        };
        let code = self.code(at, l, piece, room, ctx, at_starts);
        let used: usize = code.iter().map(Span::width).sum();
        spans.extend(code);
        spans.push(Span::raw(" ".repeat(room.saturating_sub(used))));
        spans
    }

    /// The code of line `l` (row `at`) in at most `room` cells: piece
    /// `piece` when long lines wrap (NEX-177), else from the sideways
    /// scroll, with a mark where it is cut (NEX-55). Changed words in
    /// reverse video, syntax colour, or the line's colour.
    /// `starts`: where its rows start, when the line was measured.
    fn code(
        &self,
        at: usize,
        l: &LineRow,
        piece: usize,
        room: usize,
        ctx: &Ctx<'_>,
        starts: Option<&[(usize, usize)]>,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let (_, style, _) = line_style(l.kind, t);
        let text = &l.text;
        // The last row of a line that goes on past `WRAP_ROWS` ends in the
        // cut mark.
        let last = piece + 1 == WRAP_ROWS;
        // `(char, byte)` where the drawing starts, the char it stops at.
        let (start, end, cut) = if self.wrap {
            match starts {
                Some(at) => (
                    at.get(piece).copied().unwrap_or((usize::MAX, text.len())),
                    at.get(piece + 1).map_or(usize::MAX, |(c, _)| *c),
                    last && at.len() > WRAP_ROWS,
                ),
                // One byte per char: the char is the byte.
                None if text.is_ascii() => {
                    let start = (piece * room).min(text.len());
                    (
                        (start, start),
                        start + room,
                        last && text.len() > start + room,
                    )
                }
                // It fits in one row.
                None => ((0, 0), usize::MAX, false),
            }
        } else {
            // Only the part the screen needs is measured (NEX-146).
            let cut = room > 0 && width(visible(text, self.left, room)) > room;
            let byte = text
                .char_indices()
                .nth(self.left)
                .map_or(text.len(), |(b, _)| b);
            ((self.left, byte), usize::MAX, cut)
        };
        let (start, byte) = start;
        let max = if cut { room - 1 } else { room };
        // Syntax colour replaces the line's colour in the code (NEX-72).
        // A file has it on every line or on none (`set_colours`): until it
        // arrives, the code takes the line's colour.
        let paint = self
            .paint
            .get(at)
            .and_then(Option::as_deref)
            .filter(|_| t.syntax);
        // Changed words in reverse video, in the line's own colour: seen
        // without colour, in ascii, on light and dark backgrounds (NEX-47,
        // NEX-155).
        let changed_style = style.add_modifier(Modifier::REVERSED);
        let mut body: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        // Both lists are sorted and do not overlap: each is walked once per
        // line, not once per char (NEX-146).
        let (mut changes, mut colours) = (
            l.changed.iter().peekable(),
            paint.map(|p| p.iter().peekable()),
        );
        for (i, c) in (start..).zip(text[byte..].chars()) {
            if i >= end {
                break;
            }
            let w = width(c.encode_utf8(&mut [0; 4]));
            if used + w > max {
                break;
            }
            used += w;
            while changes.next_if(|r| r.end <= i).is_some() {}
            let want = if changes.peek().is_some_and(|r| r.contains(&i)) {
                changed_style
            } else {
                match colours.as_mut() {
                    None => style,
                    Some(p) => {
                        while p.next_if(|(_, b, _)| *b <= i).is_some() {}
                        p.peek()
                            .filter(|(a, _, _)| *a <= i)
                            .map_or(Style::new(), |(_, _, c)| t.syntax_colour(*c))
                    }
                }
            };
            match body.last_mut() {
                Some(last) if last.style == want => last.content.to_mut().push(c),
                _ => body.push(Span::styled(c.to_string(), want)),
            }
        }
        if cut {
            body.push(Span::styled(t.icons.ellipsis, t.dim));
        }
        body
    }

    /// A thread's row (NEX-205): its fold mark, open or resolved, who
    /// started it and when, its first words, its replies and whether it is
    /// outdated. Resolved threads are dim; the chosen one is selected.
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
        let indent = " ".repeat(text_indent(num_w).saturating_sub(2));
        let cursor = if chosen { t.icons.cursor } else { " " };
        let fold = if open {
            t.icons.unfolded
        } else {
            t.icons.folded
        };
        let (state, state_style) = if th.is_resolved {
            (t.icons.ok, t.dim)
        } else {
            (t.icons.pending, t.warn)
        };
        let first = th.comments.first();
        let who = first
            .and_then(|c| c.author_login.as_deref())
            .map_or_else(|| "a deleted user".to_owned(), clean);
        let age = first.map_or(String::new(), |c| {
            format!(" · {}", ago(ctx.now_ms, c.created_at_ms))
        });
        // Unfolded, the text shows below: the row does not repeat it.
        let words = match first {
            _ if open => String::new(),
            Some(c) if c.minimized == Some(true) => "hidden by GitHub".to_owned(),
            // The first line with words: a code fence (a suggestion) says
            // nothing on its own.
            Some(c) => c
                .body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("```"))
                .map_or_else(String::new, clean),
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
        let lead = format!("{indent}{cursor}{fold} ");
        let head = if open {
            format!("{who}{age}")
        } else {
            format!("{who}{age}: ")
        };
        let room =
            cols.saturating_sub(width(&lead) + width(state) + 1 + width(&head) + width(&tail));
        let words = fit(&words, room, t.icons.ellipsis).trim_end().to_owned();
        let rest_style = if th.is_resolved { t.dim } else { Style::new() };
        let row = Line::from(vec![
            Span::styled(lead, t.key),
            Span::styled(format!("{state} "), state_style),
            Span::styled(head, rest_style.add_modifier(Modifier::BOLD)),
            Span::styled(words, rest_style),
            Span::styled(tail, t.dim),
        ]);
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
            comment(c)
                .and_then(|c| c.author_login.as_deref())
                .map_or_else(|| "a deleted user".to_owned(), clean)
        };
        let age =
            |c: &usize| comment(c).map_or(String::new(), |c| ago(ctx.now_ms, c.created_at_ms));
        match line {
            TextLine::Author(c) => Line::styled(
                format!("{indent}{} · {}", who(c), age(c)),
                Style::new().add_modifier(Modifier::BOLD),
            ),
            TextLine::Body(text) => Line::raw(format!("{indent}  {text}")),
            TextLine::Hidden(c) => Line::styled(
                format!("{indent}{} · {}: hidden by GitHub", who(c), age(c)),
                t.dim,
            ),
            TextLine::Cut(text) => Line::styled(format!("{indent}{text}"), t.warn),
        }
    }

    /// File `i`'s header: its path (a rename as old › new), its counts,
    /// threads, marks and place, "file 3/8" (NEX-156). The path is cut in
    /// the middle so the rest always shows.
    fn file_line(&self, i: usize, ctx: &Ctx<'_>, cols: usize) -> Line<'static> {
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
        let mut tail = format!("  +{} -{}", f.additions, f.deletions);
        match self.file_threads.get(i) {
            Some(0) | None => {}
            Some(1) => tail.push_str(" · 1 thread"),
            Some(n) => tail.push_str(&format!(" · {n} threads")),
        }
        if self.diff.as_ref().is_some_and(|d| d.generated[i]) {
            tail.push_str(" · generated");
        }
        match self.file_viewed.get(i).copied().flatten() {
            Some(Viewed::Viewed) => tail.push_str(" · viewed"),
            Some(Viewed::Changed) => tail.push_str(" · changed since viewed"),
            Some(Viewed::Unviewed) | None => {}
        }
        tail.push_str(&format!(" · file {}/{} ", i + 1, self.files().len()));
        let lead = format!("{} {} ", t.icons.rule, f.status.letter());
        // Two rule cells stay at the end.
        let room = cols.saturating_sub(width(&lead) + width(&tail) + 2);
        let name = fit_middle(&name, room.max(8), t.icons.ellipsis);
        let head = format!("{lead}{name}{tail}");
        let fill = cols.saturating_sub(width(&head));
        Line::styled(format!("{head}{}", t.icons.rule.repeat(fill)), t.title)
    }

    /// The rows from `top`. When the first row is inside a file, that
    /// file's header takes the first line, so the file in view is always
    /// named (NEX-156).
    fn render_rows(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let Some(d) = self.diff.as_ref() else {
            return;
        };
        if d.files().is_empty() {
            frame.render_widget(Line::styled("   No changed files.", ctx.theme.dim), area);
            return;
        }
        // Line numbers as wide as the largest in the diff.
        let num_w = d.number_width;
        let cols = usize::from(area.width);
        self.cols.set(cols);
        let shown = self.shown();
        let mut lines: Vec<Line> = Vec::new();
        for (n, item) in shown
            .items
            .iter()
            .skip(self.top.get())
            .take(usize::from(area.height))
            .enumerate()
        {
            lines.push(match *item {
                Item::Row(r) => self.row_line(r, &d.rows[r], ctx, num_w, cols, &shown.starts),
                Item::Thread(k) => {
                    let chosen = self.chosen.as_deref() == Some(self.list[k].node_id.as_str());
                    if chosen {
                        ctx.select_row(area, n);
                    }
                    self.thread_row(k, shown.texts.contains_key(&k), chosen, ctx, num_w, cols)
                }
                Item::Text(k, j) => shown
                    .texts
                    .get(&k)
                    .and_then(|t| t.get(j))
                    .map_or_else(Line::default, |l| self.text_row(k, l, ctx, num_w)),
                Item::Wrap(r, k) => match &d.rows[r] {
                    Row::Line(l) => self.line_row(r, l, k, ctx, num_w, cols, &shown.starts),
                    _ => Line::default(),
                },
                Item::Pair(old, new, k) => {
                    self.pair_row(old, new, k, ctx, num_w, cols, &shown.starts)
                }
            });
        }
        drop(shown);
        if !matches!(self.row(self.top.get()), Some(Row::File(_)))
            && let (Some(first), Some(i)) = (lines.first_mut(), self.file_at(self.top.get()))
        {
            *first = self.file_line(i, ctx, cols);
        }
        frame.render_widget(Paragraph::new(lines), area);
    }

    /// The file tree (NEX-156): folders first, then files, each with its
    /// line counts and threads; a file shows its Viewed mark (unknown
    /// when not read). The file in view is selected and kept on screen.
    fn render_tree(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let Some(d) = self.diff.as_ref() else {
            return;
        };
        let height = usize::from(area.height);
        let cols = usize::from(area.width);
        let here = self
            .file_at(self.top.get())
            .and_then(|i| self.tree_rows.get(i).copied());
        let start = here
            .map_or(0, |h| h.saturating_sub(height / 2))
            .min(d.tree.len().saturating_sub(height));
        let lines: Vec<Line> = d
            .tree
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(k, row)| {
                let indent = "  ".repeat(row.depth);
                let (left, adds, dels, style) = match &row.node {
                    TreeNode::Folder {
                        name,
                        additions,
                        deletions,
                        ..
                    } => (
                        format!(" {indent}{}/", clean(name)),
                        *additions,
                        *deletions,
                        t.title,
                    ),
                    TreeNode::File { index, name } => {
                        let mark = match self.file_viewed.get(*index).copied().flatten() {
                            Some(Viewed::Viewed) => t.icons.viewed,
                            Some(Viewed::Changed) => t.icons.changed,
                            Some(Viewed::Unviewed) => " ",
                            None => t.icons.unknown,
                        };
                        let style = if d.generated.get(*index).copied().unwrap_or(false) {
                            t.dim
                        } else {
                            Style::new()
                        };
                        let f = &d.files()[*index];
                        (
                            format!(" {indent}{mark} {}", clean(name)),
                            f.additions,
                            f.deletions,
                            style,
                        )
                    }
                };
                let threads = self.tree_threads.get(k).copied().unwrap_or(0);
                let mut right = vec![
                    Span::styled(format!(" +{adds}"), t.added),
                    Span::styled(format!(" -{dels}"), t.removed),
                ];
                if threads > 0 {
                    right.push(Span::styled(
                        format!(" {}{threads}", t.icons.pending),
                        t.warn,
                    ));
                }
                right.push(Span::raw(" "));
                let used: usize = right.iter().map(|s| width(&s.content)).sum();
                let mut spans = vec![Span::styled(
                    fit(&left, cols.saturating_sub(used), t.icons.ellipsis),
                    style,
                )];
                spans.extend(right);
                let line = Line::from(spans);
                if Some(k) == here {
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), area);
        if let Some(h) = here.filter(|h| *h >= start) {
            ctx.select_row(area, h - start);
        }
    }

    fn render_picker(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, p: &Filter) {
        const ROWS: usize = 15;
        // Only rows near the chosen one can show: the rest stay empty
        // (NEX-146; 3,000 files).
        let near = p.chosen().saturating_sub(ROWS)..p.chosen() + ROWS;
        let lines = self
            .picked(p.query())
            .into_iter()
            .enumerate()
            .map(|(n, i)| {
                if !near.contains(&n) {
                    return (Line::default(), Some(n));
                }
                let f = &self.files()[i];
                let line = Line::raw(format!(
                    " {} {}  +{} -{}",
                    f.status.letter(),
                    clean(&f.path),
                    f.additions,
                    f.deletions
                ));
                (line, Some(n))
            })
            .collect();
        let look = Look {
            title: "files · type to filter · enter jumps · esc closes",
            prefix: " f ",
            max_width: 80,
            max_rows: ROWS,
            empty: " No file matches.",
        };
        p.render(frame, area, ctx.theme, &look, lines);
    }
}

/// Syntax colour runs of `raw` moved onto the chars of `text`, the line as
/// shown (a tab shows as four chars). `None` if `text` is not `raw`
/// cleaned: then the colours would land on the wrong chars.
fn paint_of(raw: &str, text: &str, runs: &[Run]) -> Option<Vec<(usize, usize, u8)>> {
    // Most lines: no tab and no dropped char, so each char stays in place.
    let from: Vec<usize> = if !raw.contains('\t') && raw.chars().count() == text.chars().count() {
        (0..raw.chars().count()).collect()
    } else {
        let (shown, from) = clean_code_from(raw);
        if shown != text {
            return None;
        }
        from
    };
    let mut out: Vec<(usize, usize, u8)> = Vec::new();
    // Runs come in order and `from` only grows: one walk (NEX-146).
    let mut runs = runs.iter().peekable();
    for (k, i) in from.into_iter().enumerate() {
        while runs.next_if(|r| r.end as usize <= i).is_some() {}
        let Some(run) = runs.peek().filter(|r| r.start as usize <= i) else {
            continue;
        };
        match out.last_mut() {
            Some(last) if last.1 == k && last.2 == run.colour => last.1 = k + 1,
            _ => out.push((k, k + 1, run.colour)),
        }
    }
    Some(out)
}

/// The column where code starts: the thread mark, two line numbers and
/// the sign (`row_line`).
fn text_indent(num_w: usize) -> usize {
    1 + 2 * num_w + 2 + 2
}

/// A line's sign, its colour, and its numbers' colour. A changed line is
/// marked outside its code: its numbers and sign take the line's colour,
/// so syntax colour never hides it (NEX-155).
fn line_style(kind: LineKind, t: &crate::theme::Theme) -> (&'static str, Style, Style) {
    match kind {
        LineKind::Added => ("+", t.added, t.added),
        LineKind::Removed => ("-", t.removed, t.removed),
        LineKind::Context => (" ", Style::new(), t.dim),
        LineKind::NoNewline => (" ", t.dim, t.dim),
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
    /// byte, and a line that fits at two cells per char takes one row.
    Rows(usize),
    /// Measured char by char: where each row starts (char, byte). One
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
        // A char takes two cells at most after `clean` (NEX-67).
        if text.chars().take(room / 2 + 1).count() <= room / 2 {
            return Self::Rows(1);
        }
        Self::Measured(starts(text, room))
    }
}

/// The char where each row of `text` starts when wrapped to `room` cells:
/// 0, then the char after each cut, at most `WRAP_ROWS` + 1 of them (the
/// last one says there is more). A char wider than `room` still takes a
/// row of its own, so every row moves on. Only the rows it may show are
/// measured (NEX-146).
fn starts(text: &str, room: usize) -> Vec<(usize, usize)> {
    let mut at = vec![(0, 0)];
    if room == 0 {
        return at;
    }
    let mut used = 0;
    let mut buf = [0; 4];
    for (i, (b, c)) in text.char_indices().enumerate() {
        let w = width(c.encode_utf8(&mut buf));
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

/// An unfolded thread's lines (NEX-205): for each comment who wrote it,
/// then its text wrapped to `room`, cleaned. A comment GitHub hid says so,
/// without its text. When ngt read fewer comments than the thread has, the
/// last line says how many.
fn thread_text(th: &ThreadRecord, room: usize) -> Vec<TextLine> {
    let room = room.max(10);
    let mut out = Vec::new();
    for (c, comment) in th.comments.iter().enumerate() {
        if comment.minimized == Some(true) {
            out.push(TextLine::Hidden(c));
            continue;
        }
        out.push(TextLine::Author(c));
        for line in comment.body.trim_end().lines() {
            let line = clean(line);
            if line.trim().is_empty() {
                out.push(TextLine::Body(String::new()));
                continue;
            }
            out.extend(wrap(&line, room).into_iter().map(TextLine::Body));
        }
    }
    let read = th.comments.len() as u64;
    if th.comments_total > read {
        out.push(TextLine::Cut(format!(
            "showing {read} of {} comments",
            th.comments_total
        )));
    }
    out
}

impl Component for DiffView {
    fn name(&self) -> &'static str {
        NAME
    }

    /// Colour still queued for this diff waits for nobody (NEX-169).
    fn on_leave(&self) -> Option<Command> {
        Some(Command::DiffLeft(self.id().clone()))
    }

    /// Requests that got no answer may have been dropped while the view
    /// was hidden (the session drops the colours of a PR the user left,
    /// NEX-149): ask for them again at the next frame.
    fn came_back(&mut self) {
        let coloured = &self.coloured;
        self.asked.retain(|p| coloured.contains(p));
        self.ahead.retain(|p| coloured.contains(p));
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
            reading: self.error.is_none() && (!self.current || at_ms.is_none()),
            connecting: false,
            failed: self.error.as_ref().map(|_| "update failed"),
            stale_after_ms: i64::MAX,
            ended_ms: None,
            no_age: None,
        }
        .line(ctx)
    }

    fn typing(&self) -> bool {
        self.picker.is_some()
    }

    fn crumb(&self) -> Option<String> {
        Some("diff".into())
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn shows_its_ref(&self) -> bool {
        true
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::OpenDiff(self.id().clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            HUNK => !self.shown().hunks.is_empty(),
            FILE | PICK | TREE => !self.files().is_empty(),
            UNVIEWED => self.viewed_known(),
            FOLD => self.has_generated(),
            THREAD | UNFOLD => self.shown().threads > 0,
            OPEN_THREAD => self.shown().open > 0,
            // A wrapped line shows whole: nothing to scroll (NEX-177).
            SIDEWAYS => !self.wrap,
            _ => true,
        }
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        self.said = None;
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        match self.picker.as_mut() {
            Some(p) => {
                p.paste(text);
                Action::Consumed
            }
            None => Action::None,
        }
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        let page = self.page.get().max(1);
        let half = (page / 2).max(1);
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match (index, key.code) {
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => {
                self.top.set(self.top.get().saturating_sub(1))
            }
            (SCROLL, _) => self.top.set((self.top.get() + 1).min(self.max_top())),
            (HUNK, KeyCode::Char('[')) => self.jump_hunk(false),
            (HUNK, _) => self.jump_hunk(true),
            (FILE, KeyCode::Char('{')) => self.jump_file(false),
            (FILE, _) => self.jump_file(true),
            (PICK, _) => {
                self.picker = Some(Filter::default());
            }
            (TREE, _) => self.tree = !self.tree,
            (UNVIEWED, _) => self.next_unviewed(),
            (FOLD, _) => self.toggle_generated(),
            (PAGE, KeyCode::PageUp) => self.top.set(self.top.get().saturating_sub(page)),
            (PAGE, KeyCode::Char('u')) if ctrl => self.top.set(self.top.get().saturating_sub(half)),
            (PAGE, KeyCode::Char('d')) if ctrl => {
                self.top.set((self.top.get() + half).min(self.max_top()))
            }
            (PAGE, _) => self.top.set((self.top.get() + page).min(self.max_top())),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top.set(0),
            (ENDS, _) => {
                let rows = self.shown().items.len();
                self.top.set(rows.saturating_sub(page).min(self.max_top()));
            }
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (SYNC, _) => return Action::Send(Command::OpenDiff(self.id().clone())),
            (THREAD, KeyCode::Char('p')) => self.jump_thread(false, false),
            (THREAD, _) => self.jump_thread(true, false),
            (OPEN_THREAD, KeyCode::Char('N')) => self.jump_thread(false, true),
            (OPEN_THREAD, _) => self.jump_thread(true, true),
            (UNFOLD, _) => self.toggle_thread(),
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
                self.mode = match self.mode {
                    Mode::Auto => Mode::Unified,
                    Mode::Unified => Mode::Split,
                    Mode::Split => Mode::Auto,
                };
                self.reshow();
                self.note(match self.mode {
                    Mode::Auto => "split from 160 columns, else unified",
                    Mode::Unified => "unified",
                    Mode::Split => "split",
                });
            }
            // Line comments belong in the browser (founder, 2026-09-25).
            (BROWSE, _) => {
                return Action::Send(Command::Browse(Page::Pr {
                    repo: self.pr.pr_ref.full_name.clone(),
                    number: self.pr.pr_ref.number,
                    files: true,
                }));
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Diff { id, diff, current } if id == self.id() => {
                self.set_diff(Arc::clone(diff), *current);
            }
            Update::DiffFailed { id, message } if id == self.id() => {
                self.error = Some(message.clone());
            }
            // The PR's detail, read after the diff opened, or fresher:
            // its threads show at their lines (NEX-158, NEX-205). A thread
            // keeps its fold, by its ID.
            Update::Pr(view) if view.summary.id == *self.id() => {
                let Some(detail) = &view.detail else { return };
                if detail.threads != self.list {
                    self.list.clone_from(&detail.threads);
                    if let Some(diff) = self.diff.clone() {
                        self.mark_rows(&diff);
                    }
                }
            }
            Update::Colours {
                id,
                head_oid,
                files,
            } if id == self.id()
                && self
                    .diff
                    .as_ref()
                    .is_some_and(|d| d.diff.head_oid == *head_oid) =>
            {
                for (path, lines) in files {
                    self.set_colours(path, lines);
                }
            }
            Update::ColoursFailed { id, message } if id == self.id() => {
                self.colour_error = Some(message.clone());
            }
            // The account's choice to wrap or cut long lines (NEX-177).
            Update::Prefs(prefs) if self.wrap == prefs.diff_no_wrap => {
                self.wrap = !prefs.diff_no_wrap;
                self.left = 0;
                self.reshow();
            }
            Update::Viewed { id, viewed } if id == self.id() => {
                self.viewed = Some(Arc::clone(viewed));
                self.viewed_error = None;
                self.map_viewed();
            }
            Update::ViewedFailed { id, message } if id == self.id() => {
                self.viewed_error = Some(message.clone());
            }
            _ => {}
        }
    }

    /// The files in view and on the next page, in the user lane; the next
    /// files after them, read ahead in the background lane (NEX-156). A
    /// folded file shows no lines and is not asked for.
    fn wants_colour(&mut self) -> Option<Command> {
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
        // The tree beside the diff when there is room; else in its place.
        let diff_area = match (self.tree, body.width >= TREE_BESIDE) {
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
                frame.render_widget(Paragraph::new(bar).style(ctx.theme.dim), gap);
                Some(rest)
            }
        };
        if let Some(area) = diff_area {
            self.render_rows(frame, area, ctx);
        }
        // After the rows: they set the width the header's layout is for.
        frame.render_widget(self.header_line(ctx), head);
        if let Some(p) = &self.picker {
            self.render_picker(frame, body, ctx, p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::diff::{FileStatus, PrDiff};
    use ngt_proto::{Host, PrRef, PrState};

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
            author_is_bot: false,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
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
        let mut v = DiffView::new(pr(), &[]);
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
        let mut v = DiffView::new(pr(), &[]);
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

    /// The first line names the file in view, with its place, once its
    /// header has scrolled away (NEX-156).
    #[test]
    fn the_file_in_view_keeps_its_header() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let theme = crate::theme::Theme::new(ngt_core::config::IconSet::Unicode, false);
        let screen = |v: &DiffView| {
            let mut term = Terminal::new(TestBackend::new(60, 5)).unwrap();
            let links = crate::components::Links::default();
            let selection = Cell::new(None);
            let ctx = Ctx {
                theme: &theme,
                now_ms: 0,
                account: None,
                narrow: false,
                links: &links,
                selection: &selection,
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
            rows[1].starts_with("─ M b.rs  +1 -1 · file 2/3 ──"),
            "{rows:?}"
        );
        assert!(rows[2].contains("+ q"), "{rows:?}");
    }

    #[test]
    fn the_picker_filters_and_jumps() {
        let mut v = view();
        press(&mut v, KeyCode::Char('f'));
        for c in "c.r".chars() {
            press(&mut v, KeyCode::Char(c));
        }
        press(&mut v, KeyCode::Enter);
        assert!(v.picker.is_none());
        assert_eq!(v.top.get(), 9);
    }

    /// NEX-146: the picker builds only the rows near the chosen one. Far
    /// down a long list, every row it shows has its file, and Enter opens
    /// the chosen one.
    #[test]
    fn the_picker_shows_every_row_far_down_the_list() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;
        let mut v = DiffView::new(pr(), &[]);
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
        let theme = crate::theme::Theme::new(ngt_core::config::IconSet::Unicode, false);
        let links = crate::components::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            selection: &selection,
        };
        let mut term = Terminal::new(TestBackend::new(80, 30)).unwrap();
        term.draw(|f| v.render(f, f.area(), &ctx)).unwrap();
        let screen = term.backend().to_string();
        // 15 rows: the chosen one last.
        for i in 16..=30 {
            assert!(screen.contains(&format!("f{i}.rs")), "f{i}.rs:\n{screen}");
        }
        press(&mut v, KeyCode::Enter);
        assert_eq!(v.file_at(v.top.get()), Some(30));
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
            let mut v = DiffView::new(pr(), threads);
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
    fn thread_on(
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
                .map(|(i, t)| ngt_core::cache::CommentRecord {
                    db_id: i as u64,
                    author_login: Some("lena".into()),
                    author_is_bot: false,
                    body: (*t).into(),
                    created_at_ms: 0,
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
        let mut v = DiffView::new(pr(), threads);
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
        let theme = crate::theme::Theme::new(ngt_core::config::IconSet::Unicode, false);
        let links = super::super::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            theme: &theme,
            now_ms: 0,
            account: None,
            narrow: false,
            links: &links,
            selection: &selection,
        };
        let row = v.thread_row(0, false, false, &ctx, 1, 80);
        let text: String = row.spans.iter().map(|s| s.content.as_ref()).collect();
        assert!(text.contains(": let z = 1;"), "{text}");
    }

    /// NEX-205: a folded generated file's threads show under its fold, so
    /// folding never hides a thread.
    #[test]
    fn a_folded_file_keeps_its_threads_in_view() {
        let mut v = DiffView::new(
            pr(),
            &[thread_on("T", "Cargo.lock", Some(1), false, &["Pin it."])],
        );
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
        assert_eq!(
            (v.top.get() + 2, v.chosen.as_deref()),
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
        let text: Vec<TextLine> = v.shown().texts[&0].clone();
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
        let mut v = DiffView::new(pr(), &[]);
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
        let mut prefs = ngt_core::prefs::Prefs::default();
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
            let mut v = DiffView::new(pr(), &[]);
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
            let d = v.diff.as_ref().unwrap();
            let Row::Line(l) = &d.rows[2] else {
                panic!("the line")
            };
            let theme = crate::theme::Theme::new(ngt_core::config::IconSet::Unicode, false);
            let links = super::super::Links::default();
            let selection = Cell::new(None);
            let ctx = Ctx {
                theme: &theme,
                now_ms: 0,
                account: None,
                narrow: false,
                links: &links,
                selection: &selection,
            };
            let text = |piece| {
                let row = v.line_row(2, l, piece, &ctx, 1, 60, &shown.starts);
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
        let mut v = DiffView::new(pr(), &[]);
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
        let mut v = DiffView::new(pr(), &[]);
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
            Some(vec![Run {
                start: 0,
                end: 1,
                colour: 3,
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
        let mut v = DiffView::new(pr(), &[]);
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

    /// NEX-156: generated files are folded; `z` shows them and keeps the
    /// row on top, or the header of a file that folds away.
    #[test]
    fn z_shows_and_folds_generated_files() {
        let mut v = DiffView::new(pr(), &[]);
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
        let mut v = DiffView::new(pr(), &[]);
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
        let mut v = DiffView::new(pr(), &[]);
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
        let mut v = DiffView::new(pr(), &[thread("src/a/x.rs"), thread("src/b.rs")]);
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
}
