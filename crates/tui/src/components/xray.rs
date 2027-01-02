//! `:xray pr` and `T` in the PR view (NEX-33): one PR as a tree of its
//! commits, each commit's files and the review threads written on it.
//! Every node counts its open threads.
//!
//! The commits come from the session (`Update::Xray`), the threads from
//! the PR's detail (`Update::Pr`). A commit's files are read when the
//! user first unfolds it. A thread whose commit is no longer in the PR
//! (a force push) is under that commit's own node; one whose commit is
//! not known says why. Enter on a file opens the PR's diff at that file;
//! on a thread, at its line with the thread open.
//!
//! Versions (NEX-233): when the stored list holds them, each push is a
//! top node over its commits, oldest first, with who pushed, when, its
//! head's CI and the reviews given on it. A version GitHub no longer
//! lists starts folded; unfolded, it says why, with the threads written
//! on its head. The view opens on the version I last reviewed, else on
//! the newest (NEX-348). A list stored before gic read versions shows
//! the commits flat and says so.
//!
//! A base change (NEX-401) is one line between the versions, at its
//! time: the branch names GitHub gave and its age, from stored facts
//! only. One stored before gic read the names says only that the base
//! changed.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::cache::{PrSummary, ThreadRecord};
use gic_core::filter::{Query, Shown};
use gic_core::markdown::BodiesCode;
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use gic_core::xray::compare::Step;
use gic_core::xray::line::short;
use gic_core::xray::pair::Named;
use gic_core::xray::versions::{
    CiState, Commits, EventKind, How, ReviewState, TimelineEvent, Version,
};
use gic_core::xray::{Differs, Kind, SeenBase, Stored, Tree, Unknown};
use gic_proto::AuthorKind;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::landed::{AUTHOR_W, TITLE_MIN, share_title};
use super::popup::{Choice, Memories, centred, skip_to};
use super::status::{Fresh, Message, NOT_KNOWN, count as plural, fit_line};
use super::text::{cell, clean, fit, fit_middle, visible, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::{AGO_W, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

pub const NAME: &str = "x-ray";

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
        label: "unfold, or open in the PR's diff",
        priority: 1,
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
        label: "unfold/fold",
        // After `c`: at 80 columns only one of the two has room.
        priority: 3,
        group: Group::Navigate,
        short: "unfold/fold",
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
    Entry {
        keys: &[Key::char('c')],
        hint: "c",
        label: "compare with another version",
        // NEX-349: the view's own keys before `A` and `L` (priority 2).
        priority: 2,
        group: Group::Act,
        short: "compare",
    },
    // NEX-234: a file or a thread's file as a path of the repo.
    Entry {
        keys: &[Key::char('T')],
        hint: "T",
        label: "path: open PRs, merges, owners",
        priority: 2,
        group: Group::GoTo,
        short: "path",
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
    // NEX-389: the list's `/`, one literal text as the diff's. A match
    // shows with the nodes above it and all below it, folded or not, as
    // k9s's xray filter does.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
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
];

const MOVE: usize = 0;
const ENTER: usize = 1;
const FOLD: usize = 2;
const ENDS: usize = 3;
const READ: usize = 4;
const BROWSE: usize = 5;
const COMPARE: usize = 6;
const PATH: usize = 7;
const PAGE: usize = 9;
const FILTER: usize = 10;
const CLEAR: usize = 11;

/// `c`: the other versions to compare with (NEX-233).
#[derive(Debug, Clone)]
struct Picker {
    /// The version `c` was pressed on.
    from: usize,
    /// The versions offered, oldest first: every other one with a head.
    choices: Vec<usize>,
    choice: Choice,
}

/// The most oids a line of commits that left with a base change shows
/// before `+N` (NEX-427).
const LEFT_SHOWN: usize = 3;

/// A group, by what it is: keys that outlive a new tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum GroupKey {
    Commit(String),
    Gone(String),
    NotKnown(Unknown),
    /// A version, by `version_key`.
    Version(String),
    /// A base change, by GitHub's event ID (NEX-401).
    Base(String),
    /// The commits that left with a base change, by its event ID
    /// (NEX-427).
    Left(String),
}

/// One row of the view: places in `tree` and in the versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A version, by its place in the versions.
    Version(usize),
    /// Why a version shows no commits: replaced or collected.
    Commits(usize),
    Group(usize),
    /// A group's file: (group, file).
    File(usize, usize),
    /// A thread: (group, file, thread in the PR's threads).
    Thread(usize, usize, usize),
    /// What a commit's file list is: not read, reading, failed or cut.
    Files(usize),
    /// A base change (NEX-401), by its place in the stored events.
    Base(usize),
    /// Which commits left the PR with that base change (NEX-427).
    Left(usize),
}

pub struct XrayView {
    pr: PrSummary,
    /// The viewer's login, once the account is known (NEX-441).
    me: Option<String>,
    /// From the PR's detail: its threads and the commit of each.
    threads: Vec<ThreadRecord>,
    /// Their code blocks with hidden characters, for the diff.
    code: Arc<BodiesCode>,
    thread_commits: BTreeMap<String, Option<String>>,
    threads_total: u64,
    detail_at_ms: Option<i64>,
    /// The PR's head, as the detail or the list row last said.
    head: Option<String>,
    /// The PR's base commit, as the detail last said (NEX-382); `None`:
    /// not known.
    base: Option<String>,
    /// The PR's host ID, once its view came: a diff opened from here
    /// offers writes with it (NEX-231).
    node_id: Option<String>,
    stored: Option<Arc<Stored>>,
    tree: Tree,
    /// Groups the user unfolded, and files the user folded.
    open: HashSet<GroupKey>,
    folded: HashMap<GroupKey, HashSet<String>>,
    /// Versions the user folded and unfolded, by `version_key`. A
    /// listed version starts open, a replaced one folded (NEX-348).
    closed: HashSet<String>,
    opened: HashSet<String>,
    /// The cursor went to its first version (NEX-348): once, when the
    /// first versions came.
    placed: bool,
    /// The groups under each version, and whether a group is under one.
    version_groups: Vec<Vec<usize>>,
    nested: Vec<bool>,
    /// The base changes, as (the version they come before, the event's
    /// place in the stored events), in order (NEX-401). A place past
    /// the last version: after all of them.
    bases: Vec<(usize, usize)>,
    /// Commits whose files are being read, and why a read failed.
    reading_files: HashSet<String>,
    file_errors: HashMap<String, String>,
    /// The commit list is read now; the PR's detail is read now.
    reading: bool,
    detail_reading: bool,
    /// Why the last read of the commits failed.
    error: Option<String>,
    detail_error: Option<String>,
    rows: Vec<Row>,
    sel: usize,
    top: Cell<usize>,
    /// Rows on screen less one, from the last draw: a page.
    page: Cell<usize>,
    picker: Option<Picker>,
    /// The version `c` last had chosen, by head, per version it was
    /// pressed on (NEX-246).
    picks: Memories<String, String>,
    message: Option<Message>,
    /// The commit rows' widest values (NEX-288).
    widths: Widths,
    /// Compares that came while this view lived, by their two heads
    /// (NEX-346): newer than the read that built `stored`.
    compared: BTreeMap<(String, String), Step>,
    /// `:xray compare` (NEX-345): the two versions to compare once the
    /// read of the commits ends, and the compare view it opens then.
    comparing: Option<(Named, Named)>,
    then: Option<Action>,
    /// The `/` filter (NEX-389): the nodes that match of all, and the
    /// listed commits whose files are not read or cut, which it cannot
    /// search whole.
    query: Option<super::filter_line::Literal>,
    passing: (usize, usize),
    unsearched: usize,
    /// What `/` reads, for the tree built now.
    searched: Option<Searched>,
}

/// How many cells of a thread's first line `/` reads: wider than any
/// row (NEX-389).
const SEARCHED_CELLS: usize = 1_000;

/// `text` as a row shows it: `clean` gives printable ASCII back as it
/// is, and a tree holds thousands of paths.
fn shown(text: &str) -> String {
    if text.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        text.to_owned()
    } else {
        clean(text)
    }
}

/// What `/` reads of each node of the tree (NEX-389): built when a
/// filter first applies to a new tree, so a key only compares.
#[derive(Debug)]
struct Searched {
    versions: Vec<super::filter_line::Searched>,
    groups: Vec<super::filter_line::Searched>,
    files: Vec<Vec<super::filter_line::Searched>>,
    threads: Vec<super::filter_line::Searched>,
}

/// What the filtered tree counts (NEX-389).
#[derive(Debug, Default)]
struct Tally {
    matched: usize,
    all: usize,
    unsearched: usize,
}

impl Tally {
    fn count(&mut self, hit: bool) {
        self.all += 1;
        self.matched += usize::from(hit);
    }
}

/// Versions whose `c` choice the view keeps: more than PRs have.
const PICKS_KEPT: usize = 100;

/// A commit row's cells before its title: the cursor's cell, the fold
/// mark and a space, the number and the short ID.
const COMMIT_LEAD: usize = 3 + 4 + 8;

/// The widest value of each column of the commit rows, measured when the
/// tree is built (NEX-288): never in `render`.
#[derive(Debug, Clone, Copy, Default)]
struct Widths {
    author: usize,
    size: usize,
    files: usize,
    /// The thread counts at the right end.
    tail: usize,
}

/// Cells of each column of a commit row, as landed's: the title takes
/// the rest; 0: not shown.
#[derive(Debug, Clone, Copy)]
struct Columns {
    title: usize,
    author: usize,
    age: usize,
    size: usize,
    files: usize,
}

impl Columns {
    /// `pad`: the cells a version adds before the row. The author, the
    /// files, then the size give way to keep the title `TITLE_MIN`, as
    /// landed's extra columns.
    fn new(cols: usize, pad: usize, w: Widths) -> Self {
        let mut c = Self {
            title: 0,
            author: w.author.min(AUTHOR_W) + 1,
            age: AGO_W + 1,
            size: w.size + 1,
            files: w.files + 1,
        };
        let tail = if w.tail > 0 { w.tail + 2 } else { 0 };
        let rest = |c: &Self| {
            cols.saturating_sub(COMMIT_LEAD + pad + c.author + c.age + c.size + c.files + tail)
        };
        if rest(&c) < TITLE_MIN {
            c.author = 0;
        }
        if rest(&c) < TITLE_MIN {
            c.files = 0;
        }
        if rest(&c) < TITLE_MIN {
            c.size = 0;
        }
        // A version's pad counts as title, so the values line up.
        let mut title = rest(&c) + pad;
        share_title(cols, &mut title, &mut [(&mut c.author, w.author + 1)]);
        c.title = title.saturating_sub(pad);
        c
    }
}

