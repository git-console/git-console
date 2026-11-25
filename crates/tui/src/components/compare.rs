//! Two versions of a PR compared (NEX-233, part 2): `c` on a version in
//! the tree picks the other one, and this view lists the files that
//! differ between their heads, with line counts and open threads.
//!
//! Files only a new base changed are counted in one folded row. After a
//! rebase (the merge bases differ) counts between the two heads would mix
//! the PR's work with the base's: never shown. Each file the PR changed
//! shows the size of the PR's own change instead (NEX-247): `+15 −4 (was
//! +12 −3)`, the newer version's change against its merge base, then the
//! older one's. When ngt counts the lines itself (a rewritten history, a
//! new base), the rows say "counting" until the session's background
//! steps arrive.
//!
//! Part 3: Enter on a file opens the line diff between the two versions
//! (`DiffView::versions`). After a rebase that view shows the PR's own
//! change at each version as a patch of patches (NEX-247). NEX-347: it
//! holds every file this view lists open (the PR's own files, and the
//! files that only moved with the new base while their group shows), in
//! this view's order, at the chosen file. Back puts the cursor on the
//! file the diff showed.

use std::collections::BTreeMap;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::cache::{PrSummary, ThreadRecord};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_core::xray::Stored;
use ngt_core::xray::compare::{
    Compare, How, Lines, NEW_HEAD_GONE_TEXT, OLD_HEAD_GONE_TEXT, PathThreads, Size, threads_by_path,
};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::rows::{Gone, Kind, Rows};
use super::status::{Fresh, Message, count as plural};
use super::text::{clean, fit, fit_middle, width, wrap_indented};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

pub const NAME: &str = "Versions compared";

const KEYS: &[Entry] = &[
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
        label: "unfold, or the line diff at the file",
        priority: 2,
        group: Group::Navigate,
        short: "open",
    },
    Entry {
        keys: &[
            Key::char('l'),
            Key::plain(KeyCode::Right),
            Key::char('h'),
            Key::plain(KeyCode::Left),
        ],
        hint: "l/h",
        label: "show/hide folded files",
        priority: 2,
        group: Group::Navigate,
        short: "fold",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 4,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
    // NEX-257: as every long view.
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::plain(KeyCode::PageUp),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    // NEX-349: the file under the cursor as a path of the repo, as `T` in
    // the x-ray and the diff.
    Entry {
        keys: &[Key::char('T')],
        hint: "T",
        label: "path: open PRs, merges, owners",
        priority: 2,
        group: Group::GoTo,
        short: "path",
    },
];

const MOVE: usize = 0;
const ENTER: usize = 1;
const FOLD: usize = 2;
const ENDS: usize = 3;
const READ: usize = 4;
const BROWSE: usize = 5;
const PAGE: usize = 7;
const PATH: usize = 8;

/// A folded group of files, after the PR's own (NEX-346).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fold {
    /// The same at both heads: they only moved with the new base (`=`).
    Moved,
    /// Only the new base changed them.
    Base,
}

/// One row of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A file the PR changed, by place in the compare's files.
    File(usize),
    /// A folded group.
    Fold(Fold),
    /// One file of a group, unfolded.
    In(Fold, usize),
}

/// A chosen row by what it shows: a read can bring files above it.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pick {
    Path(String),
    Fold(Fold),
}

/// Every row of the view is an item.
fn item(_: usize) -> Kind {
    Kind::Item
}

/// One side of the compare: a version's head and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Side {
    pub head: String,
    /// `v3`, `after v3`, or the commits it holds.
    pub label: String,
    /// Its place in the versions.
    pub version: usize,
}

/// The PR's threads as the opener has them: from its detail.
#[derive(Debug, Clone, Default)]
pub struct Threads {
    pub threads: Vec<ThreadRecord>,
    pub commits_of: BTreeMap<String, Option<String>>,
    /// The detail's read time; `None`: not read.
    pub at_ms: Option<i64>,
}

