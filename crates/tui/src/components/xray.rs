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
//! lists says why under it, with the threads written on its head. A
//! list stored before ngt read versions shows the commits flat and says
//! so.

use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::cache::{PrSummary, ThreadRecord};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_core::xray::versions::{CiState, Commits, How, ReviewState, Version};
use ngt_core::xray::{Kind, Stored, Tree, Unknown};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::status::{Fresh, count as plural};
use super::text::{clean, fit, fit_middle, visible, width, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

pub const NAME: &str = "PR tree";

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
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "unfold, or open in the PR's diff",
        priority: 1,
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
        priority: 2,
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
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 3,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 4,
    },
    crate::keys::COPY,
];

const MOVE: usize = 0;
const ENTER: usize = 1;
const FOLD: usize = 2;
const ENDS: usize = 3;
const READ: usize = 4;
const BROWSE: usize = 5;

/// A group, by what it is: keys that outlive a new tree.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum GroupKey {
    Commit(String),
    Gone(String),
    NotKnown(Unknown),
    /// A version, by `version_key`.
    Version(String),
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
}

pub struct XrayView {
    pr: PrSummary,
    /// From the PR's detail: its threads and the commit of each.
    threads: Vec<ThreadRecord>,
    thread_commits: BTreeMap<String, Option<String>>,
    threads_total: u64,
    detail_at_ms: Option<i64>,
    /// The PR's head, as the detail or the list row last said.
    head: Option<String>,
    /// The PR's host ID, once its view came: a diff opened from here
    /// offers writes with it (NEX-231).
    node_id: Option<String>,
    stored: Option<Arc<Stored>>,
    tree: Tree,
    /// Groups the user unfolded, and files the user folded.
    open: HashSet<GroupKey>,
    folded: HashMap<GroupKey, HashSet<String>>,
    /// Versions the user folded, by `version_key`; versions start open.
    closed: HashSet<String>,
    /// The groups under each version, and whether a group is under one.
    version_groups: Vec<Vec<usize>>,
    nested: Vec<bool>,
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
}

impl XrayView {
    /// `threads`: the PR's detail, when the opener has it; the session
    /// sends it again on open.
    pub fn new(pr: PrSummary, detail: Option<&ngt_core::cache::PrDetailView>) -> Self {
        let head = pr.details.as_ref().and_then(|d| d.head_sha.clone());
        let mut v = Self {
            pr,
            threads: Vec::new(),
            thread_commits: BTreeMap::new(),
            threads_total: 0,
            detail_at_ms: None,
            head,
            node_id: None,
            stored: None,
            tree: Tree::build(&[], &BTreeMap::new(), None, &BTreeMap::new(), None),
            open: HashSet::new(),
            folded: HashMap::new(),
            closed: HashSet::new(),
            version_groups: Vec::new(),
            nested: Vec::new(),
            reading_files: HashSet::new(),
            file_errors: HashMap::new(),
            reading: true,
            detail_reading: false,
            error: None,
            detail_error: None,
            rows: Vec::new(),
            sel: 0,
            top: Cell::new(0),
        };
        if let Some(d) = detail {
            v.take_detail(d);
        }
        v.build();
        v
    }

    /// The PR's host ID, when the opener knows it (the PR view).
    pub fn with_node_id(mut self, node_id: Option<String>) -> Self {
        self.node_id = node_id;
        self
    }

    fn take_detail(&mut self, d: &ngt_core::cache::PrDetailView) {
        self.threads = d.threads.clone();
        self.thread_commits = d.thread_commits.clone();
        self.threads_total = d.threads_total;
        self.detail_at_ms = Some(d.fetched_at_ms);
        if d.head_sha.is_some() {
            self.head = d.head_sha.clone();
        }
    }

    fn list(&self) -> Option<&ngt_core::xray::CommitList> {
        self.stored.as_ref().and_then(|s| s.commits.as_ref())
    }

    fn versions(&self) -> &[Version] {
        self.stored
            .as_ref()
            .and_then(|s| s.versions.as_ref())
            .map_or(&[][..], |v| &v.versions[..])
    }

    /// A version's key: its head, or its place for a collected head.
    fn version_key(&self, v: usize) -> String {
        match &self.versions()[v].head {
            Some(h) => h.clone(),
            None => format!("collected {v}"),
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
        }
    }

    /// The user folded file `path` of group `key`.
    fn is_folded(&self, key: &GroupKey, path: &str) -> bool {
        self.folded.get(key).is_some_and(|f| f.contains(path))
    }

