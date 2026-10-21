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

use std::cell::Cell;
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
use super::text::{clean, clean_code_from, fit, fit_middle, visible, width};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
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
        keys: &[Key::char('n')],
        hint: "n",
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

/// Where review threads sit: path, side (`LEFT`/`RIGHT`) and line.
type ThreadMarks = Vec<(String, bool, u64)>;

pub const NAME: &str = "Diff";

fn marks(threads: &[ThreadRecord]) -> ThreadMarks {
    threads
        .iter()
        .filter_map(|t| {
            let right = t.diff_side.as_deref() != Some("LEFT");
            t.line.map(|l| (t.path.clone(), right, l))
        })
        .collect()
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
    marks: ThreadMarks,
    /// Generated files show their lines (`z`, NEX-156).
    open_generated: bool,
    /// The place, in the shown rows, of the first row on screen.
    top: usize,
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
        let marks = marks(threads);
        Self {
            pr,
            diff: None,
            current: false,
            error: None,
            threads: HashSet::new(),
            file_threads: Vec::new(),
            tree_threads: Vec::new(),
            tree_rows: Vec::new(),
            paint: Vec::new(),
            marks,
            open_generated: false,
            top: 0,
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
        }
        let header = self.layout().files.get(i).copied().unwrap_or(0);
        match row.and_then(|r| self.layout().rows.binary_search(&r).ok()) {
            Some(at) => self.top = at.saturating_sub(2).max(header),
            None => {
                self.top = header;
                self.note("the thread's line is not in this diff (outdated)");
            }
        }
        self.top = self.top.min(self.max_top());
    }

    fn id(&self) -> &PrId {
        &self.pr.id
    }

    /// Take a new diff: its rows are built (NEX-109); only the thread marks
    /// are found here, in the files that have threads. The view keeps its
    /// place: the same file, as near the same row as the new diff allows.
    fn set_diff(&mut self, diff: Arc<DiffRows>, current: bool) {
        let keep = self.file_at(self.top).map(|i| self.files()[i].path.clone());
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
        self.current = current;
        self.error = None;
        self.map_viewed();
        // New rows have no colour yet: ask again as files come into view.
        self.asked.clear();
        self.ahead.clear();
        self.coloured.clear();
        self.colour_error = None;
        let at = keep.and_then(|p| self.files().iter().position(|f| f.path == p));
        self.top = at
            .and_then(|i| self.layout().files.get(i).copied())
            .unwrap_or(0)
            .min(self.max_top());
        self.go_to_goal();
    }

    /// The rows of `diff` with a review thread on their line, and the
    /// count per file and per tree row.
    fn mark_rows(&mut self, diff: &DiffRows) {
        self.threads.clear();
        self.file_threads = vec![0; diff.file_rows.len()];
        for (i, f) in diff.files().iter().enumerate() {
            let marks: Vec<(bool, u64)> = self
                .marks
                .iter()
                .filter(|(p, _, _)| *p == f.path)
                .map(|(_, right, line)| (*right, *line))
                .collect();
            if marks.is_empty() {
                continue;
            }
            let start = diff.file_rows[i];
            let end = diff
                .file_rows
                .get(i + 1)
                .copied()
                .unwrap_or(diff.rows.len());
            for (at, row) in diff.rows[start..end].iter().enumerate() {
                let Row::Line(l) = row else { continue };
                let on = |right: bool, n: Option<u32>| {
                    n.is_some_and(|n| marks.contains(&(right, u64::from(n))))
                };
                if on(true, l.new) || on(false, l.old) {
                    self.threads.insert(start + at);
                    self.file_threads[i] += 1;
                }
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

    /// The row at place `at` of the shown rows.
    fn row(&self, at: usize) -> Option<&Row> {
        let d = self.diff.as_ref()?;
        self.layout().rows.get(at).map(|&r| &d.rows[r])
    }

    /// The file whose rows include place `at`.
    fn file_at(&self, at: usize) -> Option<usize> {
        match self.layout().files.binary_search(&at) {
            Ok(i) => Some(i),
            Err(0) => None,
            Err(i) => Some(i - 1),
        }
    }

    fn max_top(&self) -> usize {
        self.layout().rows.len().saturating_sub(1)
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
            self.layout().files.iter().copied().find(|&f| f > self.top)
        } else {
            self.file_at(self.top)
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| self.layout().files.get(i).copied())
        };
        match target {
            Some(at) => self.top = at,
            None if forward => self.note("this is the last file"),
            None => self.note("this is the first file"),
        }
    }

    /// `]` and `[` (NEX-156): the next or the previous hunk shows on the
    /// second line, under the file's header. The first line is the
    /// header, so a hunk shows from the place before it.
    fn jump_hunk(&mut self, forward: bool) {
        let hunks = &self.layout().hunks;
        let target = if forward {
            hunks.iter().copied().find(|&h| h > self.top + 1)
        } else {
            hunks.iter().rev().copied().find(|&h| h <= self.top)
        };
        match target {
            Some(h) => self.top = h.saturating_sub(1),
            None if forward => self.note("this is the last hunk"),
            None => self.note("this is the first hunk"),
        }
    }

    /// Ctrl-n and Ctrl-p (NEX-161): the next or the previous line with a
    /// review thread shows on the third row, as after Enter on a thread.
    fn jump_thread(&mut self, forward: bool) {
        let here = self.top + 2;
        let rows = &self.layout().rows;
        let marked = |p: &usize| self.threads.contains(&rows[*p]);
        let target = if forward {
            (here + 1..rows.len()).find(marked)
        } else {
            (0..here.min(rows.len())).rev().find(marked)
        };
        match target {
            Some(p) => self.top = p.saturating_sub(2).min(self.max_top()),
            None if forward => self.note("no thread below"),
            None => self.note("no thread above"),
        }
    }

    /// `n` (NEX-156): the next file not marked viewed on GitHub, or
    /// changed since; after the last file, from the first.
    fn next_unviewed(&mut self) {
        let n = self.file_viewed.len();
        let start = self.file_at(self.top).map_or(0, |i| i + 1);
        let found = (0..n).map(|k| (start + k) % n).find(|&i| {
            matches!(
                self.file_viewed[i],
                Some(Viewed::Unviewed | Viewed::Changed)
            )
        });
        match found.and_then(|i| self.layout().files.get(i).copied()) {
            Some(at) => self.top = at,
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
        let row = self.layout().rows.get(self.top).copied();
        let file = self.file_at(self.top);
        self.open_generated = !self.open_generated;
        let kept = row.and_then(|r| self.layout().rows.binary_search(&r).ok());
        self.top = kept
            .or_else(|| file.and_then(|i| self.layout().files.get(i).copied()))
            .unwrap_or(0)
            .min(self.max_top());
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
                    .and_then(|i| self.layout().files.get(i).copied())
                {
                    self.top = at;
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
            Row::Line(LineRow {
                kind,
                old,
                new,
                text,
                changed,
                ..
            }) => {
                let num = |n: &Option<u32>| n.map_or(String::new(), |n| n.to_string());
                let (mark, style) = match kind {
                    LineKind::Added => ("+", t.added),
                    LineKind::Removed => ("-", t.removed),
                    LineKind::Context => (" ", Style::new()),
                    LineKind::NoNewline => (" ", t.dim),
                };
                // A line wider than the screen says so; h/l scroll it
                // (NEX-55).
                let prefix = 1 + 2 * num_w + 2 + 2;
                let room = cols.saturating_sub(prefix);
                // Only the part the screen needs is measured (NEX-146).
                let cut = room > 0 && width(visible(text, self.left, room)) > room;
                let max = if cut { room - 1 } else { usize::MAX };
                let gutter = if self.threads.contains(&at) {
                    Span::styled(t.icons.pending, t.warn)
                } else {
                    Span::raw(" ")
                };
                // A changed line is marked outside its code: its numbers and
                // sign take the line's colour, so syntax colour never hides
                // it (NEX-155).
                let numbers = match kind {
                    LineKind::Added | LineKind::Removed => style,
                    LineKind::Context | LineKind::NoNewline => t.dim,
                };
                let mut spans = vec![
                    gutter,
                    Span::styled(
                        format!("{:>num_w$} {:>num_w$} ", num(old), num(new)),
                        numbers,
                    ),
                    Span::styled(format!("{mark} "), style),
                ];
                // Syntax colour replaces the line's colour in the code
                // (NEX-72). A file has it on every line or on none
                // (`set_colours`): until it arrives, the code takes the
                // line's colour.
                let paint = self
                    .paint
                    .get(at)
                    .and_then(Option::as_deref)
                    .filter(|_| t.syntax);
                // Changed words in reverse video, in the line's own colour:
                // seen without colour, in ascii, on light and dark
                // backgrounds (NEX-47, NEX-155).
                let changed_style = style.add_modifier(Modifier::REVERSED);
                let mut body: Vec<Span<'static>> = Vec::new();
                let mut used = 0;
                // Both lists are sorted and do not overlap: each is walked
                // once per line, not once per char (NEX-146).
                let (mut changes, mut colours) = (
                    changed.iter().peekable(),
                    paint.map(|p| p.iter().peekable()),
                );
                for (i, c) in text.chars().enumerate().skip(self.left) {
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
                spans.extend(body);
                if cut {
                    spans.push(Span::styled(t.icons.ellipsis, t.dim));
                }
                Line::from(spans)
            }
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
        let mut lines: Vec<Line> = self
            .layout()
            .rows
            .iter()
            .skip(self.top)
            .take(usize::from(area.height))
            .map(|&r| self.row_line(r, &d.rows[r], ctx, num_w, cols))
            .collect();
        if !matches!(self.row(self.top), Some(Row::File(_)))
            && let (Some(first), Some(i)) = (lines.first_mut(), self.file_at(self.top))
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
            .file_at(self.top)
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
            HUNK => !self.layout().hunks.is_empty(),
            FILE | PICK | TREE => !self.files().is_empty(),
            UNVIEWED => self.viewed_known(),
            FOLD => self.has_generated(),
            THREAD => !self.threads.is_empty(),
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
            (SCROLL, KeyCode::Char('k') | KeyCode::Up) => self.top = self.top.saturating_sub(1),
            (SCROLL, _) => self.top = (self.top + 1).min(self.max_top()),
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
            (PAGE, KeyCode::PageUp) => self.top = self.top.saturating_sub(page),
            (PAGE, KeyCode::Char('u')) if ctrl => self.top = self.top.saturating_sub(half),
            (PAGE, KeyCode::Char('d')) if ctrl => self.top = (self.top + half).min(self.max_top()),
            (PAGE, _) => self.top = (self.top + page).min(self.max_top()),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.top = 0,
            (ENDS, _) => {
                self.top = self
                    .layout()
                    .rows
                    .len()
                    .saturating_sub(page)
                    .min(self.max_top());
            }
            (SIDEWAYS, KeyCode::Char('h')) => self.left = self.left.saturating_sub(SIDE_STEP),
            (SIDEWAYS, KeyCode::Char('l')) => self.left += SIDE_STEP,
            (SIDEWAYS, _) => self.left = 0,
            (SYNC, _) => return Action::Send(Command::OpenDiff(self.id().clone())),
            (THREAD, KeyCode::Char('p')) => self.jump_thread(false),
            (THREAD, _) => self.jump_thread(true),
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
            // its threads mark their lines (NEX-158).
            Update::Pr(view) if view.summary.id == *self.id() => {
                let Some(detail) = &view.detail else { return };
                let marks = marks(&detail.threads);
                if marks != self.marks {
                    self.marks = marks;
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
        let first = self.file_at(self.top).unwrap_or(0);
        let last = self
            .file_at(self.top + 2 * self.page.get())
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
        frame.render_widget(self.header_line(ctx), head);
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
        assert_eq!(v.top, 5);
        press(&mut v, KeyCode::Char('}'));
        assert_eq!((v.top, said(&v)), (9, None));
        press(&mut v, KeyCode::Char('}'));
        assert_eq!((v.top, said(&v)), (9, Some("this is the last file")));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top, 5, "inside a file: to the file before");
        press(&mut v, KeyCode::Char('{'));
        assert_eq!(v.top, 0);
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('{'));
        assert_eq!((v.top, said(&v)), (1, Some("this is the first file")));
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
        assert_eq!(v.top, 5);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!(v.top, 9);
        press(&mut v, KeyCode::Char(']'));
        assert_eq!((v.top, said(&v)), (9, Some("this is the last hunk")));
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top, 5);
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top, 0);
        press(&mut v, KeyCode::Char('['));
        assert_eq!((v.top, said(&v)), (0, Some("this is the first hunk")));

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
        assert_eq!(v.top, 3, "hunk 2 shows under the header");
        assert!(matches!(v.row(v.top + 1), Some(Row::Hunk(_))));
        press(&mut v, KeyCode::Char('['));
        assert_eq!(v.top, 0);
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
        assert_eq!(v.top, 9);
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
        assert_eq!(v.file_at(v.top), Some(30));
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
            v.file_at(v.top)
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
    /// is unknown and `n` does nothing. With marks, `n` goes to the next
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
        press(&mut v, KeyCode::Char('n'));
        assert_eq!(v.top, 9, "changed since viewed counts as unviewed");
        press(&mut v, KeyCode::Char('n'));
        assert_eq!((v.top, said(&v)), (9, None), "the only one, again");
        v.update(&marks_for(
            &"a".repeat(40),
            &[("a.rs", Seen), ("c.rs", Seen)],
        ));
        press(&mut v, KeyCode::Char('n'));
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
        let row = v.layout().rows[v.top];
        press(&mut v, KeyCode::Char('z'));
        assert!(v.open_generated);
        assert_eq!(v.layout().rows[v.top], row, "the same row on top");
        press(&mut v, KeyCode::Char('{'));
        press(&mut v, KeyCode::Char('j'));
        press(&mut v, KeyCode::Char('z'));
        assert_eq!(v.top, 1, "a folded line: its file's header");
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