pub struct CompareView {
    pr: PrSummary,
    /// The older version and the newer one.
    a: Side,
    b: Side,
    threads: Vec<ThreadRecord>,
    thread_commits: BTreeMap<String, Option<String>>,
    detail_at_ms: Option<i64>,
    /// The tree's stored list and versions, to place threads.
    stored: Option<Arc<Stored>>,
    by_path: BTreeMap<String, PathThreads>,
    compare: Option<Arc<Compare>>,
    reading: bool,
    counting: bool,
    /// Files too slow to count in this run, by place.
    slow: std::collections::BTreeSet<usize>,
    /// Counting stopped at its budget with files left.
    budget_reached: bool,
    error: Option<String>,
    count_error: Option<String>,
    base_open: bool,
    moved_open: bool,
    rows: Vec<Row>,
    /// The chosen row and the scroll (NEX-441).
    list: Rows<Pick>,
    message: Option<Message>,
    /// The header's range when no versions name it: "since you looked"
    /// (NEX-261).
    range: Option<String>,
    /// The file the line diff showed when it left (NEX-347).
    left_at: super::diff::FileAt,
}

impl CompareView {
    /// `a` the older version, `b` the newer; the threads and versions
    /// from the tree that opened it.
    pub fn new(
        pr: PrSummary,
        a: Side,
        b: Side,
        threads: Threads,
        stored: Option<Arc<Stored>>,
    ) -> Self {
        let mut v = Self {
            pr,
            a,
            b,
            threads: threads.threads,
            thread_commits: threads.commits_of,
            detail_at_ms: threads.at_ms,
            stored,
            by_path: BTreeMap::new(),
            compare: None,
            reading: true,
            counting: false,
            slow: std::collections::BTreeSet::new(),
            budget_reached: false,
            error: None,
            count_error: None,
            base_open: false,
            moved_open: false,
            rows: Vec::new(),
            list: Rows::default(),
            message: None,
            range: None,
            left_at: super::diff::FileAt::default(),
        };
        v.place_threads();
        v
    }

    /// The change from the head of the diff I last opened to the PR's
    /// head now (NEX-261, `i` in `:next`): no versions read, so no thread
    /// places; the line diffs say `seen..now`.
    pub fn since_looked(pr: PrSummary, seen: String, now: String, ago: String) -> Self {
        let side = |head: String, label: &str, version| Side {
            head,
            label: label.to_owned(),
            version,
        };
        let mut v = Self::new(
            pr,
            side(seen, "seen", 0),
            side(now, "now", 1),
            Threads::default(),
            None,
        );
        v.range = Some(format!("since you looked {ago} ago"));
        v
    }

    /// What one push to the PR's branch changed (NEX-314, `i` in
    /// activity): from the head before it to the head after it, by their
    /// short oids. No versions read, so no thread places; the range names
    /// the push (`force-push 3138921..0f95a90`).
    /// `tail` follows the range: what it holds when `kind` cannot count
    /// it.
    pub fn pushed(pr: PrSummary, before: String, after: String, kind: &str, tail: &str) -> Self {
        let short = |o: &str| o.chars().take(7).collect::<String>();
        let (from, to) = (short(&before), short(&after));
        let side = |head: String, label: String, version| Side {
            head,
            label,
            version,
        };
        let mut v = Self::new(
            pr,
            side(before, from.clone(), 0),
            side(after, to.clone(), 1),
            Threads::default(),
            None,
        );
        v.range = Some(format!("{kind} {from}..{to}{tail}"));
        v
    }

    fn take_detail(&mut self, d: &ngt_core::cache::PrDetailView) {
        self.threads = d.threads.clone();
        self.thread_commits = d.thread_commits.clone();
        self.detail_at_ms = Some(d.fetched_at_ms);
    }

    /// The open threads on each path, and those written between the two
    /// versions.
    fn place_threads(&mut self) {
        let placed = self.stored.as_ref().and_then(|s| {
            let versions = s.versions.as_ref()?;
            let list = s.commits.as_ref()?;
            Some(threads_by_path(
                &self.threads,
                &self.thread_commits,
                versions,
                list,
                self.a.version,
                self.b.version,
            ))
        });
        self.by_path = placed.unwrap_or_else(|| {
            // No versions to place them: only the open count is known.
            let mut out: BTreeMap<String, PathThreads> = BTreeMap::new();
            for t in self.threads.iter().filter(|t| ngt_core::xray::is_open(t)) {
                out.entry(t.path.clone()).or_default().open += 1;
            }
            out
        });
    }