/// Cells for each of the texts `widths` in `room`: each its own width
/// when all fit; else a text no wider than an even share keeps its
/// width, and the others share the rest evenly.
fn share(room: usize, widths: &[usize]) -> Vec<usize> {
    if widths.iter().sum::<usize>() <= room {
        return widths.to_vec();
    }
    let n = widths.len().max(1);
    let small: Vec<bool> = widths.iter().map(|&w| w <= room / n).collect();
    let kept: usize = widths
        .iter()
        .zip(&small)
        .filter(|(_, s)| **s)
        .map(|(w, _)| w)
        .sum();
    let big = small.iter().filter(|s| !**s).count().max(1);
    let rest = room - kept;
    let mut left = rest;
    let mut bigs = 0;
    widths
        .iter()
        .zip(small)
        .map(|(&w, s)| {
            if s {
                w
            } else {
                bigs += 1;
                // The first text takes the odd cell.
                let cells = if bigs == big {
                    left
                } else {
                    rest.div_ceil(big).min(left)
                };
                left -= cells;
                cells
            }
        })
        .collect()
}

/// A version's name: `v3`, `after v3`, or the commits it holds.
pub fn version_label(v: &Version) -> String {
    match (v.number, v.after, v.range()) {
        (Some(n), ..) => format!("v{n}"),
        (None, Some(a), _) => format!("after v{a}"),
        (None, None, Some(r)) => format!("commits {}-{}", r.start + 1, r.end),
        (None, None, None) => "commits".to_owned(),
    }
}

/// Who wrote a thread's first comment.
fn author_of(first: Option<&gic_core::cache::CommentRecord>, me: Option<&str>) -> String {
    let (login, kind) = first.map_or((None, AuthorKind::Unknown), |c| {
        (c.author_login.as_deref(), c.author_kind)
    });
    super::text::author(login, kind, me)
}

impl XrayView {
    /// `threads`: the PR's detail, when the opener has it; the session
    /// sends it again on open.
    pub fn new(
        pr: PrSummary,
        detail: Option<(&gic_core::cache::PrDetailView, &Arc<BodiesCode>)>,
    ) -> Self {
        let head = pr.details.as_ref().and_then(|d| d.head_sha.clone());
        let mut v = Self {
            pr,
            me: None,
            threads: Vec::new(),
            code: Arc::default(),
            thread_commits: BTreeMap::new(),
            threads_total: 0,
            detail_at_ms: None,
            head,
            base: None,
            node_id: None,
            stored: None,
            tree: Tree::build(&[], &BTreeMap::new(), None, &BTreeMap::new(), None, None),
            open: HashSet::new(),
            folded: HashMap::new(),
            closed: HashSet::new(),
            opened: HashSet::new(),
            placed: false,
            version_groups: Vec::new(),
            nested: Vec::new(),
            bases: Vec::new(),
            reading_files: HashSet::new(),
            file_errors: HashMap::new(),
            reading: true,
            detail_reading: false,
            error: None,
            detail_error: None,
            rows: Vec::new(),
            sel: 0,
            top: Cell::new(0),
            page: Cell::new(20),
            picker: None,
            picks: Memories::new(PICKS_KEPT),
            message: None,
            widths: Widths::default(),
            compared: BTreeMap::new(),
            comparing: None,
            then: None,
            query: None,
            passing: (0, 0),
            unsearched: 0,
            searched: None,
        };
        if let Some((d, code)) = detail {
            v.take_detail(d, code);
        }
        v.build();
        v
    }

    /// `:xray compare` (NEX-345): open the compare of versions `a` and
    /// `b` over this tree when the read of its commits ends, so the
    /// numbers name the versions GitHub has now.
    pub fn comparing(mut self, a: Named, b: Named) -> Self {
        self.comparing = Some((a, b));
        self
    }

    /// The compare `:xray compare` asked for, now that the read ended:
    /// its view, or why the versions name no compare. `synced`: the read
    /// succeeded.
    fn open_asked(&mut self, synced: bool) {
        let Some((a, b)) = self.comparing.take() else {
            return;
        };
        let versions = self.stored.as_ref().and_then(|s| s.versions.as_ref());
        match gic_core::xray::pair::pair(&a, &b, versions, synced) {
            Ok((a, b)) => self.then = Some(self.compare_heads(&a, &b)),
            Err(e) => self.message = Some(Message::failure(e.to_string())),
        }
    }

    /// The compare of two picked heads: over the tree's versions when
    /// both are versions, else by their short oids (no thread places).
    fn compare_heads(
        &self,
        a: &gic_core::xray::pair::Picked,
        b: &gic_core::xray::pair::Picked,
    ) -> Action {
        if let (Some(older), Some(newer)) = (a.place, b.place) {
            return self.compare(older, newer);
        }
        let side = |p: &gic_core::xray::pair::Picked, version| super::compare::Side {
            head: p.head.clone(),
            label: p.head.chars().take(7).collect(),
            version,
        };
        let threads = super::compare::Threads {
            threads: self.threads.clone(),
            commits_of: self.thread_commits.clone(),
            at_ms: self.detail_at_ms,
        };
        Action::Push(Box::new(super::compare::CompareView::new(
            self.pr.clone(),
            side(a, 0),
            side(b, 1),
            threads,
            None,
        )))
    }

    /// The PR's host ID, when the opener knows it (the PR view).
    pub fn with_node_id(mut self, node_id: Option<String>) -> Self {
        self.node_id = node_id;
        self
    }

    fn take_detail(&mut self, d: &gic_core::cache::PrDetailView, code: &Arc<BodiesCode>) {
        self.threads = d.threads.clone();
        self.code = code.clone();
        self.thread_commits = d.thread_commits.clone();
        self.threads_total = d.threads_total;
        self.detail_at_ms = Some(d.fetched_at_ms);
        if d.head_sha.is_some() {
            self.head = d.head_sha.clone();
        }
        if d.base_oid.is_some() {
            self.base = d.base_oid.clone();
        }
    }