    /// Build the tree and its rows again; the cursor stays on its node.
    fn build(&mut self) {
        let before = self.rows.get(self.sel).map(|r| self.row_key(*r));
        let empty = BTreeMap::new();
        let files = self.stored.as_ref().map_or(&empty, |s| &s.files);
        self.tree = Tree::build(
            &self.threads,
            &self.thread_commits,
            self.list(),
            files,
            self.head.as_deref(),
        );
        self.place_versions();
        self.lay_out();
        if let Some(key) = before
            && let Some(i) = (0..self.rows.len()).find(|&i| self.row_is(self.rows[i], &key))
        {
            self.sel = i;
        }
        self.sel = self.sel.min(self.rows.len().saturating_sub(1));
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
        }
    }

    /// The rows of the tree as folded now: each version with its groups,
    /// then the groups under no version.
    fn lay_out(&mut self) {
        let mut rows = Vec::new();
        for v in 0..self.versions().len() {
            rows.push(Row::Version(v));
            if self.closed.contains(&self.version_key(v)) {
                continue;
            }
            if self.versions()[v].replaced() {
                rows.push(Row::Commits(v));
            }
            for &g in &self.version_groups[v] {
                self.group_rows(g, &mut rows);
            }
        }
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
        self.closed.insert(key);
        self.lay_out();
        if let Some(i) = self.rows.iter().position(|r| *r == Row::Version(v)) {
            self.sel = i;
        }
    }

    fn unfold_version(&mut self, v: usize) {
        let key = self.version_key(v);
        self.closed.remove(&key);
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
        super::diff::DiffView::new(self.pr.clone(), &self.threads)
            .with_node_id(self.node_id.clone())
    }

    fn enter(&mut self) -> Action {
        match self.rows.get(self.sel).copied() {
            Some(Row::Version(v)) => {
                if self.closed.contains(&self.version_key(v)) {
                    self.unfold_version(v);
                } else {
                    self.fold_version(v);
                }
                Action::Consumed
            }
            Some(Row::Commits(_)) => Action::Consumed,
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
            None => {}
        }
    }

    /// The page `o` opens: a listed or gone commit, else the PR's Commits
    /// tab.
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
    /// detail. A commit list is for one head, so a detail that saw that
    /// head confirms it: the tree is as old as the detail. A list for
    /// another head is as old as its own read: the older of the two. No
    /// age without the threads or the commits.
    fn at_ms(&self) -> Option<i64> {
        let list = self.list()?;
        let detail = self.detail_at_ms?;
        Some(if self.head.as_deref() == Some(list.head_oid.as_str()) {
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
            Span::styled(counts, t.title),
            Span::styled(format!("  {}", clean(&self.pr.title)), Style::default()),
        ])];
        if let Some(l) = self.list() {
            let mut said = format!(" commits read {}", ago(ctx.now_ms, l.fetched_at_ms));
            if self.head.as_deref().is_some_and(|h| h != l.head_oid) {
                said.push_str(" · for an older head");
                if self.reading {
                    said.push_str(&format!(", reading again{}", t.icons.ellipsis));
                } else {
                    said.push_str(": r reads them again");
                }
                out.push(Line::styled(said, t.warn));
            } else {
                out.push(Line::styled(said, t.dim));
            }
        }
        // NEX-233: a list stored before ngt read versions shows flat.
        if self.list().is_some() {
            match self.stored.as_ref().and_then(|s| s.versions.as_ref()) {
                None if self.reading => {}
                None => out.push(Line::styled(" versions not read · r reads them", t.dim)),
                Some(v) if !v.unplaced_reviews.is_empty() => out.push(Line::styled(
                    format!(
                        " {} on commits not known",
                        plural(v.unplaced_reviews.len() as u64, "review", "reviews")
                    ),
                    t.dim,
                )),
                Some(_) => {}
            }
        }
        for e in [&self.error, &self.detail_error].into_iter().flatten() {
            out.push(Line::styled(
                format!(" {} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        out
    }

    /// `◉ 2 open` or `✓ 3`, for a node with threads.
    fn counts(threads: usize, open: usize, ctx: &Ctx<'_>) -> (String, Style) {
        let t = ctx.theme;
        match (threads, open) {
            (0, _) => (String::new(), t.dim),
            (n, 0) => (format!("{} {n}", t.icons.ok), t.dim),
            // Open threads are a fact, not a doubt (NEX-231).
            (_, o) => (format!("{} {o} open", t.icons.pending), t.pending),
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

    /// `commit CI ✓`: the head commit's own rollup, which does not
    /// count workflows that wait for approval (NEX-89), so it may differ
    /// from the PR's CI elsewhere. Or why there is none to show.
    fn ci_span(v: &Version, ctx: &Ctx<'_>) -> Span<'static> {
        let t = ctx.theme;
        let i = &t.icons;
        match v.ci {
            None => Span::styled("no commit CI known", t.dim),
            // A superseded head can stay pending for good.
            Some(CiState::Pending) if v.replaced() => {
                Span::styled(format!("commit CI {} pending (replaced)", i.pending), t.dim)
            }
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
        let mut last: Vec<(String, ReviewState)> = Vec::new();
        for &r in &v.reviews {
            let r = &all[r];
            let who = r
                .author
                .as_deref()
                .map_or_else(|| "ghost".to_owned(), clean);
            match last.iter_mut().find(|(w, _)| *w == who) {
                Some(e) => e.1 = r.state,
                None => last.push((who, r.state)),
            }
        }
        let said: Vec<String> = last
            .iter()
            .map(|(who, state)| {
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

    fn version_line(&self, v: usize, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let versions = self.versions();
        let ver = &versions[v];
        let open = !self.closed.contains(&self.version_key(v));
        let mark = self.fold_mark(open, false, ctx);
        let groups = &self.version_groups[v];
        let threads = groups.iter().map(|&g| self.tree.groups[g].threads).sum();
        let open_threads = groups.iter().map(|&g| self.tree.groups[g].open).sum();
        let tail = Self::counts(threads, open_threads, ctx);
        let mut lead = vec![Span::raw(format!(" {mark} "))];
        let sep = || Span::styled(" · ", t.dim);
        let mut parts: Vec<Span<'static>> = Vec::new();
        match ver.number {
            Some(n) => {
                lead.push(Span::styled(format!("v{n} "), t.title));
                if let Some(h) = &ver.head {
                    lead.push(Span::styled(format!("{} ", &h[..7.min(h.len())]), t.title));
                }
                if let Some(h) = &ver.headline {
                    lead.push(Span::raw(format!("{}  ", clean(h))));
                }
                let how = match ver.how {
                    How::Opened => Some("opened"),
                    How::Push => Some("push"),
                    How::ForcePush => Some("force push"),
                    How::NotKnown => None,
                };
                parts.extend(how.map(|h| Span::styled(h.to_owned(), t.dim)));
                if let Some(who) = &ver.pusher {
                    parts.push(Span::styled(clean(who), t.dim));
                }
                if let Some(at) = ver.pushed_at_ms {
                    parts.push(Span::styled(ago(ctx.now_ms, at), t.dim));
                }
            }
            // A group: after which version, when one came before it.
            None => {
                if let Some(a) = ver.after {
                    lead.push(Span::styled(format!("after v{a}"), t.title));
                    lead.push(sep());
                }
            }
        }
        parts.push(match &ver.commits {
            Commits::Listed(r) => Span::styled(plural(r.len() as u64, "commit", "commits"), t.dim),
            Commits::NotListed => Span::styled("replaced".to_owned(), t.warn),
            Commits::Collected => Span::styled("collected".to_owned(), t.warn),
        });
        if ver.number.is_none() {
            parts.push(Span::styled("push boundaries not known".to_owned(), t.warn));
        }
        // Before CI and the reviews, which can be long: the row cuts its
        // end.
        if ver.mine {
            parts.push(Span::styled("my review".to_owned(), t.title));
        }
        match ver.new {
            Some(true) => parts.push(Span::styled("new".to_owned(), t.new)),
            None if versions.iter().any(|x| x.new.is_some()) => {
                parts.push(Span::styled("may be new".to_owned(), t.dim));
            }
            _ => {}
        }
        parts.push(Self::ci_span(ver, ctx));
        if let Some(r) = self.reviews_text(ver) {
            parts.push(Span::styled(r, t.dim));
        }
        for (i, p) in parts.into_iter().enumerate() {
            if i > 0 {
                lead.push(sep());
            }
            lead.push(p);
        }
        Self::with_tail(lead, tail, cols, ctx)
    }

    fn line(&self, row: Row, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        match row {
            Row::Version(v) => self.version_line(v, cols, ctx),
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
                let open = self.open.contains(&self.key(g));
                let mark = self.fold_mark(open, false, ctx);
                let tail = Self::counts(group.threads, group.open, ctx);
                let pad = self.pad(g);
                let lead = match &group.kind {
                    Kind::Commit(i) => {
                        let Some(c) = self.list().map(|l| &l.commits[*i]) else {
                            return Line::default();
                        };
                        let who = c
                            .author_login
                            .as_deref()
                            .or(c.author_name.as_deref())
                            .map_or_else(|| "unknown author".to_owned(), clean);
                        let at = c.authored_at_ms.unwrap_or(c.committed_at_ms);
                        let files = match c.changed_files {
                            Some(n) => plural(n, "file", "files"),
                            None => format!("{} files", t.icons.unknown),
                        };
                        vec![
                            Span::raw(format!(" {pad}{mark} ")),
                            Span::styled(format!("{:>3} ", i + 1), t.dim),
                            Span::styled(format!("{} ", &c.oid[..7.min(c.oid.len())]), t.title),
                            Span::raw(format!("{}  ", clean(&c.headline))),
                            Span::styled(
                                format!(
                                    "{who} · {} · +{} {}{} · {files}",
                                    ago(ctx.now_ms, at),
                                    c.additions,
                                    t.icons.minus,
                                    c.deletions
                                ),
                                t.dim,
                            ),
                        ]
                    }
                    Kind::Gone(oid) => vec![
                        Span::raw(format!(" {pad}{mark}     ")),
                        Span::styled(format!("{} ", &oid[..7.min(oid.len())]), t.title),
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
                    (format!("reading files{}", t.icons.ellipsis), t.dim)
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
                    ("files not read · enter reads them".to_owned(), t.dim)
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
                let open = !self.is_folded(&key, &node.path);
                let mark = self.fold_mark(open, node.threads.is_empty(), ctx);
                let tail = Self::counts(node.threads.len(), node.open, ctx);
                let file = node.file.and_then(|i| {
                    let oid = self.commit_oid(g)?;
                    self.stored.as_ref()?.files.get(oid)?.files.get(i)
                });
                let note = match (file, self.files_read(g)) {
                    (Some(f), _) => Span::styled(
                        format!(
                            "  {} +{} {}{}",
                            f.status.letter(),
                            f.additions,
                            t.icons.minus,
                            f.deletions
                        ),
                        t.dim,
                    ),
                    // A list GitHub cut says nothing about the rest.
                    (None, true) => match self.files_cut(g) {
                        Some((listed, _)) => {
                            let first = plural(listed as u64, "file", "files");
                            Span::styled(format!("  not in the first {first}"), t.warn)
                        }
                        None => Span::styled("  not changed in this commit".to_owned(), t.dim),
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
                let who = first
                    .and_then(|c| c.author_login.as_deref())
                    .map_or_else(|| "ghost".to_owned(), clean);
                let at = first.map_or(String::new(), |c| {
                    format!(" · {}", ago(ctx.now_ms, c.created_at_ms))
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
                    (t.icons.ok, t.dim)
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
                        Span::styled(format!(" {place} "), t.dim),
                        Span::raw(who),
                        Span::styled(format!("{at}{replies}{notes}  "), t.dim),
                        Span::styled(
                            words,
                            if th.is_resolved {
                                t.dim
                            } else {
                                Style::default()
                            },
                        ),
                    ],
                    (String::new(), t.dim),
                    cols,
                    ctx,
                )
            }
        }
    }
}

impl Component for XrayView {
    fn name(&self) -> &'static str {
        NAME
    }

    /// "tree": the PR's ref is on screen, and in the crumb before it
    /// when the PR view opened it (NEX-231).
    fn crumb(&self) -> Option<String> {
        Some("tree".into())
    }

    fn shows_its_ref(&self) -> bool {
        true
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

    fn on_leave(&self) -> Option<Command> {
        Some(Command::XrayLeft(self.pr.id.clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            MOVE | ENTER | FOLD | ENDS => !self.rows.is_empty(),
            _ => true,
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
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Pr(pr) if pr.summary.id == self.pr.id => {
                self.pr = pr.summary.clone();
                self.node_id = Some(pr.node_id.clone());
                if let Some(h) = pr.summary.details.as_ref().and_then(|d| d.head_sha.clone()) {
                    self.head = Some(h);
                }
                if let Some(d) = &pr.detail {
                    self.take_detail(d);
                }
                self.detail_error = None;
                self.build();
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
                self.reading = *reading;
                // Only an answer to the commits' read clears its error: a
                // commit's files say nothing about it.
                if files_of.is_none() && !*reading {
                    self.error = None;
                }
                self.reading_files
                    .retain(|oid| !stored.files.contains_key(oid));
                self.stored = Some(Arc::clone(stored));
                self.build();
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
            .flat_map(|l| wrap_line(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        let height = usize::from(body.height);
        if height == 0 || self.rows.is_empty() {
            return;
        }
        let t = ctx.theme;
        let sel = self.sel.min(self.rows.len() - 1);
        let mut top_row = self.top.get().min(self.rows.len() - 1);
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
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        ctx.select_row(body, sel - top_row);
    }
}