    fn lay_out(&mut self) {
        let mut rows = Vec::new();
        if let Some(c) = &self.compare {
            // The author's own changes first; then what only moved with
            // the new base, then what only the base changed (NEX-346).
            rows.extend(c.pr_files().map(Row::File));
            let groups: [(Fold, Vec<usize>, bool); 2] = [
                (Fold::Moved, c.moved_files().collect(), self.moved_open),
                (Fold::Base, c.base_files().collect(), self.base_open),
            ];
            for (fold, files, open) in groups {
                if !files.is_empty() {
                    rows.push(Row::Fold(fold));
                    if open {
                        rows.extend(files.into_iter().map(|i| Row::In(fold, i)));
                    }
                }
            }
        }
        self.rows = rows;
        let at = self
            .list
            .placed(Gone::Place, self.rows.len(), item, |pick| self.row_of(pick));
        self.go(at);
    }

    /// The row that shows `pick`.
    fn row_of(&self, pick: &Pick) -> Option<usize> {
        self.rows.iter().position(|r| match (*r, pick) {
            (Row::Fold(f), Pick::Fold(p)) => f == *p,
            (Row::File(i) | Row::In(_, i), Pick::Path(p)) => {
                self.compare.as_ref().is_some_and(|c| c.files[i].path == *p)
            }
            _ => false,
        })
    }

    /// The cursor on row `at`.
    fn go(&mut self, at: Option<usize>) {
        let key = at
            .and_then(|i| self.rows.get(i))
            .and_then(|r| match (*r, &self.compare) {
                (Row::Fold(f), _) => Some(Pick::Fold(f)),
                (Row::File(i) | Row::In(_, i), Some(c)) => {
                    Some(Pick::Path(c.files[i].path.clone()))
                }
                _ => None,
            });
        self.list.put(at, key);
    }

    fn chosen(&self) -> Option<Row> {
        self.rows.get(self.list.at()).copied()
    }

    /// The path of the file under the cursor: one the PR changed, or
    /// one only the new base changed.
    fn path_here(&self) -> Option<String> {
        let c = self.compare.as_ref()?;
        match self.chosen()? {
            Row::File(i) | Row::In(_, i) => Some(c.files.get(i)?.path.clone()),
            Row::Fold(_) => None,
        }
    }

    /// The group `l` and `h` act on: the one under the cursor, else the
    /// first.
    fn fold_here(&self) -> Option<Fold> {
        match self.chosen() {
            Some(Row::Fold(f) | Row::In(f, _)) => Some(f),
            _ => self.rows.iter().find_map(|r| match r {
                Row::Fold(f) => Some(*f),
                _ => None,
            }),
        }
    }

    fn fold(&mut self, fold: Fold, open: bool) {
        match fold {
            Fold::Moved => self.moved_open = open,
            Fold::Base => self.base_open = open,
        }
        self.lay_out();
        if !open && let Some(i) = self.rows.iter().position(|r| *r == Row::Fold(fold)) {
            self.go(Some(i));
        }
    }

    fn is_open(&self, fold: Fold) -> bool {
        match fold {
            Fold::Moved => self.moved_open,
            Fold::Base => self.base_open,
        }
    }

    /// `v3..v5`: the change from one version to the other, as git
    /// writes a range.
    fn range_label(&self) -> String {
        match &self.range {
            Some(range) => range.clone(),
            None => format!("{}..{}", self.a.label, self.b.label),
        }
    }