    /// The PR's base as its detail saw it, with that read's start.
    fn seen_base(&self) -> Option<SeenBase<'_>> {
        Some(SeenBase {
            oid: self.base.as_deref()?,
            at_ms: self.detail_at_ms?,
        })
    }

    /// How the list differs from the PR as last read (NEX-382).
    fn differs(&self, l: &gic_core::xray::CommitList) -> Option<Differs> {
        l.against(self.head.as_deref(), self.seen_base())
    }

    fn list(&self) -> Option<&gic_core::xray::CommitList> {
        self.stored.as_ref().and_then(|s| s.commits.as_ref())
    }

    fn versions(&self) -> &[Version] {
        self.stored
            .as_ref()
            .and_then(|s| s.versions.as_ref())
            .map_or(&[][..], |v| &v.versions[..])
    }

    /// The PR's timeline events, as stored with the versions.
    fn events(&self) -> &[TimelineEvent] {
        self.stored
            .as_ref()
            .and_then(|s| s.versions.as_ref())
            .map_or(&[][..], |v| &v.facts.events[..])
    }

    /// Each base change goes before the first version pushed after it,
    /// else after the last version (NEX-401). A version with no known
    /// push time places none. A tie (a push and a base change in the
    /// same millisecond; GitHub gives whole seconds) puts the version
    /// first: only a version pushed strictly later goes after the base
    /// change, as neither order is known.
    fn place_bases(&mut self) {
        let versions = self.versions();
        let bases = self
            .events()
            .iter()
            .enumerate()
            .filter(|(_, e)| e.kind == EventKind::BaseChange)
            .map(|(i, e)| {
                let before = versions
                    .iter()
                    .position(|v| v.pushed_at_ms.is_some_and(|at| at > e.at_ms))
                    .unwrap_or(versions.len());
                (before, i)
            })
            .collect();
        self.bases = bases;
    }

    /// A version's key: its head, or its place for a collected head.
    fn version_key(&self, v: usize) -> String {
        match self.versions().get(v).map(|x| &x.head) {
            Some(Some(h)) => h.clone(),
            _ => format!("collected {v}"),
        }
    }

    /// Spaces before a group's rows: two under a version.
    fn pad(&self, g: usize) -> &'static str {
        if self.nested.get(g).copied().unwrap_or(false) {
            "  "
        } else {
            ""
        }
    }

    /// The groups under each version: its listed commits, or the gone
    /// commit that is its replaced head.
    fn place_versions(&mut self) {
        let mut by_pos = HashMap::new();
        let mut gone = HashMap::new();
        for (g, grp) in self.tree.groups.iter().enumerate() {
            match &grp.kind {
                Kind::Commit(i) => {
                    by_pos.insert(*i, g);
                }
                Kind::Gone(oid) => {
                    gone.insert(oid.clone(), g);
                }
                Kind::NotKnown(_) => {}
            }
        }
        let mut nested = vec![false; self.tree.groups.len()];
        let groups: Vec<Vec<usize>> = self
            .versions()
            .iter()
            .map(|v| {
                let inner: Vec<usize> = match v.range() {
                    Some(r) => r.filter_map(|p| by_pos.get(&p).copied()).collect(),
                    None => v
                        .head
                        .as_ref()
                        .and_then(|h| gone.get(h).copied())
                        .into_iter()
                        .collect(),
                };
                for &g in &inner {
                    nested[g] = true;
                }
                inner
            })
            .collect();
        self.version_groups = groups;
        self.nested = nested;
    }

    fn key(&self, g: usize) -> GroupKey {
        match &self.tree.groups[g].kind {
            Kind::Commit(i) => GroupKey::Commit(
                self.list()
                    .map(|l| l.commits[*i].oid.clone())
                    .unwrap_or_default(),
            ),
            Kind::Gone(oid) => GroupKey::Gone(oid.clone()),
            Kind::NotKnown(u) => GroupKey::NotKnown(*u),
        }
    }

    /// A commit's oid, for a group of a listed commit.
    fn commit_oid(&self, g: usize) -> Option<&str> {
        match &self.tree.groups[g].kind {
            Kind::Commit(i) => self.list().map(|l| l.commits[*i].oid.as_str()),
            _ => None,
        }
    }

    /// The files of a listed commit are stored.
    fn files_read(&self, g: usize) -> bool {
        self.commit_oid(g).is_some_and(|oid| {
            self.stored
                .as_ref()
                .is_some_and(|s| s.files.contains_key(oid))
        })
    }

    /// Group `g` is the group `key` names. No clone: it runs per row.
    fn group_is(&self, g: usize, key: &GroupKey) -> bool {
        match (&self.tree.groups[g].kind, key) {
            (Kind::Commit(i), GroupKey::Commit(oid)) => {
                self.list().is_some_and(|l| l.commits[*i].oid == *oid)
            }
            (Kind::Gone(a), GroupKey::Gone(b)) => a == b,
            (Kind::NotKnown(a), GroupKey::NotKnown(b)) => a == b,
            _ => false,
        }
    }

    /// Row `r` stands for what `key` (a `row_key`) names.
    fn row_is(&self, r: Row, key: &(GroupKey, Option<String>, Option<String>)) -> bool {
        let (group, path, thread) = key;
        let path_is = |g: usize, f: usize| {
            path.as_deref() == Some(self.tree.groups[g].files[f].path.as_str())
        };
        match r {
            Row::Version(v) | Row::Commits(v) => {
                path.is_none()
                    && thread.is_none()
                    && *group == GroupKey::Version(self.version_key(v))
            }
            Row::Group(g) | Row::Files(g) => {
                path.is_none() && thread.is_none() && self.group_is(g, group)
            }
            Row::File(g, f) => thread.is_none() && path_is(g, f) && self.group_is(g, group),
            Row::Thread(g, f, t) => {
                thread.as_deref() == Some(self.threads[t].node_id.as_str())
                    && path_is(g, f)
                    && self.group_is(g, group)
            }
            Row::Base(e) => {
                path.is_none()
                    && thread.is_none()
                    && matches!(group, GroupKey::Base(id)
                        if self.events().get(e).is_some_and(|x| x.id == *id))
            }
            Row::Left(e) => {
                path.is_none()
                    && thread.is_none()
                    && matches!(group, GroupKey::Left(id)
                        if self.events().get(e).is_some_and(|x| x.id == *id))
            }
        }
    }

    /// The user folded file `path` of group `key`.
    fn is_folded(&self, key: &GroupKey, path: &str) -> bool {
        self.folded.get(key).is_some_and(|f| f.contains(path))
    }

    /// The node under the cursor. Take it before new data comes: a row
    /// holds places in the data it was laid out from.
    fn cursor_key(&self) -> Option<(GroupKey, Option<String>, Option<String>)> {
        self.rows.get(self.sel).map(|r| self.row_key(*r))
    }

    /// Build the tree and its rows again; the cursor stays on its node.
    fn build(&mut self) {
        let before = self.cursor_key();
        self.rebuild(before);
    }

    /// `build`, with the cursor's node taken before new data came.
    fn rebuild(&mut self, before: Option<(GroupKey, Option<String>, Option<String>)>) {
        let empty = BTreeMap::new();
        let files = self.stored.as_ref().map_or(&empty, |s| &s.files);
        self.tree = Tree::build(
            &self.threads,
            &self.thread_commits,
            self.list(),
            files,
            self.head.as_deref(),
            self.seen_base(),
        );
        self.place_versions();
        self.place_bases();
        self.widths = self.measure();
        self.searched = None;
        self.lay_out();
        if let Some(key) = before
            && let Some(i) = (0..self.rows.len()).find(|&i| self.row_is(self.rows[i], &key))
        {
            self.sel = i;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
        self.place();
    }

    /// The first time versions come, the cursor goes to the version I
    /// last reviewed, else to the newest (founder, NEX-348), at the top
    /// of the screen, so the versions after it show.
    fn place(&mut self) {
        let versions = self.versions();
        if self.placed || versions.is_empty() {
            return;
        }
        let v = versions
            .iter()
            .rposition(|v| v.mine)
            .unwrap_or(versions.len() - 1);
        self.placed = true;
        if let Some(i) = self.rows.iter().position(|r| *r == Row::Version(v)) {
            self.sel = i;
            self.top.set(i);
        }
    }

    /// The version's rows show: the user's choice, else a listed version
    /// is open and a replaced one folded (NEX-348).
    fn version_open(&self, v: usize) -> bool {
        let key = self.version_key(v);
        if self.opened.contains(&key) {
            true
        } else if self.closed.contains(&key) {
            false
        } else {
            !self.versions()[v].replaced()
        }
    }

    /// The widest author, size, file count and thread count of the
    /// commit rows (NEX-288).
    fn measure(&self) -> Widths {
        let mut w = Widths::default();
        for g in &self.tree.groups {
            // Glyphs are one cell in every set (ADR 0005).
            let (tail, _) = Self::count_text(g.threads, g.open, "?", "?");
            w.tail = w.tail.max(width(&tail));
            let Kind::Commit(i) = g.kind else { continue };
            let Some(c) = self.list().map(|l| &l.commits[i]) else {
                continue;
            };
            let (login, kind, me) = self.author(c);
            w.author = w.author.max(super::columns::author_width(login, kind, me));
            w.size = w.size.max(width(&Self::size(c, "-")));
            w.files = w.files.max(width(&Self::files(c, "?")));
        }
        w
    }

    /// Who wrote a commit. GitHub gives a bot's commit no account: its git
    /// name is the app's, `dependabot[bot]`. The PR's author that GitHub
    /// types as that bot is shown as its other rows show it (#664); a
    /// name alone makes no bot.
    /// With the viewer, who a git name never is.
    fn author<'a>(
        &'a self,
        c: &'a gic_core::xray::Commit,
    ) -> (Option<&'a str>, AuthorKind, Option<&'a str>) {
        let name = c.author_name.as_deref();
        let app = name.and_then(|n| n.strip_suffix("[bot]"));
        if c.author_login.is_none()
            && self.pr.author_kind == gic_proto::AuthorKind::Bot
            && app.is_some()
            && app == self.pr.author_login.as_deref()
        {
            return (app, self.pr.author_kind, None);
        }
        match c.author_login.as_deref() {
            Some(login) => (Some(login), AuthorKind::Unknown, self.me.as_deref()),
            None => (name, AuthorKind::Unknown, None),
        }
    }

    /// `+12 −3`; `minus`: the theme's minus sign.
    fn size(c: &gic_core::xray::Commit, minus: &str) -> String {
        format!("+{} {minus}{}", c.additions, c.deletions)
    }

    /// `2 files`; `unknown`: the theme's glyph for a count not known.
    fn files(c: &gic_core::xray::Commit, unknown: &str) -> String {
        match c.changed_files {
            Some(n) => plural(n, "file", "files"),
            None => format!("{unknown} files"),
        }
    }

    /// What a row stands for, apart from its place.
    fn row_key(&self, r: Row) -> (GroupKey, Option<String>, Option<String>) {
        match r {
            Row::Version(v) | Row::Commits(v) => {
                (GroupKey::Version(self.version_key(v)), None, None)
            }
            Row::Group(g) | Row::Files(g) => (self.key(g), None, None),
            Row::File(g, f) => (
                self.key(g),
                Some(self.tree.groups[g].files[f].path.clone()),
                None,
            ),
            Row::Thread(g, f, t) => (
                self.key(g),
                Some(self.tree.groups[g].files[f].path.clone()),
                Some(self.threads[t].node_id.clone()),
            ),
            Row::Base(e) => (
                GroupKey::Base(
                    self.events()
                        .get(e)
                        .map_or_else(String::new, |x| x.id.clone()),
                ),
                None,
                None,
            ),
            Row::Left(e) => (
                GroupKey::Left(
                    self.events()
                        .get(e)
                        .map_or_else(String::new, |x| x.id.clone()),
                ),
                None,
                None,
            ),
        }
    }

    /// The filter's input has the keys.
    fn editing(&self) -> bool {
        self.query
            .as_ref()
            .is_some_and(super::filter_line::FilterLine::editing)
    }

    /// A filter with text applies (NEX-389).
    fn filtering(&self) -> bool {
        self.query.as_ref().is_some_and(|q| !q.applied().is_empty())
    }

    /// What `/` reads of each node, cleaned and in lower case.
    fn search_texts(&self) -> Searched {
        let of = super::filter_line::Searched::new;
        Searched {
            versions: (0..self.versions().len())
                .map(|v| of(self.version_texts(v)))
                .collect(),
            groups: (0..self.tree.groups.len())
                .map(|g| of(self.group_texts(g)))
                .collect(),
            files: self
                .tree
                .groups
                .iter()
                .map(|g| g.files.iter().map(|f| of(vec![shown(&f.path)])).collect())
                .collect(),
            threads: (0..self.threads.len())
                .map(|t| of(self.thread_texts(t)))
                .collect(),
        }
    }

    /// What `/` reads of version `v`, as its row shows it: its name, its
    /// head, who pushed it and its head's headline.
    fn version_texts(&self, v: usize) -> Vec<String> {
        let ver = &self.versions()[v];
        let mut out = vec![version_label(ver)];
        out.extend(ver.head.as_deref().map(|h| short(h).to_owned()));
        out.extend(ver.pusher.as_deref().map(clean));
        out.extend(
            ver.headline
                .as_deref()
                .filter(|_| ver.number.is_some())
                .map(clean),
        );
        out
    }

    /// What `/` reads of group `g`: a commit's short ID, title and
    /// author; a gone commit's short ID.
    fn group_texts(&self, g: usize) -> Vec<String> {
        match &self.tree.groups[g].kind {
            Kind::Commit(i) => self.list().map_or_else(Vec::new, |l| {
                let c = &l.commits[*i];
                let (login, kind, _) = self.author(c);
                let who = super::text::author(login, kind, None);
                vec![short(&c.oid).to_owned(), clean(&c.headline), who]
            }),
            Kind::Gone(oid) => vec![short(oid).to_owned()],
            Kind::NotKnown(_) => Vec::new(),
        }
    }

    /// What `/` reads of a thread, as its row shows it: who wrote its
    /// first comment, and that comment's first line with words. Only
    /// what a row can show is read: a line can be megabytes long.
    fn thread_texts(&self, t: usize) -> Vec<String> {
        let first = self.threads[t].comments.first();
        let who = author_of(first, None);
        let words = match first {
            Some(c) if c.minimized != Some(true) => c
                .body
                .lines()
                .map(str::trim)
                .find(|l| !l.is_empty() && !l.starts_with("```"))
                .map_or_else(String::new, |l| clean(visible(l, 0, SEARCHED_CELLS))),
            _ => String::new(),
        };
        vec![who, words]
    }

    /// The rows while `/` filters (NEX-389): each node that matches, with
    /// the nodes above it and all below it, folded or not, as k9s's xray
    /// filter shows a tree. It counts the nodes that match, and the
    /// listed commits whose files are not read or GitHub cut: their
    /// files past the cut cannot match.
    fn lay_out_filtered(&mut self) {
        if self.searched.is_none() {
            self.searched = Some(self.search_texts());
        }
        let Some(texts) = self.searched.as_ref() else {
            return;
        };
        let q = super::filter_line::literal(self.query.as_ref());
        let q = q.as_ref();
        let mut rows = Vec::new();
        let mut n = Tally::default();
        for v in 0..self.versions().len() {
            let hit = texts.versions[v].passes(q);
            n.count(hit);
            let mut inner = Vec::new();
            for &g in &self.version_groups[v] {
                self.group_filtered(g, hit, (texts, q), &mut inner, &mut n);
            }
            if hit || !inner.is_empty() {
                rows.push(Row::Version(v));
                if hit && self.versions()[v].replaced() {
                    rows.push(Row::Commits(v));
                }
                rows.extend(inner);
            }
        }
        for g in 0..self.tree.groups.len() {
            if !self.nested.get(g).copied().unwrap_or(false) {
                self.group_filtered(g, false, (texts, q), &mut rows, &mut n);
            }
        }
        self.rows = rows;
        self.passing = (n.matched, n.all);
        self.unsearched = n.unsearched;
    }

    /// Group `g`'s rows while `/` filters; `under`: a node above it
    /// matches, so all of it shows.
    fn group_filtered<'a>(
        &self,
        g: usize,
        under: bool,
        (texts, q): (&'a Searched, Option<&Query<Shown<'a>>>),
        out: &mut Vec<Row>,
        n: &mut Tally,
    ) {
        let group = &self.tree.groups[g];
        let hit = texts.groups[g].passes(q);
        n.count(hit);
        let listed = matches!(group.kind, Kind::Commit(_));
        let read = self.files_read(g);
        // A list GitHub cut holds only some of the files (review of
        // #557): `/` cannot search the rest either.
        n.unsearched += usize::from(listed && (!read || self.files_cut(g).is_some()));
        let whole = under || hit;
        let mut inner = Vec::new();
        if whole && listed && !read {
            inner.push(Row::Files(g));
        }
        for (f, file) in group.files.iter().enumerate() {
            let file_hit = texts.files[g][f].passes(q);
            n.count(file_hit);
            let all = whole || file_hit;
            let mut threads = Vec::new();
            for &t in &file.threads {
                let thread_hit = texts.threads[t].passes(q);
                n.count(thread_hit);
                if all || thread_hit {
                    threads.push(Row::Thread(g, f, t));
                }
            }
            if all || !threads.is_empty() {
                inner.push(Row::File(g, f));
                inner.extend(threads);
            }
        }
        if whole && listed && read && self.files_cut(g).is_some() {
            inner.push(Row::Files(g));
        }
        if whole || !inner.is_empty() {
            out.push(Row::Group(g));
            out.extend(inner);
        }
    }

    /// Lay the rows out again; the cursor stays on its node while it
    /// shows, else it goes to the first row.
    fn relay(&mut self) {
        let before = self.rows.get(self.sel).map(|r| self.row_key(*r));
        self.lay_out();
        self.sel = before
            .and_then(|key| (0..self.rows.len()).find(|&i| self.row_is(self.rows[i], &key)))
            .unwrap_or(0);
    }

    /// A step of the `/` filter (NEX-389).
    fn filter_step(&mut self, step: super::filter_line::Step) -> Action {
        use super::filter_line::Step;
        let last = self.rows.len().saturating_sub(1);
        match step {
            Step::Changed => self.relay(),
            Step::Cleared => self.clear(),
            Step::Move(KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            Step::Move(_) => self.sel = (self.sel + 1).min(last),
            Step::Kept => {}
        }
        Action::Consumed
    }

    /// No filter: the folds apply again, and those above the chosen node
    /// open, so the cursor stays on it.
    fn clear(&mut self) {
        if let Some(r) = self.rows.get(self.sel).copied() {
            self.reveal(r);
        }
        self.query = None;
        self.relay();
    }

    /// Open the version, the group and the file that hold row `r`.
    fn reveal(&mut self, r: Row) {
        let (g, open_group, file) = match r {
            Row::Version(_) | Row::Base(_) | Row::Left(_) => return,
            Row::Commits(v) => {
                self.show_version(v);
                return;
            }
            Row::Group(g) => (g, false, None),
            Row::Files(g) | Row::File(g, _) => (g, true, None),
            Row::Thread(g, f, _) => (g, true, Some(f)),
        };
        if let Some(v) = self.version_groups.iter().position(|gs| gs.contains(&g)) {
            self.show_version(v);
        }
        let key = self.key(g);
        if let Some(f) = file {
            let path = &self.tree.groups[g].files[f].path;
            if let Some(folded) = self.folded.get_mut(&key) {
                folded.remove(path);
            }
        }
        if open_group {
            self.open.insert(key);
        }
    }

    fn show_version(&mut self, v: usize) {
        if !self.version_open(v) {
            let key = self.version_key(v);
            self.closed.remove(&key);
            self.opened.insert(key);
        }
    }

    /// The rows of the tree as folded now: each version with its groups,
    /// then the groups under no version.
    fn lay_out(&mut self) {
        if self.filtering() {
            self.lay_out_filtered();
            return;
        }
        let mut rows = Vec::new();
        let mut bases = self.bases.iter().peekable();
        for v in 0..self.versions().len() {
            while let Some(&(_, e)) = bases.next_if(|(before, _)| *before <= v) {
                rows.extend([Row::Base(e), Row::Left(e)]);
            }
            rows.push(Row::Version(v));
            if !self.version_open(v) {
                continue;
            }
            if self.versions()[v].replaced() {
                rows.push(Row::Commits(v));
            }
            for &g in &self.version_groups[v] {
                self.group_rows(g, &mut rows);
            }
        }
        rows.extend(bases.flat_map(|&(_, e)| [Row::Base(e), Row::Left(e)]));
        for g in 0..self.tree.groups.len() {
            if !self.nested.get(g).copied().unwrap_or(false) {
                self.group_rows(g, &mut rows);
            }
        }
        self.rows = rows;
    }

    /// A group's rows as folded now.
    fn group_rows(&self, g: usize, rows: &mut Vec<Row>) {
        rows.push(Row::Group(g));
        let key = self.key(g);
        if !self.open.contains(&key) {
            return;
        }
        let listed = matches!(self.tree.groups[g].kind, Kind::Commit(_));
        if listed && !self.files_read(g) {
            rows.push(Row::Files(g));
        }
        for (f, file) in self.tree.groups[g].files.iter().enumerate() {
            rows.push(Row::File(g, f));
            if self.is_folded(&key, &file.path) {
                continue;
            }
            rows.extend(file.threads.iter().map(|&t| Row::Thread(g, f, t)));
        }
        if listed && self.files_read(g) && self.files_cut(g).is_some() {
            rows.push(Row::Files(g));
        }
    }

    fn fold_version(&mut self, v: usize) {
        let key = self.version_key(v);
        self.opened.remove(&key);
        self.closed.insert(key);
        self.lay_out();
        if let Some(i) = self.rows.iter().position(|r| *r == Row::Version(v)) {
            self.sel = i;
        }
    }

    fn unfold_version(&mut self, v: usize) {
        let key = self.version_key(v);
        self.closed.remove(&key);
        self.opened.insert(key);
        self.lay_out();
    }

    /// A stored file list GitHub cut: (listed, the commit's own count).
    fn files_cut(&self, g: usize) -> Option<(usize, Option<u64>)> {
        let oid = self.commit_oid(g)?;
        let read = self.stored.as_ref()?.files.get(oid)?;
        let Kind::Commit(i) = self.tree.groups[g].kind else {
            return None;
        };
        let total = self.list()?.commits[i].changed_files;
        let cut = !read.complete || total.is_some_and(|t| t > read.files.len() as u64);
        cut.then_some((read.files.len(), total))
    }

    /// Unfold group `g`: a listed commit reads its files the first time.
    fn unfold(&mut self, g: usize) -> Action {
        let key = self.key(g);
        self.open.insert(key);
        self.lay_out();
        match self.commit_oid(g).map(str::to_owned) {
            Some(oid) if !self.files_read(g) && !self.reading_files.contains(&oid) => {
                self.file_errors.remove(&oid);
                self.reading_files.insert(oid.clone());
                Action::Send(Command::CommitFiles {
                    id: self.pr.id.clone(),
                    oid,
                })
            }
            _ => Action::Consumed,
        }
    }

    fn fold(&mut self, g: usize) {
        let key = self.key(g);
        self.open.remove(&key);
        self.lay_out();
        if let Some(i) = self.rows.iter().position(|r| *r == Row::Group(g)) {
            self.sel = i;
        }
    }

    /// The diff of the PR, with its threads and, once known, its host
    /// ID, so its writes are offered at once.
    fn diff(&self) -> super::diff::DiffView {
        super::diff::DiffView::new(self.pr.clone(), &self.threads, self.code.clone())
            .with_node_id(self.node_id.clone())
            .with_viewer(self.me.as_deref())
    }

    fn enter(&mut self) -> Action {
        match self.rows.get(self.sel).copied() {
            Some(Row::Version(v)) => {
                if self.version_open(v) {
                    self.fold_version(v);
                } else {
                    self.unfold_version(v);
                }
                Action::Consumed
            }
            Some(Row::Commits(_) | Row::Base(_) | Row::Left(_)) => Action::Consumed,
            Some(Row::Group(g)) => {
                if self.open.contains(&self.key(g)) {
                    self.fold(g);
                    Action::Consumed
                } else {
                    self.unfold(g)
                }
            }
            Some(Row::File(g, f)) => {
                let path = &self.tree.groups[g].files[f].path;
                Action::Push(Box::new(self.diff().at_line(path, true, None)))
            }
            Some(Row::Thread(_, _, t)) => {
                let th = &self.threads[t];
                let right = th.diff_side.as_deref() != Some("LEFT");
                Action::Push(Box::new(
                    self.diff()
                        .at_line(&th.path, right, th.line)
                        .with_open_thread(&th.node_id),
                ))
            }
            // Enter on "files not read" reads them (again).
            Some(Row::Files(g)) => self.unfold(g),
            None => Action::Consumed,
        }
    }

    /// The path of the file, or of the thread's file, under the cursor.
    fn path_here(&self) -> Option<String> {
        self.path_at_cursor().map(str::to_owned)
    }

    fn path_at_cursor(&self) -> Option<&str> {
        match self.rows.get(self.sel).copied()? {
            Row::File(g, f) => Some(&self.tree.groups[g].files[f].path),
            Row::Thread(_, _, t) => Some(&self.threads[t].path),
            _ => None,
        }
    }

    /// `l`: unfold the group or file under the cursor.
    fn right(&mut self) -> Action {
        match self.rows.get(self.sel).copied() {
            Some(Row::Version(v)) => {
                self.unfold_version(v);
                Action::Consumed
            }
            Some(Row::Group(g)) => self.unfold(g),
            Some(Row::File(g, f)) => {
                let key = self.key(g);
                if let Some(folded) = self.folded.get_mut(&key) {
                    folded.remove(&self.tree.groups[g].files[f].path);
                }
                self.lay_out();
                Action::Consumed
            }
            _ => Action::Consumed,
        }
    }

    /// `h`: fold the file or group under the cursor; on a thread, its
    /// file.
    fn left(&mut self) {
        match self.rows.get(self.sel).copied() {
            Some(Row::Version(v) | Row::Commits(v)) => self.fold_version(v),
            Some(Row::Group(g)) => self.fold(g),
            Some(Row::Files(g)) => self.fold(g),
            Some(Row::Base(_) | Row::Left(_)) | None => {}
            Some(Row::File(g, f) | Row::Thread(g, f, _)) => {
                let key = self.key(g);
                let path = self.tree.groups[g].files[f].path.clone();
                if self.is_folded(&key, &path) {
                    self.fold(g);
                } else {
                    self.folded.entry(key).or_default().insert(path);
                    self.lay_out();
                    if let Some(i) = self.rows.iter().position(|r| *r == Row::File(g, f)) {
                        self.sel = i;
                    }
                }
            }
        }
    }

    /// The version under the cursor, for `c`.
    fn version_here(&self) -> Option<usize> {
        match self.rows.get(self.sel) {
            Some(Row::Version(v) | Row::Commits(v)) => Some(*v),
            _ => None,
        }
    }

    /// The versions `from` can be compared with: every other one whose
    /// head is known (a collected head cannot be read).
    fn choices(&self, from: usize) -> Vec<usize> {
        (0..self.versions().len())
            .filter(|&i| i != from && self.versions()[i].head.is_some())
            .collect()
    }

    /// `c` on a version: the picker opens on the version it last had
    /// chosen from this one (NEX-246); else on my reviewed version when it
    /// is older, else on the version before. From my reviewed version, and
    /// from the first, it opens on the newest: what changed since.
    fn open_picker(&mut self) {
        let Some(from) = self.version_here() else {
            return;
        };
        if self.versions()[from].head.is_none() {
            self.message = Some(Message::info(
                "this version's head is not available from GitHub",
            ));
            return;
        }
        let choices = self.choices(from);
        if choices.is_empty() {
            self.message = Some(Message::info("no other version to compare with"));
            return;
        }
        let mine = self.versions().iter().position(|v| v.mine);
        let want = match mine {
            Some(m) if m < from && choices.contains(&m) => Some(m),
            Some(m) if m == from => choices.last().copied().filter(|c| *c > from),
            _ => None,
        };
        let want = want
            .or_else(|| choices.iter().rev().find(|&&c| c < from).copied())
            .or_else(|| choices.last().copied());
        let versions = self.versions();
        // The kept version only, never another in its place: else the
        // documented default.
        let kept = self.picks.find_key(
            &self.version_key(from),
            choices
                .iter()
                .map(|&c| versions[c].head.as_deref().unwrap_or_default()),
        );
        let at = kept
            .or_else(|| want.and_then(|w| choices.iter().position(|&c| c == w)))
            .unwrap_or(0);
        self.picker = Some(Picker {
            from,
            choices,
            choice: Choice::at(at),
        });
    }

    /// Keys while the picker is open: it takes every key.
    fn picker_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
        use crossterm::event::KeyModifiers;
        let Some(mut p) = self.picker.take() else {
            return Action::None;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let closes = matches!(key.code, KeyCode::Enter | KeyCode::Esc)
            || (matches!(key.code, KeyCode::Char('q')) && !ctrl);
        if closes
            && let Some(i) = p.choice.of(p.choices.len())
            && let Some(head) = self
                .versions()
                .get(p.choices[i])
                .and_then(|v| v.head.clone())
        {
            let scope = self.version_key(p.from);
            self.picks.keep(scope, head, i);
        }
        match key.code {
            _ if p.choice.key(&key, p.choices.len()) => {}
            KeyCode::Enter => {
                let Some(&other) = p.choices.get(p.choice.get()) else {
                    return Action::Consumed;
                };
                return self.compare(p.from.min(other), p.from.max(other));
            }
            KeyCode::Esc => return Action::Consumed,
            KeyCode::Char('q') if !ctrl => return Action::Consumed,
            _ => {}
        }
        self.picker = Some(p);
        Action::Consumed
    }

    /// The compare of versions `older` and `newer` (places in the
    /// versions), over the tree.
    fn compare(&self, older: usize, newer: usize) -> Action {
        let versions = self.versions();
        let side = |i: usize| super::compare::Side {
            head: versions[i].head.clone().unwrap_or_default(),
            label: version_label(&versions[i]),
            version: i,
        };
        let threads = super::compare::Threads {
            threads: self.threads.clone(),
            commits_of: self.thread_commits.clone(),
            at_ms: self.detail_at_ms,
        };
        Action::Push(Box::new(super::compare::CompareView::new(
            self.pr.clone(),
            side(older),
            side(newer),
            threads,
            self.stored.clone(),
        )))
    }

    /// The filter's row at the bottom, as the lists' (NEX-159): the input
    /// while typing; else the text, how many nodes match of all, and the
    /// commits whose files it could not search.
    fn render_filter(
        &self,
        frame: &mut Frame,
        area: Rect,
        ctx: &Ctx<'_>,
        q: &super::filter_line::Literal,
    ) {
        let t = ctx.theme;
        let values = gic_core::complete::Values::default();
        if q.editing() {
            q.render_row(frame, area, t, &values, self.passing);
            return;
        }
        let mut spans = vec![Span::raw(" ")];
        spans.extend(q.chips(t, self.passing.0, self.passing.1));
        if self.unsearched > 0 && self.filtering() {
            spans.push(Span::styled(
                format!(
                    "· files of {} not read or cut ",
                    plural(self.unsearched as u64, "commit", "commits")
                ),
                t.warn,
            ));
        }
        spans.push(Span::styled("· esc clears", t.muted));
        frame.render_widget(crate::components::text::Row(Line::from(spans)), area);
    }

    fn render_picker(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, p: &Picker) {
        use ratatui::widgets::Clear;
        let t = ctx.theme;
        let versions = self.versions();
        let rows: Vec<Line<'static>> = p
            .choices
            .iter()
            .map(|&i| {
                let v = &versions[i];
                let head = v.head.as_deref().map_or("", short);
                let mut notes: Vec<String> = Vec::new();
                match v.how {
                    How::Opened => notes.push("opened".into()),
                    How::Push => notes.push("push".into()),
                    How::ForcePush => notes.push("force push".into()),
                    How::NotKnown => {}
                }
                if let Some(at) = v.pushed_at_ms {
                    notes.push(ago(ctx.now_ms, at));
                }
                if v.replaced() {
                    notes.push("replaced".into());
                }
                if v.mine {
                    notes.push("your review".into());
                }
                Line::from(vec![
                    Span::styled(format!(" {:<12}", version_label(v)), t.key),
                    Span::styled(format!("{head}  "), t.body),
                    Span::styled(notes.join(" · "), t.muted),
                ])
            })
            .collect();
        let title = format!("compare {} with", version_label(&versions[p.from]));
        let width = area.width.saturating_sub(4).min(72);
        let height = u16::try_from(rows.len().min(12) + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        let skip = skip_to(p.choice.get(), usize::from(height.saturating_sub(2)));
        let lines: Vec<Line<'static>> = rows
            .into_iter()
            .enumerate()
            .skip(skip)
            .map(|(i, l)| {
                if i == p.choice.get() {
                    super::popup::with_cursor(l, t).style(t.selected)
                } else {
                    l
                }
            })
            .collect();
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                &title,
                &[
                    ("j/k", "move"),
                    ("g/G", "ends"),
                    ("enter", "compare"),
                    ("esc/q", "close"),
                ],
            )),
            rect,
        );
        // The chosen row, for screen readers (NEX-85).
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if let Some(row) = p.choice.get().checked_sub(skip) {
            ctx.select_row(inner, row);
        }
    }

    /// The page `o` opens: a listed or gone commit, the PR's page on a
    /// base change, else the PR's Commits tab.
    fn page(&self) -> Page {
        let repo = self.pr.pr_ref.full_name.clone();
        let g = match self.rows.get(self.sel) {
            Some(Row::Group(g) | Row::Files(g) | Row::File(g, _) | Row::Thread(g, _, _)) => *g,
            // A version: its head's page; a group or a collected head:
            // the PR's commits.
            Some(Row::Version(v) | Row::Commits(v)) => {
                let v = &self.versions()[*v];
                return match (&v.head, v.number) {
                    (Some(oid), Some(_)) => Page::Commit {
                        repo,
                        oid: oid.clone(),
                    },
                    _ => Page::PrCommits {
                        repo,
                        number: self.pr.pr_ref.number,
                    },
                };
            }
            // A base change: the PR's conversation, which lists it.
            Some(Row::Base(_) | Row::Left(_)) => {
                return Page::Pr {
                    repo,
                    number: self.pr.pr_ref.number,
                    files: false,
                };
            }
            None => usize::MAX,
        };
        let oid = self.tree.groups.get(g).and_then(|grp| match &grp.kind {
            Kind::Commit(i) => self.list().map(|l| l.commits[*i].oid.clone()),
            Kind::Gone(oid) => Some(oid.clone()),
            Kind::NotKnown(_) => None,
        });
        match oid {
            Some(oid) => Page::Commit { repo, oid },
            None => Page::PrCommits {
                repo,
                number: self.pr.pr_ref.number,
            },
        }
    }

    /// The tree's age (NEX-157, NEX-228): its threads are as old as the
    /// detail. A commit list is for one head and base (NEX-382), so a
    /// detail that saw them confirms it: the tree is as old as the
    /// detail. A list for another head or base is as old as its own
    /// read: the older of the two. No age without the threads or the
    /// commits.
    fn at_ms(&self) -> Option<i64> {
        let list = self.list()?;
        let detail = self.detail_at_ms?;
        let confirmed =
            self.head.as_deref() == Some(list.head_oid.as_str()) && self.differs(list).is_none();
        Some(if confirmed {
            detail
        } else {
            detail.min(list.fetched_at_ms)
        })
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut counts = format!(
            " {} · {}",
            self.pr.pr_ref,
            match self.list() {
                Some(l) if l.complete() => plural(l.total, "commit", "commits"),
                Some(l) => format!("first {} of {} commits", l.commits.len(), l.total),
                None if self.reading => format!("reading commits{}", t.icons.ellipsis),
                None => "commits not read".to_owned(),
            }
        );
        // No detail yet: its threads are not known, never 0 (NEX-228).
        match self.detail_at_ms {
            None if self.detail_reading => {
                counts.push_str(&format!(" · reading threads{}", t.icons.ellipsis));
            }
            None => counts.push_str(" · threads not read"),
            Some(_) => counts.push_str(&format!(
                " · {}, {} open",
                plural(self.tree.threads as u64, "thread", "threads"),
                self.tree.open
            )),
        }
        if self.detail_at_ms.is_some() && (self.threads.len() as u64) < self.threads_total {
            counts.push_str(&format!(
                " (first {} of {})",
                self.threads.len(),
                self.threads_total
            ));
        }
        let mut out = vec![Line::from(vec![
            Span::styled(format!("{counts}  "), t.body),
            Span::styled(clean(&self.pr.title), t.title),
        ])];
        if let Some(l) = self.list() {
            let mut said = format!(" commits read {}", ago(ctx.now_ms, l.fetched_at_ms));
            let differs = self.differs(l);
            if differs == Some(Differs::NewerBase) {
                // Read after the detail: the detail's next read tells.
                said.push_str(" · for a newer base than the PR's detail");
                out.push(Line::styled(said, t.muted));
            } else if let Some(older) = differs {
                said.push_str(match older {
                    Differs::OlderHead => " · for an older head",
                    _ => " · for an older base",
                });
                if self.reading {
                    said.push_str(&format!(", reading again{}", t.icons.ellipsis));
                } else {
                    said.push_str(": r syncs them");
                }
                out.push(Line::styled(said, t.warn));
            } else {
                out.push(Line::styled(said, t.muted));
            }
        }
        // NEX-233: a list stored before gic read versions shows flat.
        if self.list().is_some() {
            match self.stored.as_ref().and_then(|s| s.versions.as_ref()) {
                None if self.reading => {}
                None => out.push(Line::styled(" versions not read · r syncs them", t.muted)),
                Some(v) if !v.unplaced_reviews.is_empty() => out.push(Line::styled(
                    format!(
                        " {} on commits not known",
                        plural(v.unplaced_reviews.len() as u64, "review", "reviews")
                    ),
                    t.muted,
                )),
                Some(_) => {}
            }
        }
        for e in [&self.error, &self.detail_error].into_iter().flatten() {
            out.push(super::form::failed(e, t));
        }
        out
    }

    /// `◉ 2 open` or `✓ 3`, for a node with threads.
    fn counts(threads: usize, open: usize, ctx: &Ctx<'_>) -> (String, Style) {
        let t = ctx.theme;
        let (text, open) = Self::count_text(threads, open, t.icons.ok, t.icons.pending);
        // Open threads are a fact, not a doubt (NEX-231).
        (text, if open { t.pending } else { t.muted })
    }

    /// `✓ 2` or `◉ 1 open`, and whether threads are open.
    fn count_text(threads: usize, open: usize, ok: &str, pending: &str) -> (String, bool) {
        match (threads, open) {
            (0, _) => (String::new(), false),
            (n, 0) => (format!("{ok} {n}"), false),
            (_, o) => (format!("{pending} {o} open"), true),
        }
    }

    fn fold_mark(&self, open: bool, leaf: bool, ctx: &Ctx<'_>) -> &'static str {
        let i = &ctx.theme.icons;
        if leaf {
            " "
        } else if open {
            i.unfolded
        } else {
            i.folded
        }
    }

    /// `text` then `tail` at the right end of `cols`.
    fn with_tail(
        lead: Vec<Span<'static>>,
        tail: (String, Style),
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let tail_w = width(&tail.0);
        let room = cols.saturating_sub(tail_w + if tail_w > 0 { 2 } else { 0 });
        let ell = ctx.theme.icons.ellipsis;
        // A cut row ends with the ellipsis, never with a `·` and nothing
        // after it (NEX-349): while the lead is too long, every span
        // leaves room for it.
        let cut = lead.iter().map(|s| width(&s.content)).sum::<usize>() > room;
        let keep = if cut {
            room.saturating_sub(width(ell))
        } else {
            room
        };
        let mut used = 0;
        let mut spans = Vec::new();
        for s in lead {
            let w = width(&s.content);
            if used + w <= keep {
                used += w;
                spans.push(s);
                continue;
            }
            let left = room - used;
            let sep = |s: &Span<'_>| s.content.trim() == "·";
            let shown = left.saturating_sub(width(ell));
            // No cell of the value is left: the ellipsis takes the
            // separator's place.
            if shown == 0 && spans.last().is_some_and(sep) {
                spans.pop();
                spans.push(Span::styled(format!(" {ell}"), ctx.theme.muted));
            } else if sep(&s) {
                spans.push(Span::styled(
                    format!("{}{ell}", " ".repeat(shown.min(1))),
                    s.style,
                ));
            } else {
                // Cut before the ellipsis, also when the value alone
                // would fit: more follows it.
                spans.push(Span::styled(
                    format!("{}{ell}", fit(&s.content, shown, "")),
                    s.style,
                ));
            }
            used = spans.iter().map(|s| width(&s.content)).sum();
            break;
        }
        if tail_w > 0 && cols > tail_w {
            spans.push(Span::raw(" ".repeat(cols - used - tail_w)));
            spans.push(Span::styled(tail.0, tail.1));
        }
        Line::from(spans)
    }

    /// `commit CI ✓`: the head commit's own rollup, which does not
    /// count workflows that wait for approval (NEX-89), so it may differ
    /// from the PR's CI elsewhere. Or why there is none to show.
    fn ci_span(v: &Version, ctx: &Ctx<'_>) -> Span<'static> {
        let t = ctx.theme;
        let i = &t.icons;
        match v.ci {
            None => Span::styled("no commit CI known", t.muted),
            // A superseded head can stay pending for good.
            Some(CiState::Pending) if v.replaced() => Span::styled(
                format!("commit CI {} pending (replaced)", i.pending),
                t.muted,
            ),
            Some(CiState::Success) => Span::styled(format!("commit CI {}", i.ok), t.good),
            Some(CiState::Failure) => Span::styled(format!("commit CI {}", i.bad), t.alert),
            Some(CiState::Error) => Span::styled(format!("commit CI {}", i.error), t.alert),
            Some(CiState::Pending) => Span::styled(format!("commit CI {}", i.pending), t.pending),
            Some(CiState::Expected) => Span::styled(format!("commit CI {}", i.expected), t.pending),
        }
    }

    /// Who reviewed a version, each with their last state on it.
    fn reviews_text(&self, v: &Version) -> Option<String> {
        let all = self
            .stored
            .as_ref()
            .and_then(|s| s.versions.as_ref())
            .map_or(&[][..], |x| &x.facts.reviews[..]);
        // By the account, never by its text (NEX-311): `ghost` is GitHub's
        // real user for a deleted account. Reviews with no account are not
        // known to be one person's: each keeps its own state.
        let mut last: Vec<(Option<&str>, ReviewState)> = Vec::new();
        for &r in &v.reviews {
            let r = &all[r];
            let who = r.author.as_deref();
            match last.iter_mut().find(|(w, _)| who.is_some() && *w == who) {
                Some(e) => e.1 = r.state,
                None => last.push((who, r.state)),
            }
        }
        let said: Vec<String> = last
            .iter()
            .map(|&(who, state)| {
                let who = super::text::author(who, AuthorKind::Unknown, self.me.as_deref());
                let word = match state {
                    ReviewState::Approved => "approved",
                    ReviewState::ChangesRequested => "changes requested",
                    ReviewState::Commented => "commented",
                    ReviewState::Dismissed => "dismissed",
                };
                format!("{who} {word}")
            })
            .collect();
        match (said.is_empty(), v.reviews_complete) {
            (true, true) => None,
            (true, false) => Some("reviews not known".into()),
            (false, true) => Some(said.join(", ")),
            (false, false) => Some(format!("{}; older not known", said.join(", "))),
        }
    }

    /// What version `v` changed since the numbered version before it, and
    /// that version's number (NEX-346): from a stored compare only.
    fn step(&self, v: usize) -> Option<(Step, u32)> {
        let stored = self.stored.as_ref()?;
        let vs = stored.versions.as_ref()?;
        let p = vs.previous(v)?;
        let key = (vs.versions[p].head.clone()?, vs.versions[v].head.clone()?);
        let step = self
            .compared
            .get(&key)
            .or_else(|| stored.steps.get(&key))
            .copied()
            .unwrap_or(Step::NotCompared);
        Some((step, vs.versions[p].number?))
    }

    /// `+17 −8 since v2`, `rebase only`, or why the size is not known.
    fn step_span(&self, v: usize, ctx: &Ctx<'_>) -> Option<Span<'static>> {
        let t = ctx.theme;
        let (step, p) = self.step(v)?;
        Some(match step {
            Step::NotCompared => Span::styled(format!("not compared with v{p}"), t.muted),
            Step::RebaseOnly => Span::styled("rebase only".to_owned(), t.notable),
            Step::NotKnown => Span::styled(format!("size since v{p} not known"), t.muted),
            Step::NewBase { files } => Span::styled(
                format!(
                    "{} changed since v{p}, new base",
                    plural(files as u64, "file", "files")
                ),
                t.muted,
            ),
            Step::Size { files: 0, .. } => {
                Span::styled(format!("no file changed since v{p}"), t.muted)
            }
            Step::Size {
                additions,
                deletions,
                not_counted,
                ..
            } => {
                let mut text = format!("+{additions} {}{deletions} since v{p}", t.icons.minus);
                if not_counted > 0 {
                    text.push_str(&format!(
                        ", {} not counted",
                        plural(not_counted as u64, "file", "files")
                    ));
                }
                Span::styled(text, t.muted)
            }
        })
    }

    fn version_line(&self, v: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let versions = self.versions();
        let ver = &versions[v];
        // While `/` filters, every node shows what matches under it.
        let open = self.filtering() || self.version_open(v);
        let mark = self.fold_mark(open, false, ctx);
        let groups = &self.version_groups[v];
        let threads = groups.iter().map(|&g| self.tree.groups[g].threads).sum();
        let open_threads = groups.iter().map(|&g| self.tree.groups[g].open).sum();
        let tail = Self::counts(threads, open_threads, ctx);
        let mut lead = vec![Span::raw(format!(" {mark} "))];
        let sep = || Span::styled(" · ", t.muted);
        let mut parts: Vec<Span<'static>> = Vec::new();
        match ver.number {
            Some(n) => {
                lead.push(Span::styled(format!("v{n} "), t.body));
                if let Some(h) = &ver.head {
                    lead.push(Span::styled(format!("{} ", short(h)), t.body));
                }
                let how = match ver.how {
                    How::Opened => Some("opened"),
                    How::Push => Some("push"),
                    How::ForcePush => Some("force push"),
                    How::NotKnown => None,
                };
                parts.extend(how.map(|h| Span::styled(h.to_owned(), t.muted)));
                if let Some(who) = &ver.pusher {
                    let who =
                        super::text::author(Some(who), AuthorKind::Unknown, self.me.as_deref());
                    parts.push(Span::styled(who, t.muted));
                }
                if let Some(at) = ver.pushed_at_ms {
                    parts.push(Span::styled(ago(ctx.now_ms, at), t.muted));
                }
            }
            // A group: after which version, when one came before it.
            None => {
                if let Some(a) = ver.after {
                    lead.push(Span::styled(format!("after v{a}"), t.body));
                    lead.push(sep());
                }
            }
        }
        parts.push(match &ver.commits {
            Commits::Listed(r) => {
                Span::styled(plural(r.len() as u64, "commit", "commits"), t.muted)
            }
            Commits::NotListed => Span::styled("replaced".to_owned(), t.warn),
            Commits::Collected => Span::styled("collected".to_owned(), t.warn),
        });
        if ver.number.is_none() {
            parts.push(Span::styled("push boundaries not known".to_owned(), t.warn));
        }
        // Before CI and the reviews, which can be long: the row cuts its
        // end.
        if ver.mine {
            parts.push(Span::styled("your review".to_owned(), t.body));
        }
        match ver.new {
            Some(true) => parts.push(Span::styled("new".to_owned(), t.new)),
            None if versions.iter().any(|x| x.new.is_some()) => {
                parts.push(Span::styled("may be new".to_owned(), t.muted));
            }
            _ => {}
        }
        // Its size since the version before, from a stored compare
        // (NEX-346); after "your review" and "new", before CI.
        parts.extend(self.step_span(v, ctx));
        parts.push(Self::ci_span(ver, ctx));
        if let Some(r) = self.reviews_text(ver) {
            parts.push(Span::styled(r, t.muted));
        }
        // A replaced head's headline comes last: a narrow row cuts it,
        // not the push facts (NEX-348).
        if let Some(h) = ver.headline.as_deref().filter(|_| ver.number.is_some()) {
            parts.push(Span::raw(clean(h)));
        }
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                lead.push(sep());
            }
            lead.push(p);
        }
        Self::with_tail(lead, tail, cols, ctx)
    }

    /// `── base changed from main to hook-impl · 2h ago ──` (NEX-401):
    /// the names GitHub gave, in the tree's rule. A name not stored is
    /// left out, never made up. Long names share the room left by the
    /// words and the age, each cut in the middle: both names and the
    /// age always show.
    fn base_line(&self, e: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let (rule, ell) = (t.icons.rule, t.icons.ellipsis);
        let Some(event) = self.events().get(e) else {
            return Line::default();
        };
        let lead = format!("   {rule}{rule} ");
        // GitHub's own base change when the old base merged (NEX-428).
        let what = if event.automatic {
            "base changed automatically"
        } else {
            "base changed"
        };
        let age = ago(ctx.now_ms, event.at_ms);
        let names: Vec<(&str, String)> = [(" from ", &event.from_ref), (" to ", &event.to_ref)]
            .into_iter()
            .filter_map(|(word, name)| Some((word, clean(name.as_deref()?))))
            .collect();
        let fixed = width(&lead)
            + width(what)
            + names.iter().map(|(w, _)| width(w)).sum::<usize>()
            + width(" · ")
            + width(&age);
        let rooms = share(
            cols.saturating_sub(fixed),
            &names.iter().map(|(_, n)| width(n)).collect::<Vec<_>>(),
        );
        let mut spans = vec![
            Span::styled(lead, t.rule),
            Span::styled(what.to_owned(), t.muted),
        ];
        for ((word, name), room) in names.into_iter().zip(rooms) {
            spans.push(Span::styled(word.to_owned(), t.muted));
            spans.push(Span::styled(fit_middle(&name, room, ell), t.body));
        }
        spans.push(Span::styled(" · ".to_owned(), t.muted));
        let used: usize = spans.iter().map(|s| width(&s.content)).sum();
        if used + width(&age) > cols {
            // Too narrow even for the words: the age keeps its room.
            spans.pop();
            return Self::with_tail(spans, (age, t.muted), cols, ctx);
        }
        spans.push(Span::styled(age, t.muted));
        let mut line = Line::from(spans);
        let used = super::text::line_width(&line);
        if used + 2 <= cols {
            line.spans.push(Span::styled(
                format!(" {}", rule.repeat(cols - used - 1)),
                t.rule,
            ));
        }
        line
    }

    /// Under a base change, which commits left the PR with it, from two
    /// whole stored reads (NEX-427):
    /// `3c85595 left with the base change: now in hook-impl`. At most
    /// `LEFT_SHOWN` oids, then `+N`. With no such reads: not known,
    /// never none.
    fn left_line(&self, e: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(event) = self.events().get(e) else {
            return Line::default();
        };
        let mut spans = vec![Span::raw("      ")];
        match self.stored.as_ref().and_then(|s| s.left.get(&event.id)) {
            None => spans.push(Span::styled(
                format!("commits that left with the base change: {NOT_KNOWN}"),
                t.muted,
            )),
            Some(oids) if oids.is_empty() => {
                spans.push(Span::styled("no commit left with the base change", t.muted));
            }
            Some(oids) => {
                for (i, oid) in oids.iter().take(LEFT_SHOWN).enumerate() {
                    let gap = if i > 0 { " " } else { "" };
                    spans.push(Span::styled(format!("{gap}{}", short(oid)), t.body));
                }
                if oids.len() > LEFT_SHOWN {
                    let more = format!(" +{}", oids.len() - LEFT_SHOWN);
                    spans.push(Span::styled(more, t.muted));
                }
                spans.push(Span::styled(" left with the base change", t.muted));
                // The name GitHub gave, cleaned and cut in the middle.
                if let Some(to) = event.to_ref.as_deref() {
                    let word = ": now in ";
                    let used: usize = spans.iter().map(|s| width(&s.content)).sum();
                    let room = cols.saturating_sub(used + width(word));
                    spans.push(Span::styled(word, t.muted));
                    spans.push(Span::styled(fit_middle(to, room, t.icons.ellipsis), t.body));
                }
            }
        }
        fit_line(Line::from(spans), cols, t.icons.ellipsis)
    }

    fn line(&self, row: Row, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        match row {
            Row::Version(v) => self.version_line(v, cols, ctx),
            Row::Base(e) => self.base_line(e, cols, ctx),
            Row::Left(e) => self.left_line(e, cols, ctx),
            Row::Commits(v) => {
                let text = match self.versions()[v].commits {
                    Commits::Collected => {
                        "commits not available from GitHub (collected after a force push)"
                    }
                    _ => "head no longer in the PR (replaced by a force push)",
                };
                Line::styled(fit(&format!("     {text}"), cols, t.icons.ellipsis), t.warn)
            }
            Row::Group(g) => {
                let group = &self.tree.groups[g];
                let open = self.filtering() || self.open.contains(&self.key(g));
                let mark = self.fold_mark(open, false, ctx);
                let tail = Self::counts(group.threads, group.open, ctx);
                let pad = self.pad(g);
                let lead = match &group.kind {
                    Kind::Commit(i) => {
                        let Some(c) = self.list().map(|l| &l.commits[*i]) else {
                            return Line::default();
                        };
                        let at = c.authored_at_ms.unwrap_or(c.committed_at_ms);
                        // Columns, as landed's (NEX-288): the title takes
                        // the rest, so its end and the values line up.
                        let w = Columns::new(cols, pad.len(), self.widths);
                        let ell = t.icons.ellipsis;
                        let mut lead = vec![
                            Span::raw(format!(" {pad}{mark} ")),
                            Span::styled(format!("{:>3} ", i + 1), t.muted),
                            Span::styled(format!("{} ", short(&c.oid)), t.body),
                        ];
                        if w.title > 0 {
                            lead.push(Span::raw(cell(&c.headline, w.title, ell)));
                        }
                        if w.author > 0 {
                            let (login, kind, me) = self.author(c);
                            let who = super::text::author_cell(login, kind, me, w.author - 1, t);
                            lead.extend(who.map(|s| Span::styled(s.content, t.muted)));
                            lead.push(Span::raw(" "));
                        }
                        for (cells, text) in [
                            (w.age, ago(ctx.now_ms, at)),
                            (w.size, Self::size(c, t.icons.minus)),
                            (w.files, Self::files(c, t.icons.unknown)),
                        ] {
                            if cells > 0 {
                                lead.push(Span::styled(cell(&text, cells, ell), t.muted));
                            }
                        }
                        lead
                    }
                    Kind::Gone(oid) => vec![
                        Span::raw(format!(" {pad}{mark}     ")),
                        Span::styled(format!("{} ", short(oid)), t.body),
                        Span::styled(
                            "no longer in the PR (force push or rebase)".to_owned(),
                            t.warn,
                        ),
                    ],
                    Kind::NotKnown(u) => vec![
                        Span::raw(format!(" {pad}{mark}     ")),
                        Span::styled(format!("commit not known: {}", u.why()), t.warn),
                    ],
                };
                Self::with_tail(lead, tail, cols, ctx)
            }
            Row::Files(g) => {
                let oid = self.commit_oid(g).unwrap_or_default();
                let (text, style) = if self.reading_files.contains(oid) {
                    (format!("reading files{}", t.icons.ellipsis), t.muted)
                } else if let Some(e) = self.file_errors.get(oid) {
                    (
                        format!(
                            "{} reading files failed: {} · enter tries again",
                            t.icons.bad,
                            clean(e)
                        ),
                        t.alert,
                    )
                } else if let Some((listed, total)) = self.files_cut(g) {
                    (
                        match total {
                            Some(n) => format!("first {listed} of {n} files"),
                            None => format!("first {listed} files; GitHub lists no more"),
                        },
                        t.warn,
                    )
                } else {
                    ("files not read · enter reads them".to_owned(), t.muted)
                };
                Line::styled(
                    fit(
                        &format!("        {}{text}", self.pad(g)),
                        cols,
                        t.icons.ellipsis,
                    ),
                    style,
                )
            }
            Row::File(g, f) => {
                let key = self.key(g);
                let node = &self.tree.groups[g].files[f];
                let open = self.filtering() || !self.is_folded(&key, &node.path);
                let mark = self.fold_mark(open, node.threads.is_empty(), ctx);
                let tail = Self::counts(node.threads.len(), node.open, ctx);
                let file = node.file.and_then(|i| {
                    let oid = self.commit_oid(g)?;
                    self.stored.as_ref()?.files.get(oid)?.files.get(i)
                });
                let note = match (file, self.files_read(g)) {
                    (Some(f), _) => Span::styled(
                        match f.lines {
                            Some(l) => format!(
                                "  {} +{} {}{}",
                                f.status.letter(),
                                l.additions,
                                t.icons.minus,
                                l.deletions
                            ),
                            // A binary, or a diff too large: not "no change".
                            None => format!("  {} no count from GitHub", f.status.letter()),
                        },
                        t.muted,
                    ),
                    // A list GitHub cut says nothing about the rest.
                    (None, true) => match self.files_cut(g) {
                        Some((listed, _)) => {
                            let first = plural(listed as u64, "file", "files");
                            Span::styled(format!("  not in the first {first}"), t.warn)
                        }
                        None => Span::styled("  not changed in this commit".to_owned(), t.muted),
                    },
                    (None, false) => Span::raw(""),
                };
                let pad = self.pad(g);
                let room =
                    cols.saturating_sub(9 + pad.len() + width(&note.content) + width(&tail.0) + 2);
                let path = fit_middle(&clean(&node.path), room.max(8), t.icons.ellipsis);
                Self::with_tail(
                    vec![
                        Span::raw(format!("     {pad}{mark} ")),
                        Span::raw(path),
                        note,
                    ],
                    tail,
                    cols,
                    ctx,
                )
            }
            Row::Thread(g, _, i) => {
                let th = &self.threads[i];
                let first = th.comments.first();
                let who = author_of(first, ctx.me);
                let at = first.map_or(String::new(), |c| {
                    format!(" · {}", ago(ctx.now_ms, c.sent_at_ms()))
                });
                // As the diff's thread row (NEX-205): the first line with
                // words; a code fence (a suggestion) says nothing alone.
                // Only the part the row can show is cleaned and measured
                // (NEX-146): a line can be megabytes long.
                let words = match first {
                    Some(c) if c.minimized == Some(true) => "hidden by GitHub".to_owned(),
                    Some(c) => c
                        .body
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty() && !l.starts_with("```"))
                        .map_or_else(String::new, |l| clean(visible(l, 0, cols))),
                    None => String::new(),
                };
                let place = th
                    .line
                    .or(th.original_line)
                    .map_or(String::new(), |l| format!(":{l}"));
                let (mark, style) = if th.is_resolved {
                    (t.icons.ok, t.muted)
                } else {
                    (t.icons.pending, t.pending)
                };
                let mut notes = Vec::new();
                if th.is_resolved {
                    notes.push("resolved");
                }
                if th.is_outdated {
                    notes.push("outdated");
                }
                let notes = if notes.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", notes.join(", "))
                };
                let replies = th.comments_total.saturating_sub(1);
                let replies = if replies > 0 {
                    format!(" · {}", plural(replies, "reply", "replies"))
                } else {
                    String::new()
                };
                Self::with_tail(
                    vec![
                        Span::raw(format!("         {}", self.pad(g))),
                        Span::styled(mark, style),
                        Span::styled(format!(" {place} "), t.muted),
                        Span::raw(who),
                        Span::styled(format!("{at}{replies}{notes}  "), t.muted),
                        Span::styled(
                            words,
                            if th.is_resolved {
                                t.muted
                            } else {
                                Style::default()
                            },
                        ),
                    ],
                    (String::new(), t.muted),
                    cols,
                    ctx,
                )
            }
        }
    }
}