    /// The versions between: `v4` for the next one, `v4 to v5` for more.
    fn between_label(&self) -> String {
        let versions = self
            .stored
            .as_ref()
            .and_then(|s| s.versions.as_ref())
            .map_or(&[][..], |v| &v.versions[..]);
        let name = |i: usize| match versions.get(i) {
            Some(v) => match (v.number, v.after) {
                (Some(n), _) => format!("v{n}"),
                (None, Some(a)) => format!("after v{a}"),
                (None, None) => "the first commits".to_owned(),
            },
            None => "?".to_owned(),
        };
        let first = self.a.version + 1;
        if first >= self.b.version {
            name(self.b.version)
        } else {
            format!("{} to {}", name(first), name(self.b.version))
        }
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut first = format!(" {} · {}", self.pr.pr_ref, self.range_label());
        if let Some(c) = &self.compare {
            first.push_str(match c.how {
                How::Pushed | How::Rewritten => " · same base",
                How::NewBase => " · new base",
                How::BaseNotKnown => " · base not known",
            });
        }
        let mut out = vec![Line::from(vec![
            Span::styled(format!("{first}  "), t.body),
            Span::styled(clean(&self.pr.title), t.title),
        ])];
        match &self.compare {
            // Nothing is read now (#774); the banner says why.
            None if self.reading && ctx.blocked.is_some() => {
                out.extend(ctx.blocked.map(|b| b.not_read(t)));
            }
            None if self.reading => out.push(Line::styled(
                format!(
                    " comparing {} and {}{}",
                    self.a.label, self.b.label, t.icons.ellipsis
                ),
                t.muted,
            )),
            None => {}
            Some(c) => out.push(self.summary(c, ctx)),
        }
        for (e, what) in [
            (&self.error, "comparing failed"),
            (&self.count_error, "counting lines failed"),
        ] {
            if let Some(e) = e {
                // A head that is gone stays gone: `r` would find nothing
                // (NEX-314).
                let gone = [OLD_HEAD_GONE_TEXT, NEW_HEAD_GONE_TEXT].contains(&e.as_str());
                let again = if gone { "" } else { " · r tries again" };
                out.push(Line::styled(
                    format!(" {} {what}: {}{again}", t.icons.bad, clean(e)),
                    t.alert,
                ));
            }
        }
        out
    }

    /// What the compare holds, in one line.
    fn summary(&self, c: &Compare, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        // Nothing of the author's changed (NEX-346): the answer first.
        if c.rebase_only() {
            return Line::styled(" rebase only: no change of the PR's own", t.notable);
        }
        let files = c.pr_files().count() as u64;
        let mut parts: Vec<Span<'static>> = vec![Span::styled(
            format!(" {}", plural(files, "file", "files")),
            t.muted,
        )];
        let sep = || Span::styled(" · ", t.muted);
        match c.how {
            How::Pushed | How::Rewritten if self.counting && c.totals().is_none() => {
                parts.push(sep());
                parts.push(Span::styled(
                    format!("counting lines{}", t.icons.ellipsis),
                    t.muted,
                ));
            }
            // A list GitHub cut, or none read: no total that could leave
            // files out.
            How::NewBase if c.own_complete != Some(true) => {
                parts.push(sep());
                parts.push(Span::styled(
                    if c.own_complete == Some(false) {
                        "no total: GitHub lists at most 300 files of a version's own change"
                    } else {
                        "no total: the PR's own change was not read; r compares again"
                    },
                    t.warn,
                ));
            }
            How::Pushed | How::Rewritten | How::NewBase => {
                // What is counted, and how many paths are not: never a
                // sum that leaves files out silently. After a new base:
                // the PR's own change at each version (NEX-247).
                let (mut now, mut was, mut left) = (Size::default(), Size::default(), 0u64);
                for i in c.pr_files() {
                    match c.files[i].lines {
                        Lines::Counted {
                            additions,
                            deletions,
                        } if c.how.same_base() => {
                            now.additions += additions;
                            now.deletions += deletions;
                        }
                        Lines::Own(o) if c.how == How::NewBase => {
                            now.additions += o.now.additions;
                            now.deletions += o.now.deletions;
                            was.additions += o.was.additions;
                            was.deletions += o.was.deletions;
                        }
                        _ => left += 1,
                    }
                }
                parts.push(sep());
                parts.push(Span::styled(super::diff::size(now, t.icons.minus), t.muted));
                match c.how {
                    How::Rewritten => parts.push(Span::styled(" (counted by ngt)", t.muted)),
                    // Says how many files the sums hold (review of #294).
                    How::NewBase => {
                        let counted = files - left;
                        let of = if left > 0 {
                            format!("{counted} of {files} files")
                        } else {
                            plural(files, "file", "files")
                        };
                        parts.push(Span::styled(
                            format!(
                                " {} the PR's own change to {of}",
                                super::diff::was(was, t.icons.minus)
                            ),
                            t.muted,
                        ));
                    }
                    _ => {}
                }
                if left > 0 {
                    parts.push(sep());
                    let why = if self.budget_reached {
                        ": budget reached; reopen to continue"
                    } else {
                        ""
                    };
                    parts.push(Span::styled(format!("{left} not counted{why}"), t.warn));
                }
            }
            How::BaseNotKnown => {
                parts.push(sep());
                parts.push(Span::styled(
                    "a head is in the base: no line counts, nothing folded",
                    t.warn,
                ));
            }
        }
        if !c.complete {
            parts.push(sep());
            parts.push(Span::styled(
                format!("first {} paths; more not listed", c.files.len()),
                t.warn,
            ));
        }
        Line::from(parts)
    }

    /// `◉ 2 open, 1 on v4`, for a path with open threads.
    fn threads_tail(&self, path: &str, ctx: &Ctx<'_>) -> (String, Style) {
        let t = ctx.theme;
        match self.by_path.get(path) {
            Some(p) if p.open > 0 => {
                let mut text = format!("{} {} open", t.icons.pending, p.open);
                if p.between > 0 {
                    text.push_str(&format!(", {} on {}", p.between, self.between_label()));
                }
                (text, t.pending)
            }
            _ => (String::new(), t.muted),
        }
    }

    /// A file's line counts, or why there are none.
    fn lines_span(&self, c: &Compare, i: usize, ctx: &Ctx<'_>) -> Span<'static> {
        let t = ctx.theme;
        let f = &c.files[i];
        if f.dir {
            return Span::styled("directory", t.muted);
        }
        match (c.how, f.from_base, f.lines) {
            (How::BaseNotKnown, ..) => return Span::raw(""),
            (How::NewBase, None, Lines::NotCounted) => {
                return Span::styled("base not checked", t.warn);
            }
            // GitHub's lists cannot tell whether the change differs (no
            // patches): its counts, and that (review of #294).
            (How::NewBase, None, _) => {
                let counts = match f.lines {
                    Lines::Own(o) => format!(
                        "{} {} · ",
                        super::diff::size(o.now, t.icons.minus),
                        super::diff::was(o.was, t.icons.minus)
                    ),
                    _ => String::new(),
                };
                return Span::styled(
                    format!("{counts}not known if it changed: no patch from GitHub"),
                    t.warn,
                );
            }
            _ => {}
        }
        match f.lines {
            Lines::Counted {
                additions,
                deletions,
            } => Span::styled(
                format!("+{additions} {}{deletions}", t.icons.minus),
                t.muted,
            ),
            // The newer version does not change the file (NEX-346).
            Lines::Own(o) if o.now == Size::default() => Span::styled(
                format!(
                    "the PR no longer changes it {}",
                    super::diff::was(o.was, t.icons.minus)
                ),
                t.muted,
            ),
            // After a new base (NEX-247): the PR's own change now, then
            // at the older version.
            Lines::Own(o) => Span::styled(
                format!(
                    "{} {}",
                    super::diff::size(o.now, t.icons.minus),
                    super::diff::was(o.was, t.icons.minus)
                ),
                t.muted,
            ),
            Lines::NotCounted if c.how == How::NewBase && c.own_complete == Some(false) => {
                Span::styled("not counted: GitHub's list was cut", t.warn)
            }
            Lines::NotCounted if self.slow.contains(&i) => {
                Span::styled("too slow to count", t.warn)
            }
            Lines::NotCounted if self.counting => {
                Span::styled(format!("counting{}", t.icons.ellipsis), t.muted)
            }
            Lines::NotCounted if self.budget_reached => {
                Span::styled("not counted: budget reached", t.warn)
            }
            Lines::NotCounted => Span::styled("not counted", t.warn),
            Lines::Binary => Span::styled("binary", t.muted),
            Lines::TooLarge => Span::styled("too large to count", t.muted),
            Lines::NotText => Span::styled("not text", t.muted),
            Lines::NotGiven => Span::styled("no count from GitHub", t.muted),
            Lines::NotUtf8 => Span::styled("not UTF-8 text", t.muted),
        }
    }

    fn line(&self, row: Row, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(c) = &self.compare else {
            return Line::default();
        };
        match row {
            Row::Fold(fold) => {
                let open = self.is_open(fold);
                let (mark, key) = if open {
                    (t.icons.unfolded, "h hide")
                } else {
                    (t.icons.folded, "l show")
                };
                let text = match fold {
                    Fold::Moved => {
                        let n = c.moved_files().count() as u64;
                        // The legend of the `=` its files show.
                        let legend = if open {
                            " · = same file at both heads"
                        } else {
                            ""
                        };
                        format!(
                            " {mark} {} only moved with the new base{legend} · {key}",
                            plural(n, "file", "files")
                        )
                    }
                    Fold::Base => {
                        let n = c.base_files().count() as u64;
                        // A directory the base alone changed folds unread.
                        let dirs = c.base_files().any(|i| c.files[i].dir);
                        let what = if dirs {
                            plural(n, "path", "paths")
                        } else {
                            plural(n, "file", "files")
                        };
                        format!(" {mark} {what} changed only by the new base · {key}")
                    }
                };
                Line::styled(fit(&text, cols, t.icons.ellipsis), t.muted)
            }
            Row::File(i) | Row::In(_, i) => {
                let f = &c.files[i];
                let base = matches!(row, Row::In(Fold::Base, _));
                let folded = matches!(row, Row::In(..));
                let lines = if base {
                    Span::raw("")
                } else {
                    let l = self.lines_span(c, i, ctx);
                    if folded {
                        Span::styled(l.content, t.muted)
                    } else {
                        l
                    }
                };
                let tail = self.threads_tail(&f.path, ctx);
                let pad = if folded { "   " } else { " " };
                let letter = f.status.letter();
                let mut path = clean(&f.path);
                if let Some(old) = &f.previous_path {
                    path = format!("{} {} {path}", clean(old), t.icons.crumb);
                }
                if f.dir {
                    path.push('/');
                }
                // Room for the path: the row less its marks, counts and
                // threads, with a gap before each.
                let lines_w = width(&lines.content);
                let tail_w = width(&tail.0);
                let fixed = pad.len() + 2 + if lines_w > 0 { lines_w + 2 } else { 0 };
                let room = cols.saturating_sub(fixed + if tail_w > 0 { tail_w + 2 } else { 0 });
                let path = fit_middle(&path, room.max(8), t.icons.ellipsis);
                let style = if folded { t.muted } else { Style::default() };
                let mut lead = vec![
                    Span::styled(format!("{pad}{letter} "), t.muted),
                    Span::styled(path, style),
                ];
                if lines_w > 0 {
                    lead.push(Span::raw("  "));
                    lead.push(lines);
                }
                with_tail(lead, tail, cols, ctx)
            }
        }
    }

    /// Enter on file `i`: the line diff between the two versions at
    /// file `i`, with every file this view lists open (NEX-347); after a
    /// new base, the PR's own change at each version (NEX-247). Else why
    /// there is none.
    fn open_lines(&mut self, i: usize) -> Action {
        let Some(c) = &self.compare else {
            return Action::Consumed;
        };
        let f = &c.files[i];
        let why = match (c.how, f.from_base) {
            _ if f.dir => Some("a whole directory: open its files on GitHub (o)"),
            (How::NewBase, Some(true)) => Some(
                "only the new base changed this file: the PR's own change to it is the same in both versions",
            ),
            (How::NewBase, None) if f.lines == Lines::NotCounted => {
                Some("base not checked for this path: no line diff")
            }
            (How::BaseNotKnown, _) => Some("base not known: the line diff is not shown"),
            (How::Pushed | How::Rewritten | How::NewBase, _) => None,
        };
        if let Some(why) = why {
            self.message = Some(Message::info(why));
            return Action::Consumed;
        }
        // The files with lines, in this view's order: the base's alone
        // have none (NEX-346).
        let paths: Vec<String> = self
            .rows
            .iter()
            .filter_map(|r| match r {
                Row::File(k) | Row::In(Fold::Moved, k) => Some(c.files[*k].path.clone()),
                Row::In(Fold::Base, _) | Row::Fold(_) => None,
            })
            .collect();
        *self.left_at.borrow_mut() = None;
        Action::Push(Box::new(super::diff::DiffView::versions(
            self.pr.clone(),
            super::diff::Versions {
                a: self.a.head.clone(),
                a_label: self.a.label.clone(),
                b: self.b.head.clone(),
                b_label: self.b.label.clone(),
                path: f.path.clone(),
                paths,
            },
            Some(std::rc::Rc::clone(&self.left_at)),
        )))
    }

    /// Back from the line diff (NEX-347): the cursor on the file it
    /// showed, by path.
    fn back_at(&mut self) {
        let Some(path) = self.left_at.borrow_mut().take() else {
            return;
        };
        if let Some(at) = self.row_of(&Pick::Path(path)) {
            self.go(Some(at));
        }
    }

    /// The page `o` opens: the change between the two heads (two dots).
    fn page(&self) -> Page {
        Page::Range {
            repo: self.pr.pr_ref.full_name.clone(),
            from: self.a.head.clone(),
            to: self.b.head.clone(),
        }
    }

    fn is_mine(&self, id: &ngt_proto::PrId, a: &str, b: &str) -> bool {
        *id == self.pr.id && a == self.a.head && b == self.b.head
    }
}