impl Component for XrayView {
    fn has_authors(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        NAME
    }

    /// NEX-291: the commits and versions stored, and the threads with
    /// how many are open. No detail yet: threads not known, never 0.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let commits = match self.list() {
            Some(l) if l.complete() => l.total.to_string(),
            Some(l) => format!("{} of {}", l.commits.len(), l.total),
            None => NOT_KNOWN.to_owned(),
        };
        // A group of commits whose pushes are not known has no number
        // (a cut event list, commits out of order): versions are counted
        // only by number, and an unnumbered group adds a `?`.
        let versions = match self.stored.as_ref().and_then(|s| s.versions.as_ref()) {
            Some(v) if self.list().is_some() => {
                let numbered = v.versions.iter().filter(|v| v.number.is_some()).count();
                match (numbered, numbered < v.versions.len()) {
                    (0, _) => NOT_KNOWN.to_owned(),
                    (n, false) => n.to_string(),
                    (n, true) => format!("{n} + ?"),
                }
            }
            _ => NOT_KNOWN.to_owned(),
        };
        let threads = match self.detail_at_ms {
            None => NOT_KNOWN.to_owned(),
            Some(_) if (self.threads.len() as u64) < self.threads_total => format!(
                "{} of {}, {} open",
                self.threads.len(),
                self.threads_total,
                self.tree.open
            ),
            Some(_) => format!("{}, {} open", self.tree.threads, self.tree.open),
        };
        vec![
            // As the header's warning: the list is for an older head or
            // base.
            Fact::new("commits", commits)
                .old(
                    self.list()
                        .and_then(|l| self.differs(l))
                        .and_then(|d| match d {
                            Differs::OlderHead => Some("old head"),
                            Differs::OlderBase => Some("old base"),
                            Differs::NewerBase => None,
                        }),
                )
                .rest_on_screen(),
            Fact::new("versions", versions),
            // The header counts the open ones too.
            Fact::new("threads", threads).rest_on_screen(),
        ]
    }

    /// "x-ray" (one name everywhere, founder 2026-11-02, NEX-278), with
    /// the PR's number unless the step before names it (NEX-282).
    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::of_pr("x-ray", &self.pr.id))
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Xray {
            id: self.pr.id.clone(),
            refresh: false,
        })
    }

    /// Its head follow-up keeps it fresh while hidden. The app reads it
    /// again only when a view of another PR left (`App::kept_pr`): that
    /// PR's `Open` dropped the follow-up.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn on_leave(&self) -> Option<Command> {
        Some(Command::XrayLeft(self.pr.id.clone()))
    }

    /// A compare `:xray compare` asked for must not open over this view
    /// after another view was on top (NEX-345).
    fn came_back(&mut self) {
        self.comparing = None;
        self.then = None;
    }

    fn subject(&self) -> Subject<'_> {
        Subject {
            path: self
                .path_at_cursor()
                .map(|p| (self.pr.pr_ref.full_name.as_str(), p)),
            ..Subject::of_pr(&self.pr)
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    /// The `c` picker takes every key (NEX-257): the header offers none
    /// of the view's or the global ones under it.
    fn typing(&self) -> bool {
        self.picker.is_some() || self.editing()
    }

    /// The picker is a menu: no input line. The filter has one.
    fn has_input(&self) -> bool {
        self.picker.is_none() && self.editing()
    }

    fn typing_hints(&self) -> Option<&'static [Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing() && self.picker.is_none())
            .map(super::filter_line::FilterLine::typing_hints)
    }

    fn available(&self, index: usize) -> bool {
        if self.picker.is_some() {
            return false;
        }
        match index {
            MOVE | ENDS => !self.rows.is_empty(),
            // While `/` filters, the folds wait (NEX-389): Enter opens a
            // file or a thread, or reads a commit's files.
            FOLD => !self.rows.is_empty() && !self.filtering(),
            ENTER => {
                !self.rows.is_empty()
                    && !(self.filtering()
                        && matches!(
                            self.rows.get(self.sel),
                            Some(Row::Version(_) | Row::Group(_) | Row::Commits(_))
                        ))
                    // A base change opens nothing (NEX-401), nor what
                    // left with it (NEX-427).
                    && !matches!(self.rows.get(self.sel), Some(Row::Base(_) | Row::Left(_)))
            }
            CLEAR => self.query.is_some(),
            // A version with a known head and another to compare it
            // with (NEX-280).
            COMPARE => self.version_here().is_some_and(|v| {
                self.versions()[v].head.is_some()
                    && self
                        .versions()
                        .iter()
                        .enumerate()
                        .any(|(i, o)| i != v && o.head.is_some())
            }),
            PATH => self.path_here().is_some(),
            _ => true,
        }
    }

    /// `c` on a version it cannot compare says why.
    fn answers(&self, index: usize) -> bool {
        index == COMPARE && self.picker.is_none() && self.version_here().is_some()
    }

    /// `c` keeps its cell on every row while two versions can be
    /// compared, and `T` while a row has a file (NEX-349): the keys after
    /// them never move as the cursor moves.
    fn reserved(&self, index: usize) -> bool {
        if self.picker.is_some() {
            return false;
        }
        match index {
            COMPARE => self.versions().iter().filter(|v| v.head.is_some()).count() > 1,
            PATH => self
                .rows
                .iter()
                .any(|r| matches!(r, Row::File(..) | Row::Thread(..))),
            // While `/` filters, Enter opens files and threads; else it
            // acts on every row but a base change (NEX-401).
            ENTER if self.filtering() => self
                .rows
                .iter()
                .any(|r| matches!(r, Row::File(..) | Row::Thread(..) | Row::Files(_))),
            ENTER => self
                .rows
                .iter()
                .any(|r| !matches!(r, Row::Base(_) | Row::Left(_))),
            _ => false,
        }
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let threads_unread = self.list().is_some() && self.detail_at_ms.is_none();
        Fresh {
            at_ms: self.at_ms(),
            reading: self.reading || self.detail_reading,
            connecting: false,
            failed: if self.error.is_some() {
                Some(super::status::READ_FAILED)
            } else {
                self.detail_error
                    .as_ref()
                    .map(|_| super::status::SYNC_FAILED)
            },
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: None,
            no_age: threads_unread.then_some("threads not read"),
            no_age_short: threads_unread.then_some("threads not read"),
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let last = self.rows.len().saturating_sub(1);
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(last),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = last,
            (PAGE, KeyCode::PageUp) => self.sel = self.sel.saturating_sub(self.page.get()),
            (PAGE, _) => self.sel = (self.sel + self.page.get()).min(last),
            (ENTER, _) => return self.enter(),
            (FOLD, KeyCode::Char('l') | KeyCode::Right) => return self.right(),
            (FOLD, _) => self.left(),
            (READ, _) => {
                self.reading = true;
                return Action::Send(Command::Xray {
                    id: self.pr.id.clone(),
                    refresh: true,
                });
            }
            (BROWSE, _) => return Action::Send(Command::Browse(self.page())),
            (COMPARE, _) => self.open_picker(),
            (FILTER, _) => self
                .query
                .get_or_insert_with(super::filter_line::FilterLine::new)
                .edit(),
            (CLEAR, _) => self.clear(),
            (PATH, _) => {
                let Some(path) = self.path_here() else {
                    return Action::Consumed;
                };
                return gic_core::xray::path::Ask::new(&self.pr.pr_ref.full_name, &path, None)
                    .map_or(Action::Consumed, |ask| {
                        Action::Push(Box::new(super::xray_path::PathView::new(ask)))
                    });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.key(key, &gic_core::complete::Values::default());
                self.filter_step(step)
            }
            None => crate::keys::dispatch(self, key),
        }
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.picker.is_some() {
            return Action::Consumed;
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.paste(text);
                self.filter_step(step)
            }
            None => Action::None,
        }
    }

    fn take_action(&mut self) -> Option<Action> {
        self.then.take()
    }

    fn take_message(&mut self) -> Option<Message> {
        self.message.take()
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(p) = &self.picker {
            self.render_picker(frame, area, ctx, p);
        }
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Account { label, .. } => {
                self.me = Some(super::text::login_of(label).to_owned());
            }
            Update::Pr(pr) if pr.summary.id == self.pr.id => {
                let before = self.cursor_key();
                self.pr = pr.summary.clone();
                self.node_id = Some(pr.node_id.clone());
                if let Some(h) = pr.summary.details.as_ref().and_then(|d| d.head_sha.clone()) {
                    self.head = Some(h);
                }
                if let Some(d) = &pr.detail {
                    self.take_detail(d, &pr.code);
                }
                self.detail_error = None;
                self.rebuild(before);
            }
            Update::PrMissing(id) if *id == self.pr.id => {
                self.reading = false;
                self.error = Some("the PR is not in this account's cache".into());
            }
            Update::DetailFailed { id, message, .. } if *id == self.pr.id => {
                self.detail_error = Some(format!("reading the PR failed: {message}"));
            }
            Update::Reading(r) => self.detail_reading = r.pr.as_ref() == Some(&self.pr.id),
            Update::Xray {
                id,
                stored,
                reading,
                files_of,
            } if *id == self.pr.id => {
                let before = self.cursor_key();
                self.reading = *reading;
                // Only an answer to the commits' read clears its error: a
                // commit's files say nothing about it.
                if files_of.is_none() && !*reading {
                    self.error = None;
                }
                self.reading_files
                    .retain(|oid| !stored.files.contains_key(oid));
                // The picker names versions by place: new versions close it.
                let old = self.stored.as_ref().and_then(|s| s.versions.as_ref());
                if old != stored.versions.as_ref() {
                    self.picker = None;
                }
                self.stored = Some(Arc::clone(stored));
                self.rebuild(before);
                if !*reading && files_of.is_none() {
                    self.open_asked(true);
                }
            }
            // A compare read or counted while this view lives (NEX-346).
            Update::Compare {
                id,
                a,
                b,
                compare: Some(c),
                ..
            } if *id == self.pr.id => {
                self.compared.insert((a.clone(), b.clone()), Step::of(c));
            }
            Update::XrayFailed { id, oid, message } if *id == self.pr.id => match oid {
                Some(oid) => {
                    self.reading_files.remove(oid);
                    self.file_errors.insert(oid.clone(), message.clone());
                    self.lay_out();
                }
                None => {
                    self.reading = false;
                    self.error = Some(format!("reading the commits failed: {message}"));
                    // What is stored still names the versions.
                    self.open_asked(false);
                }
            },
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
        let t = ctx.theme;
        let body = match &self.query {
            Some(q) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                self.render_filter(frame, row, ctx, q);
                body
            }
            _ => body,
        };
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        if height > 0 && self.rows.is_empty() && self.filtering() {
            let text = self.query.as_ref().map_or("", |q| q.text());
            let line = super::form::no_match("row", text, "", &[], t);
            super::form::draw(frame, body, vec![line]);
        }
        if height == 0 || self.rows.is_empty() {
            return;
        }
        let sel = self.sel.min(self.rows.len() - 1);
        // No empty rows at the end while rows above are hidden.
        let mut top_row = self.top.get().min(self.rows.len().saturating_sub(height));
        if sel < top_row {
            top_row = sel;
        } else if sel >= top_row + height {
            top_row = sel + 1 - height;
        }
        self.top.set(top_row);
        let end = (top_row + height).min(self.rows.len());
        let lines: Vec<Line<'static>> = (top_row..end)
            .map(|i| {
                let line = self.line(self.rows[i], cols, ctx);
                if i == sel {
                    // The cursor in the first cell, as in the list (NEX-259).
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