/// `lead` then `tail` at the right end of `cols`.
fn with_tail(
    lead: Vec<Span<'static>>,
    tail: (String, Style),
    cols: usize,
    ctx: &Ctx<'_>,
) -> Line<'static> {
    let tail_w = width(&tail.0);
    let room = cols.saturating_sub(tail_w + if tail_w > 0 { 2 } else { 0 });
    let mut used = 0;
    let mut spans = Vec::new();
    for s in lead {
        let w = width(&s.content);
        if used + w <= room {
            used += w;
            spans.push(s);
        } else {
            let left = room - used;
            if left > 0 {
                spans.push(Span::styled(
                    fit(&s.content, left, ctx.theme.icons.ellipsis),
                    s.style,
                ));
                used = room;
            }
            break;
        }
    }
    if tail_w > 0 && cols > tail_w {
        spans.push(Span::raw(" ".repeat(cols - used - tail_w)));
        spans.push(Span::styled(tail.0, tail.1));
    }
    Line::from(spans)
}

impl Component for CompareView {
    fn name(&self) -> &'static str {
        NAME
    }

    /// The range compared; a diff from here says it once (NEX-278).
    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::of_pr("compare", &self.pr.id).with(self.range_label()))
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Compare {
            id: self.pr.id.clone(),
            a: self.a.head.clone(),
            b: self.b.head.clone(),
            refresh: false,
        })
    }

    /// Its counting answers and its PR's updates reach it while hidden,
    /// and its data is keyed by two fixed heads. `reopen` would count
    /// again from the start: Back reads nothing.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn on_leave(&self) -> Option<Command> {
        Some(Command::CompareLeft(self.pr.id.clone()))
    }

    fn came_back(&mut self) {
        self.back_at();
    }

    fn subject(&self) -> Subject<'_> {
        let file = match (self.chosen(), &self.compare) {
            (Some(Row::File(i) | Row::In(_, i)), Some(c)) => c.files.get(i),
            _ => None,
        };
        Subject {
            path: file.map(|f| (self.pr.pr_ref.full_name.as_str(), f.path.as_str())),
            ..Subject::of_pr(&self.pr)
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            MOVE | ENDS | ENTER => !self.rows.is_empty(),
            FOLD => self.fold_here().is_some(),
            PATH => self.path_here().is_some(),
            _ => true,
        }
    }

    /// `T` keeps its cell on the base's folded row (NEX-280).
    fn reserved(&self, index: usize) -> bool {
        index == PATH && !self.rows.is_empty()
    }

    fn take_message(&mut self) -> Option<Message> {
        self.message.take()
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        // A compare of two commits never changes: the age shown is the
        // threads'.
        Fresh {
            at_ms: self.compare.as_ref().and(self.detail_at_ms),
            reading: self.reading || self.counting,
            connecting: false,
            failed: (self.error.is_some() || self.count_error.is_some())
                .then_some(super::status::READ_FAILED),
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: None,
            no_age: self.detail_at_ms.is_none().then_some("threads not read"),
            no_age_short: self.detail_at_ms.is_none().then_some("threads not read"),
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => {
                let at = self.list.moved(code, self.rows.len(), item);
                self.go(at);
            }
            (ENTER, _) => match self.chosen() {
                Some(Row::Fold(f)) => self.fold(f, !self.is_open(f)),
                Some(Row::File(i) | Row::In(_, i)) => return self.open_lines(i),
                None => {}
            },
            (FOLD, code) => {
                if let Some(f) = self.fold_here() {
                    self.fold(f, matches!(code, KeyCode::Char('l') | KeyCode::Right));
                }
            }
            (READ, _) => {
                self.reading = true;
                self.error = None;
                self.count_error = None;
                return Action::Send(Command::Compare {
                    id: self.pr.id.clone(),
                    a: self.a.head.clone(),
                    b: self.b.head.clone(),
                    refresh: true,
                });
            }
            (BROWSE, _) => return Action::Send(Command::Browse(self.page())),
            (PATH, _) => {
                let Some(path) = self.path_here() else {
                    return Action::Consumed;
                };
                return ngt_core::xray::path::Ask::new(&self.pr.pr_ref.full_name, &path, None)
                    .map_or(Action::Consumed, |ask| {
                        Action::Push(Box::new(super::xray_path::PathView::new(ask)))
                    });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Compare {
                id,
                a,
                b,
                compare,
                reading,
                counting,
                slow,
                budget_reached,
            } if self.is_mine(id, a, b) => {
                self.reading = *reading;
                self.counting = *counting;
                self.slow = slow.iter().copied().collect();
                self.budget_reached = *budget_reached;
                if !*reading && compare.is_some() {
                    self.error = None;
                }
                if *counting {
                    self.count_error = None;
                }
                if compare.is_some() {
                    self.compare.clone_from(compare);
                }
                self.lay_out();
            }
            Update::CompareFailed {
                id,
                a,
                b,
                message,
                counting,
            } if self.is_mine(id, a, b) => {
                if *counting {
                    self.counting = false;
                    self.count_error = Some(message.clone());
                } else {
                    self.reading = false;
                    self.error = Some(message.clone());
                }
            }
            Update::Pr(pr) if pr.summary.id == self.pr.id => {
                self.pr = pr.summary.clone();
                if let Some(d) = &pr.detail {
                    self.take_detail(d);
                    self.place_threads();
                }
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(ctx)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let height = usize::from(body.height);
        if height == 0 {
            return;
        }
        let t = ctx.theme;
        if self.rows.is_empty() {
            if self.compare.is_some() {
                let text = format!(
                    " no file differs between {} and {}",
                    self.a.label, self.b.label
                );
                frame.render_widget(Paragraph::new(Line::styled(text, t.muted)), body);
            }
            return;
        }
        let window = self.list.window(height, self.rows.len(), item, |_| 1);
        let (top_row, sel) = (window.start, self.list.at());
        let lines: Vec<Line<'static>> = window
            .map(|i| {
                let line = self.line(self.rows[i], cols, ctx);
                if i == sel {
                    // The `›` cursor, as every list has (NEX-278).
                    super::popup::with_cursor(line, t).style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        ctx.select_row(body, sel - top_row);
    }
}
