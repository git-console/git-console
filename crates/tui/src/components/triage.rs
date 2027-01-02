//! The Triage tab of the issues view (NEX-424, `docs/specs/issues.md`
//! "Triage"): a queue a maintainer can empty.
//!
//! Lanes (REPORTER REPLIED, NEW, QUESTIONS, GITHUB SUGGESTS, STAGED),
//! then the folded counts. A key decides at once: the row moves to
//! STAGED with its writes in words and the cursor goes to the next row.
//! Nothing goes to GitHub until `w`, which reads every staged issue again
//! and asks once (ADR 0019). Every fact comes from core
//! (`triage::judge`); the view only words it, and host text is cleaned
//! before it is drawn.

mod send_list;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::session::{Command, Update};
use gic_core::triage::{
    Batch, CloseWhy, Known, Lane, Minimize, Outcome, Queue, Reply, RepoState, Row, Sent, Staged,
    StagedNow, Who, Write,
};
use gic_proto::IssueId;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::Ctx;
use super::input::{LineInput, Outcome as InputOutcome};
use super::list_view::{ListCursor, Viewport};
use super::popup::{Choice, centred};
use super::preview::{padded, section_head};
use super::status::{Message, count};
use super::text::{YOU, clean, fit, right, width};
use crate::action::{Action, Goal};
use crate::format::{AGO_W, age, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::theme::Theme;
use send_list::SendList;

/// The tab's keys (docs/specs/issues.md "Keys"). The index is the action
/// in `IssuesView::run`, which runs `TABS`, `SYNC` and `PREVIEW` itself.
pub const KEYS: &[Entry] = &[
    Entry {
        keys: &[Key::char('a')],
        hint: "a",
        label: "accept",
        priority: 1,
        group: Group::Act,
        short: "accept",
    },
    Entry {
        keys: &[Key::char('l')],
        hint: "l",
        label: "labels",
        priority: 1,
        group: Group::Act,
        short: "labels",
    },
    Entry {
        keys: &[Key::char('@')],
        hint: "@",
        label: "assign",
        priority: 1,
        group: Group::Act,
        short: "assign",
    },
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "needs info",
        priority: 1,
        group: Group::Act,
        short: "info",
    },
    Entry {
        keys: &[Key::char('=')],
        hint: "=",
        label: "duplicate",
        priority: 1,
        group: Group::Act,
        short: "dup",
    },
    Entry {
        keys: &[Key::char('x')],
        hint: "x",
        label: "close",
        priority: 1,
        group: Group::Act,
        short: "close",
    },
    Entry {
        keys: &[Key::char('!')],
        hint: "!",
        label: "spam",
        priority: 1,
        group: Group::Act,
        short: "spam",
    },
    Entry {
        keys: &[Key::char('z')],
        hint: "z",
        label: "snooze",
        priority: 1,
        group: Group::Act,
        short: "snooze",
    },
    Entry {
        keys: &[Key::char(' ')],
        hint: "space",
        label: "mark",
        priority: 1,
        group: Group::Act,
        short: "mark",
    },
    Entry {
        keys: &[Key::char('u')],
        hint: "u",
        label: "undo",
        priority: 1,
        group: Group::Act,
        short: "undo",
    },
    Entry {
        keys: &[Key::char('w')],
        hint: "w",
        label: "send",
        priority: 1,
        group: Group::Act,
        short: "send",
    },
    Entry {
        keys: &[Key::char('c')],
        hint: "c",
        label: "comment",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "comment",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "transfer",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "transfer",
    },
    // A staged row: its writes, to drop one. Else the issue view.
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "edit staged / open issue",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "edit",
    },
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "move",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
            Key::plain(KeyCode::PageDown),
            Key::plain(KeyCode::PageUp),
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
        priority: HELP_ONLY,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
            Key::char('3'),
            Key::char('4'),
            Key::char('5'),
            Key::char('6'),
            Key::char('7'),
            Key::char('8'),
            Key::char('9'),
        ],
        hint: "tab/1-9",
        label: "tabs",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "tabs",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-441: the PR that closes the issue, when gic read one.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    crate::keys::ROW_XRAY,
];

/// `KEYS` for each number of tabs.
pub static BY_TABS: crate::keys::ByTabs<{ KEYS.len() }> = crate::keys::by_tabs(KEYS, TABS);

pub const ACCEPT: usize = 0;
pub const LABELS: usize = 1;
pub const ASSIGN: usize = 2;
pub const INFO: usize = 3;
pub const DUPLICATE: usize = 4;
pub const CLOSE: usize = 5;
pub const SPAM: usize = 6;
pub const SNOOZE: usize = 7;
pub const MARK: usize = 8;
pub const UNDO: usize = 9;
pub const SEND: usize = 10;
pub const COMMENT: usize = 11;
pub const TRANSFER: usize = 12;
pub const ENTER: usize = 13;
pub const MOVE: usize = 14;
pub const ENDS: usize = 15;
pub const SYNC: usize = 16;
pub const TABS: usize = 17;
pub const BROWSE: usize = 18;
pub const PREVIEW: usize = 20;
pub const SCROLL_PREVIEW: usize = 21;
pub const DIFF: usize = 22;
pub const CHECKS: usize = 23;
pub const XRAY: usize = 24;

/// `d`, `C` and `T` on a row with a fix (`Component::row_verbs`).
pub const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

const DAY_MS: i64 = 86_400_000;

/// One line of the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    /// A lane's head: its index in the queue.
    Lane(usize),
    /// A row: its place among the rows.
    Row(usize),
    Blank,
    OnReporter,
    Snoozed,
}

/// What a picker's chosen row means.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Reply(usize),
    Editor,
    NoText,
    Done,
    NotPlanned,
    DoneWithText,
    NotPlannedWithText,
    Days(i64),
    Date,
    Login(String),
    TypeLogin,
    Repo(String),
    Type(Option<String>),
    Label(String),
    MinimizeSpam,
    MinimizeLow,
    CloseIt,
    LockIt,
    /// A staged write, by its place.
    StagedWrite(usize),
}

/// One row of a picker.
#[derive(Debug, Clone)]
struct Opt {
    label: String,
    note: String,
    value: Value,
    /// A heading row: never chosen.
    head: bool,
}

impl Opt {
    fn new(label: impl Into<String>, value: Value) -> Self {
        Self {
            label: label.into(),
            note: String::new(),
            value,
            head: false,
        }
    }

    fn note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    fn head(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            note: String::new(),
            value: Value::NoText,
            head: true,
        }
    }
}

/// What a picker decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Accept,
    Labels,
    Assign,
    Info,
    Close,
    CloseText(CloseWhy),
    Comment,
    Transfer,
    Spam,
    Snooze,
    Staged,
}

impl Kind {
    /// Pickers open at the last choice (the keep-position rule): by
    /// this key.
    fn memory(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::Labels => "labels",
            Self::Assign => "assign",
            Self::Info => "info",
            Self::Close => "close",
            Self::CloseText(_) => "close-text",
            Self::Comment => "comment",
            Self::Transfer => "transfer",
            Self::Spam => "spam",
            Self::Snooze => "snooze",
            Self::Staged => "staged",
        }
    }

    /// Several rows can be on at once.
    fn checks(self) -> bool {
        matches!(self, Self::Accept | Self::Labels | Self::Spam)
    }
}

/// A picker over the tab.
#[derive(Debug)]
struct Picker {
    kind: Kind,
    title: String,
    opts: Vec<Opt>,
    on: Vec<bool>,
    choice: Choice,
    /// A typed value: a login, a date.
    input: Option<LineInput>,
    /// The issues it decides for: the marked rows, or the one selected.
    targets: Vec<IssueId>,
    /// Why the last Enter did nothing.
    problem: Option<String>,
}

/// The `=` picker: similar issues first, then any number.
#[derive(Debug)]
struct DupPicker {
    targets: Vec<IssueId>,
    title: String,
    similar: Vec<gic_core::triage::Similar>,
    choice: Choice,
    input: LineInput,
    comment: bool,
    problem: Option<String>,
}

/// The send dialog (`w`).
#[derive(Debug)]
enum Send {
    /// The prepare step reads every staged issue again.
    Reading {
        early: bool,
    },
    Ready {
        batch: Arc<Batch>,
        /// Issues that changed since decided and that the user keeps.
        kept: HashSet<IssueId>,
    },
    Sending {
        batch: Arc<Batch>,
        sent: Option<Arc<Sent>>,
    },
    Done(Arc<Sent>),
    Refused(String),
}

/// Rows of a send's list on the screen at least, when it is cut: an
/// issue, a write, and how many more lines there are.
const SEND_ROWS: usize = 3;

/// Columns a send's text needs: narrower, a wrapped word is no word.
const SEND_COLS: usize = 20;

#[derive(Debug)]
enum Dialog {
    Pick(Picker),
    Dup(DupPicker),
    Send(Send),
}

/// What the editor's text is for.
#[derive(Debug, Clone)]
enum EditFor {
    Info(Vec<IssueId>),
    Close(Vec<IssueId>, CloseWhy),
    Comment(Vec<IssueId>),
}

/// A decision before it is made into each issue's writes.
#[derive(Debug, Clone)]
enum Decision {
    Accept {
        kind: Option<String>,
        labels: Vec<String>,
    },
    Labels {
        on: Vec<String>,
        off: Vec<String>,
    },
    Assign(String),
    Info(Option<String>),
    Duplicate {
        of: String,
        comment: bool,
    },
    Close(CloseWhy, Option<String>),
    Comment(String),
    Transfer(String),
    Spam {
        minimize: Option<Minimize>,
        close: bool,
        lock: bool,
    },
}

/// Column widths for a list width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    repo: usize,
    number: usize,
    title: usize,
    reporter: usize,
    last: usize,
    why: usize,
}

/// The widest values of the sized columns, measured when the queue
/// changes, never at a frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Widest {
    repo: usize,
    number: usize,
    reporter: usize,
    why: usize,
}

/// WHY's cells where the pane is beside the list, at most.
const WHY_CAP: usize = 24;

/// The lead: the cursor (or a mark), WAIT (4) and two spaces.
const LEAD: usize = 7;
const LAST_W: usize = 11;

impl Columns {
    /// `whole`: no pane beside the list, so WHY takes its widest value, up
    /// to half of what it shares with the title (#735): a staged row's
    /// writes come last in it.
    fn of(total: u16, whole: bool, one_repo: bool, w: Widest) -> Self {
        let total = usize::from(total);
        let mut c = Self {
            repo: if one_repo { 0 } else { w.repo.clamp(4, 14) },
            number: w.number.max(2),
            title: 0,
            reporter: w.reporter.clamp(6, 12),
            last: LAST_W,
            why: 0,
        };
        let fixed = |c: &Self| {
            LEAD + [c.repo, c.number, c.reporter, c.last]
                .iter()
                .filter(|w| **w > 0)
                .map(|w| w + 1)
                .sum::<usize>()
        };
        // Narrow widths give up REPORTER, then LAST, then REPO.
        if total < 96 {
            c.reporter = 0;
        }
        if total < 72 {
            c.last = 0;
        }
        if total < 56 {
            c.repo = 0;
        }
        let left = total.saturating_sub(fixed(&c));
        c.why = (left / 3).clamp(10, WHY_CAP);
        if whole && left / 2 > WHY_CAP {
            c.why = c.why.max(w.why.min(left / 2));
        }
        c.why = c.why.min(left.saturating_sub(12));
        c.title = left.saturating_sub(c.why + 1);
        c
    }
}

/// The Triage tab.
pub struct TriageTab {
    queue: Option<Arc<Queue>>,
    failed: Option<String>,
    slots: Vec<Slot>,
    /// Each row: its lane's place and its place in the lane.
    rows: Vec<(usize, usize)>,
    /// The slot of each row.
    row_slot: Vec<usize>,
    cursor: ListCursor,
    viewport: Cell<Viewport>,
    widest: Widest,
    any_fix: bool,
    marks: HashSet<IssueId>,
    /// Decisions staged here, last on top: each issue and the decision
    /// it replaced. A decision on marked rows is one step.
    undo: Vec<Step>,
    /// The row to select when the next queue comes (after a decision:
    /// the next row, never the top).
    follow: Option<IssueId>,
    dialog: Option<Dialog>,
    /// The last frame offered `y send`: `y` sends only then.
    shown: Cell<bool>,
    /// The send's list, as the last frames showed it.
    list: RefCell<SendList>,
    replies: Option<(Arc<Vec<Reply>>, Option<String>)>,
    /// A reply picker waits for the replies.
    replies_for: Option<Kind>,
    /// Pickers' last choices, by `Kind::memory` (keep-position rule).
    memory: HashMap<&'static str, String>,
    /// Inverses of the last sent decisions: `u` stages one when nothing
    /// staged here is left to take back.
    inverse: Vec<Inverse>,
    /// The inverse on its way to the stage: back in `inverse` when the
    /// session could not stage it (#684).
    staging: Option<Inverse>,
    /// Why the last inverse was not staged: the banner says it until `u`
    /// is tried again.
    not_staged: Option<(IssueId, String)>,
    /// The first tab's title, when it is another tab: where the empty
    /// queue points.
    first_tab: Option<String>,
    note: Option<Message>,
    edit: Option<EditFor>,
    pane: Pane,
    pub(super) read_only: bool,
    /// `gic demo`: `w` and the snooze picker say so in the demo's words.
    pub(super) demo: bool,
    /// The viewer's login, for "you".
    pub(super) viewer: Option<String>,
    now_ms: Cell<i64>,
    /// The issue view's one issue (NEX-423): a decision on it opens its
    /// confirm at once, and that confirm sends this issue only.
    only: Option<IssueId>,
    /// A decision on `only` was staged: its confirm opens next.
    confirm: bool,
}

/// A decision that takes back a sent one.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Inverse {
    id: IssueId,
    /// The issue's `updatedAt` after the send.
    updated: String,
    writes: Vec<Write>,
    /// What of the sent decision it does not take back.
    stays: Vec<&'static str>,
}

impl Inverse {
    /// The session staged this one, for this view or another on the stack.
    fn is(&self, d: &StagedNow) -> bool {
        self.id == d.id
            && self.updated == d.seen_updated
            && gic_core::triage::ordered(self.writes.clone()) == d.writes
    }
}

/// One step `u` takes back: the decisions before it, and the inverse it
/// staged, which `u` offers again then (review of #734).
#[derive(Debug, Clone)]
struct Step {
    items: Vec<(IssueId, Option<Staged>)>,
    inverse: Option<Inverse>,
}

impl Step {
    fn of(items: Vec<(IssueId, Option<Staged>)>) -> Self {
        Self {
            items,
            inverse: None,
        }
    }
}

impl Default for TriageTab {
    fn default() -> Self {
        Self::new()
    }
}

impl TriageTab {
    pub fn new() -> Self {
        Self {
            queue: None,
            failed: None,
            slots: Vec::new(),
            rows: Vec::new(),
            row_slot: Vec::new(),
            cursor: ListCursor::new(0),
            viewport: Cell::new(Viewport::default()),
            widest: Widest::default(),
            any_fix: false,
            marks: HashSet::new(),
            undo: Vec::new(),
            follow: None,
            dialog: None,
            shown: Cell::new(false),
            list: RefCell::default(),
            replies: None,
            replies_for: None,
            memory: HashMap::new(),
            inverse: Vec::new(),
            staging: None,
            not_staged: None,
            first_tab: None,
            note: None,
            edit: None,
            pane: Pane::default(),
            read_only: false,
            demo: false,
            viewer: None,
            now_ms: Cell::new(0),
            only: None,
            confirm: false,
        }
    }

    /// The issue view's triage (NEX-423): the keys act on issue `id`
    /// alone, and each decision's confirm shows at once.
    pub fn for_issue(id: IssueId) -> Self {
        Self {
            only: Some(id),
            ..Self::new()
        }
    }

    /// The issue view's issue, when this is its triage.
    pub fn issue(&self) -> Option<&IssueId> {
        self.only.as_ref()
    }

    /// Choose the row of the issue the view shows; `false`: the queue
    /// does not list it.
    pub fn focus(&mut self) -> bool {
        let Some(id) = self.only.clone() else {
            return false;
        };
        match (0..self.rows.len()).find(|p| self.row(*p).is_some_and(|r| r.issue.id == id)) {
            Some(p) => {
                self.cursor.select(p);
                true
            }
            None => false,
        }
    }

    /// After a decision on the issue view's issue: open its confirm, as
    /// `w` does, for that issue alone.
    pub fn take_confirm(&mut self) -> Option<Action> {
        if !std::mem::take(&mut self.confirm) {
            return None;
        }
        Some(self.send())
    }

    /// The time the pickers count from, where the tab is not drawn.
    pub fn set_now(&self, now_ms: i64) {
        self.now_ms.set(now_ms);
    }

    /// Another account: nothing of the old one stays.
    pub fn reset(&mut self) {
        let (read_only, demo) = (self.read_only, self.demo);
        let first_tab = self.first_tab.take();
        *self = Self::new();
        (self.read_only, self.demo) = (read_only, demo);
        self.first_tab = first_tab;
    }

    /// The first tab's title, for the empty queue's next step.
    pub fn set_first_tab(&mut self, title: &str) {
        self.first_tab = Some(title.to_owned());
    }

    pub fn set_viewer(&mut self, viewer: Option<&str>) {
        self.viewer = viewer.map(str::to_owned);
    }

    pub fn queue(&self) -> Option<&Queue> {
        self.queue.as_deref()
    }

    /// The tab's count: issues that wait on us, `None` before the first
    /// good read (never 0).
    pub fn count(&self) -> Option<usize> {
        let q = self.queue.as_deref()?;
        let synced = q
            .sync
            .as_ref()
            .is_some_and(|s| s.last_synced_at_ms.is_some());
        (synced || q.waiting() > 0).then(|| q.waiting())
    }

    fn row(&self, pos: usize) -> Option<&Row> {
        let (lane, i) = *self.rows.get(pos)?;
        self.queue.as_ref()?.lanes.get(lane)?.1.get(i)
    }

    pub fn selected(&self) -> Option<&Row> {
        self.cursor.selected().and_then(|p| self.row(p))
    }

    /// A row has a closing PR.
    pub fn any_fix(&self) -> bool {
        self.any_fix
    }

    fn repo_of(&self, row: &Row) -> Option<&RepoState> {
        self.queue
            .as_ref()?
            .repos
            .iter()
            .find(|r| r.repo_db_id == row.issue.record.repo.db_id)
    }

    fn row_of(&self, id: &IssueId) -> Option<&Row> {
        self.queue.as_ref()?.rows().find(|r| r.issue.id == *id)
    }

    /// A dialog takes every key.
    pub fn dialog_open(&self) -> bool {
        self.dialog.is_some()
    }

    /// A dialog takes every key: global letter keys do nothing, and the
    /// footer leaves its hints to the dialog's border.
    pub fn typing(&self) -> bool {
        self.dialog.is_some()
    }

    pub fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    /// The queue came: rebuild the lines, keep the selected row, or go to
    /// the row a decision asked for.
    fn set_queue(&mut self, q: Arc<Queue>) {
        let keep = self
            .follow
            .take()
            .or_else(|| self.selected().map(|r| r.issue.id.clone()));
        let before = self.cursor.selected();
        // An answer can change the issue's words.
        self.pane.text.take();
        self.slots.clear();
        self.rows.clear();
        self.row_slot.clear();
        let mut w = Widest::default();
        for (li, (_, rows)) in q.lanes.iter().enumerate() {
            if !self.slots.is_empty() {
                self.slots.push(Slot::Blank);
            }
            self.slots.push(Slot::Lane(li));
            for (ri, r) in rows.iter().enumerate() {
                self.row_slot.push(self.slots.len());
                self.slots.push(Slot::Row(self.rows.len()));
                self.rows.push((li, ri));
                let name = &r.issue.record.repo.full_name;
                w.repo = w.repo.max(width(name.rsplit('/').next().unwrap_or(name)));
                w.number = w.number.max(1 + digits(r.issue.record.number));
                w.reporter = w.reporter.max(super::columns::author_width(
                    r.issue.record.author_login.as_deref(),
                    r.issue.record.author_kind,
                    self.viewer.as_deref(),
                ));
                w.why = w.why.max(super::columns::cells(&why_text(r).0));
            }
        }
        let on_reporter = !q.on_reporter.is_empty() || q.on_reporter_unknown > 0;
        if on_reporter || !q.snoozed.is_empty() {
            if !self.slots.is_empty() {
                self.slots.push(Slot::Blank);
            }
            if on_reporter {
                self.slots.push(Slot::OnReporter);
            }
            if !q.snoozed.is_empty() {
                self.slots.push(Slot::Snoozed);
            }
        }
        self.widest = w;
        self.any_fix = (q.rows()).any(|r| crate::subject::Subject::of_issue(&r.issue).pr.is_some());
        let listed: HashSet<&IssueId> = q.rows().map(|r| &r.issue.id).collect();
        self.marks.retain(|id| listed.contains(id));
        self.queue = Some(q);
        self.failed = None;
        self.cursor.set_total(self.rows.len());
        let found = keep.and_then(|id| {
            (0..self.rows.len()).find(|p| self.row(*p).is_some_and(|r| r.issue.id == id))
        });
        match (found, before) {
            (Some(p), _) => self.cursor.select(p),
            // The row left (a decision, a sync): the same place, never the
            // top.
            (None, Some(b)) if !self.rows.is_empty() => {
                self.cursor.select(b.min(self.rows.len() - 1));
            }
            (None, _) if !self.rows.is_empty() => self.cursor.select(0),
            _ => {}
        }
    }

    /// The issues a key decides for: the marked rows, or the selected one.
    fn targets(&self) -> Vec<IssueId> {
        if !self.marks.is_empty() {
            return self
                .queue
                .iter()
                .flat_map(|q| q.rows())
                .filter(|r| self.marks.contains(&r.issue.id))
                .map(|r| r.issue.id.clone())
                .collect();
        }
        self.selected()
            .map(|r| vec![r.issue.id.clone()])
            .unwrap_or_default()
    }

    /// The row after the decided ones, to select when the queue comes.
    fn next_after(&self, targets: &[IssueId]) -> Option<IssueId> {
        let at = self.cursor.selected()?;
        (at + 1..self.rows.len())
            .chain((0..at).rev())
            .filter_map(|p| self.row(p))
            .find(|r| !targets.contains(&r.issue.id) && r.staged.is_none())
            .map(|r| r.issue.id.clone())
    }

    fn remember(&mut self, kind: Kind, label: &str) {
        self.memory.insert(kind.memory(), label.to_owned());
    }

    /// Open a picker at its last choice.
    fn open(
        &mut self,
        kind: Kind,
        title: String,
        opts: Vec<Opt>,
        on: Vec<bool>,
        targets: Vec<IssueId>,
    ) {
        let start = self
            .memory
            .get(kind.memory())
            .and_then(|m| opts.iter().position(|o| o.label == *m && !o.head))
            .or_else(|| opts.iter().position(|o| !o.head))
            .unwrap_or(0);
        let on = if on.len() == opts.len() {
            on
        } else {
            vec![false; opts.len()]
        };
        self.dialog = Some(Dialog::Pick(Picker {
            kind,
            title,
            opts,
            on,
            choice: Choice::at(start),
            input: None,
            targets,
            problem: None,
        }));
    }

    /// The ref of the issues a picker decides for, for its title.
    fn about(&self, targets: &[IssueId]) -> String {
        match targets {
            [one] => self
                .row_of(one)
                .map(short_ref)
                .unwrap_or_else(|| "the issue".into()),
            many => format!("{} issues", many.len()),
        }
    }

    /// Run one of the tab's keys (not `TABS`, `SYNC`, `PREVIEW`).
    pub fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        match index {
            MOVE => match key.code {
                KeyCode::Char('k') | KeyCode::Up => self.cursor.up(),
                _ => self.cursor.down(),
            },
            ENDS => match key.code {
                KeyCode::Char('G') | KeyCode::End => self.cursor.last(),
                KeyCode::PageDown | KeyCode::PageUp => {
                    let page = self.viewport.get().height.saturating_sub(1).max(1);
                    let at = self.cursor.selected().unwrap_or(0);
                    self.cursor.select(if key.code == KeyCode::PageUp {
                        at.saturating_sub(page)
                    } else {
                        at + page
                    });
                }
                _ => self.cursor.first(),
            },
            MARK => {
                if let Some(id) = self.selected().map(|r| r.issue.id.clone()) {
                    if !self.marks.remove(&id) {
                        self.marks.insert(id);
                    }
                    self.cursor.down();
                }
            }
            ENTER => return self.enter(),
            BROWSE => return self.browse(),
            UNDO => return self.undo(),
            SEND => return self.send(),
            SNOOZE => self.snooze_picker(),
            ACCEPT => self.accept_picker(),
            LABELS => self.labels_picker(),
            ASSIGN => self.assign_picker(),
            INFO => return self.reply_picker(Kind::Info),
            COMMENT => return self.reply_picker(Kind::Comment),
            CLOSE => self.close_picker(),
            DUPLICATE => self.dup_picker(),
            TRANSFER => self.transfer_picker(),
            SPAM => self.spam_picker(),
            _ => return Action::None,
        }
        Action::Consumed
    }

    /// Whether entry `index` acts now.
    pub fn available(&self, index: usize) -> bool {
        let row = self.selected();
        let can = |f: fn(&gic_core::triage::Can) -> Option<bool>| {
            row.is_some_and(|r| f(&r.facts.can) != Some(false))
        };
        match index {
            ACCEPT | LABELS => can(|c| c.label),
            ASSIGN => can(|c| c.assign),
            CLOSE | DUPLICATE | SPAM => can(|c| c.close),
            INFO | COMMENT | SNOOZE | MARK | ENTER | BROWSE | MOVE | ENDS | TRANSFER => {
                row.is_some()
            }
            UNDO => !self.undo.is_empty() || !self.inverse.is_empty(),
            SEND => self.queue.as_ref().is_some_and(|q| q.staged() > 0),
            _ => true,
        }
    }

    fn browse(&self) -> Action {
        self.selected().map_or(Action::Consumed, |r| {
            Action::Send(Command::Browse(gic_core::web::Page::Issue {
                repo: r.issue.record.repo.full_name.clone(),
                number: r.issue.record.number,
            }))
        })
    }

    /// Enter: a staged row's writes, to drop one; else the issue view, as
    /// on every issue row (founder, 2026-11-24). `o` is the browser.
    fn enter(&mut self) -> Action {
        let Some(row) = self.selected() else {
            return Action::Consumed;
        };
        let Some(staged) = row.staged.clone() else {
            return Action::OpenIssue(
                Box::new(gic_core::grammar::IssueTarget::Id(row.issue.id.clone())),
                Some(Box::new(row.issue.clone())),
            );
        };
        let opts: Vec<Opt> = staged
            .writes
            .iter()
            .enumerate()
            .map(|(i, w)| Opt::new(w.words(), Value::StagedWrite(i)))
            .collect();
        let title = if staged.sending {
            format!(
                "May have gone out on {}: check GitHub; D drops it",
                short_ref(row)
            )
        } else {
            format!("Staged for {}", short_ref(row))
        };
        let targets = vec![row.issue.id.clone()];
        self.open(Kind::Staged, title, opts, Vec::new(), targets);
        Action::Consumed
    }

    /// `u`: take back the last decision staged here, or stage the inverse
    /// of the last sent one.
    fn undo(&mut self) -> Action {
        if let Some(step) = self.undo.pop() {
            let again = step.items.iter().any(|(_, b)| b.is_some());
            self.note = Some(Message::info(if again {
                "took back the decision; the one before is staged again".to_owned()
            } else {
                "took back the decision".to_owned()
            }));
            self.follow = step.items.first().map(|(id, _)| id.clone());
            self.inverse.extend(step.inverse);
            return Action::Send(Command::TriageUnstage { items: step.items });
        }
        // One at a time: the session answers the one on its way first.
        if self.staging.is_some() {
            return Action::Consumed;
        }
        if let Some(inverse) = self.inverse.pop() {
            // Said once the session staged it.
            self.staging = Some(inverse.clone());
            self.not_staged = None;
            return Action::Send(Command::TriageStage {
                items: vec![gic_core::triage::Stage {
                    id: inverse.id,
                    seen_updated: inverse.updated,
                    writes: inverse.writes,
                    leaves: inverse.stays.iter().map(|s| (*s).to_owned()).collect(),
                }],
            });
        }
        self.note = Some(Message::info("nothing to undo".to_owned()));
        Action::Consumed
    }

    /// `w`: the send dialog opens at once; the prepare step reads every
    /// staged issue again. The issue view's prepares its issue alone: the
    /// other staged decisions are not read, sent or shown (review of
    /// #611).
    fn send(&mut self) -> Action {
        if self.read_only {
            self.note = Some(Message::failure(super::status::no_write(self.demo)));
            return Action::Consumed;
        }
        self.dialog = Some(Dialog::Send(Send::Reading { early: false }));
        Action::Send(Command::TriagePrepare {
            only: self.only.clone(),
        })
    }

    fn snooze_picker(&mut self) {
        let targets = self.targets();
        let now = self.now_ms.get();
        let at = |days: i64| gic_core::time::utc_minute(now + days * DAY_MS);
        let opts = vec![
            Opt::new("1 day", Value::Days(1)).note(at(1)),
            Opt::new("3 days", Value::Days(3)).note(at(3)),
            Opt::new("a week", Value::Days(7)).note(at(7)),
            Opt::new("a date \u{2026}", Value::Date).note("YYYY-MM-DD"),
            Opt::head(""),
            Opt::head("It comes back early on new activity that is not a bot's."),
            Opt::head(match self.demo {
                true => "Kept for this run.",
                false => "Kept in this account's cache.",
            }),
        ];
        let title = format!("Snooze {}", self.about(&targets));
        self.open(Kind::Snooze, title, opts, Vec::new(), targets);
    }

    fn accept_picker(&mut self) {
        let targets = self.targets();
        let Some(row) = self.selected() else { return };
        let Some(repo) = self.repo_of(row) else {
            return;
        };
        let mut opts = Vec::new();
        let mut on = Vec::new();
        if let Some(types) = &repo.issue_types {
            opts.push(Opt::head("type"));
            on.push(false);
            let current = row.issue.record.issue_type.clone().flatten();
            for name in types {
                opts.push(Opt::new(clean(name), Value::Type(Some(name.clone()))));
                on.push(current.as_deref() == Some(name.as_str()));
            }
        }
        opts.push(Opt::head("labels"));
        on.push(false);
        for name in &repo.labels {
            if repo.intake.as_deref() == Some(name.as_str()) {
                continue;
            }
            opts.push(Opt::new(clean(name), Value::Label(name.clone())));
            on.push(has_label(row, name));
        }
        let mut title = format!("Accept {}", self.about(&targets));
        if let Some(intake) = &repo.intake {
            title.push_str(&format!(" · removes {}", clean(intake)));
        }
        self.open(Kind::Accept, title, opts, on, targets);
    }

    fn labels_picker(&mut self) {
        let targets = self.targets();
        let Some(row) = self.selected() else { return };
        let Some(repo) = self.repo_of(row) else {
            return;
        };
        let opts: Vec<Opt> = repo
            .labels
            .iter()
            .map(|n| Opt::new(clean(n), Value::Label(n.clone())))
            .collect();
        let on = repo.labels.iter().map(|n| has_label(row, n)).collect();
        let more = repo.labels_total.saturating_sub(repo.labels.len() as u64);
        let mut title = format!("Labels of {}", self.about(&targets));
        if more > 0 {
            title.push_str(&format!(" · {more} more not read"));
        }
        self.open(Kind::Labels, title, opts, on, targets);
    }

    fn assign_picker(&mut self) {
        let targets = self.targets();
        let Some(row) = self.selected() else { return };
        let mut logins: Vec<String> = Vec::new();
        // Members who spoke on this repo's rows, as the stored facts say.
        if let Some(q) = &self.queue {
            for r in q
                .rows()
                .filter(|r| r.issue.record.repo.db_id == row.issue.record.repo.db_id)
            {
                if let Some((Some(login), _)) = &r.judged.last_member
                    && !logins.iter().any(|l| l.eq_ignore_ascii_case(login))
                {
                    logins.push(login.clone());
                }
            }
        }
        let mut opts = Vec::new();
        if let Some(me) = &self.viewer {
            opts.push(Opt::new(
                format!("{YOU} ({})", clean(me)),
                Value::Login(me.clone()),
            ));
            logins.retain(|l| !l.eq_ignore_ascii_case(me));
        }
        opts.extend(
            logins
                .into_iter()
                .take(12)
                .map(|l| Opt::new(clean(&l), Value::Login(l)).note("replied as a member")),
        );
        opts.push(Opt::new(
            format!("type a login {}", "\u{2026}"),
            Value::TypeLogin,
        ));
        let title = format!("Assign {}", self.about(&targets));
        self.open(Kind::Assign, title, opts, Vec::new(), targets);
    }

    /// `i`, `c` and the close's text: the replies picker; the replies are
    /// read once (the action asks the session for them). After a read that
    /// failed, each opening asks again (#740): a rate limit ends.
    fn reply_picker(&mut self, kind: Kind) -> Action {
        self.replies.take_if(|(_, error)| error.is_some());
        self.show_replies(kind)
    }

    fn show_replies(&mut self, kind: Kind) -> Action {
        let Some((replies, error)) = self.replies.clone() else {
            self.replies_for = Some(kind);
            self.dialog = Some(Dialog::Pick(Picker {
                kind,
                title: format!("Saved replies {}", "\u{2026}"),
                opts: vec![Opt::head(format!(
                    "reading the saved replies {}",
                    "\u{2026}"
                ))],
                on: vec![false],
                choice: Choice::at(0),
                input: None,
                targets: match &self.dialog {
                    Some(Dialog::Pick(p)) => p.targets.clone(),
                    _ => self.targets(),
                },
                problem: None,
            }));
            return Action::Send(Command::TriageReplies);
        };
        let targets = match &self.dialog {
            Some(Dialog::Pick(p)) => p.targets.clone(),
            _ => self.targets(),
        };
        let mut opts: Vec<Opt> = Vec::new();
        let info_label = self
            .selected()
            .and_then(|r| self.repo_of(r))
            .and_then(|r| r.needs_info.clone());
        let info_unknown = self
            .selected()
            .and_then(|r| self.repo_of(r))
            .is_none_or(|r| r.needs_info_unknown);
        let title = match kind {
            Kind::Info => match &info_label {
                Some(l) => format!("Needs info on {} · adds {}", self.about(&targets), clean(l)),
                None if info_unknown => format!(
                    "Needs info on {} · the repo's \u{201c}needs info\u{201d} label is not known",
                    self.about(&targets)
                ),
                None => format!(
                    "Needs info on {} · the repo has no \u{201c}needs info\u{201d} label",
                    self.about(&targets)
                ),
            },
            Kind::CloseText(why) => format!("Close {} {}", self.about(&targets), why.words()),
            _ => format!("Comment on {}", self.about(&targets)),
        };
        for (i, r) in replies.iter().enumerate() {
            opts.push(Opt::new(clean(&r.title), Value::Reply(i)).note(first_line(&r.body)));
        }
        opts.push(Opt::new(
            format!("write it in your editor {}", "\u{2026}"),
            Value::Editor,
        ));
        if matches!(kind, Kind::Info) && info_label.is_some() {
            opts.push(Opt::new("no comment, the label only", Value::NoText));
        }
        if let Some(e) = error {
            opts.push(Opt::head(format!(
                "GitHub's saved replies were not read: {}",
                clean(&e)
            )));
        }
        self.open(kind, title, opts, Vec::new(), targets);
        Action::Consumed
    }

    fn close_picker(&mut self) {
        let targets = self.targets();
        let opts = vec![
            Opt::new("as done", Value::Done),
            Opt::new("as not planned", Value::NotPlanned),
            Opt::new(
                format!("as done, with a reply {}", "\u{2026}"),
                Value::DoneWithText,
            ),
            Opt::new(
                format!("as not planned, with a reply {}", "\u{2026}"),
                Value::NotPlannedWithText,
            ),
        ];
        let title = format!("Close {}", self.about(&targets));
        self.open(Kind::Close, title, opts, Vec::new(), targets);
    }

    fn transfer_picker(&mut self) {
        let targets = self.targets();
        let Some(row) = self.selected() else { return };
        let own = row.issue.record.repo.full_name.clone();
        let owner = own.split('/').next().unwrap_or_default().to_lowercase();
        let opts: Vec<Opt> = self
            .queue
            .iter()
            .flat_map(|q| q.repos.iter())
            .filter(|r| {
                r.triaged
                    && r.full_name != own
                    && r.full_name
                        .split('/')
                        .next()
                        .unwrap_or_default()
                        .to_lowercase()
                        == owner
            })
            .map(|r| {
                let note = if r.private { "private" } else { "public" };
                Opt::new(clean(&r.full_name), Value::Repo(r.full_name.clone())).note(note)
            })
            .collect();
        if opts.is_empty() {
            self.note = Some(Message::info(format!(
                "no other repo of {} that you can triage is in the tab; GitHub moves issues \
                 only between repos of one owner",
                clean(&owner)
            )));
            return;
        }
        let title = format!("Transfer {} to", self.about(&targets));
        self.open(Kind::Transfer, title, opts, Vec::new(), targets);
    }

    fn spam_picker(&mut self) {
        let targets = self.targets();
        // What `!` can hide: the reporter's comments read (review of
        // #610); GitHub cannot hide the issue's own text. Low quality only
        // where the host has it (not on a GitHub Enterprise Server).
        let mut hidden = 0;
        let mut unread = false;
        let mut low = true;
        for row in targets.iter().filter_map(|id| self.row_of(id)) {
            let (ids, older) = gic_core::triage::reporter_comments(&row.issue.record, &row.facts);
            hidden += ids.len();
            unread |= older;
            low &= gic_core::triage::minimize_kinds(&row.facts).contains(&Minimize::LowQuality);
        }
        let comments = count(hidden as u64, "comment", "comments");
        let mut opts = vec![
            Opt::head("GitHub can't hide the issue's own text, only comments."),
            Opt::new(
                format!("hide the reporter's {comments} as spam"),
                Value::MinimizeSpam,
            ),
        ];
        let mut on = vec![false, hidden > 0];
        if low {
            opts.push(Opt::new(
                format!("hide the reporter's {comments} as low quality"),
                Value::MinimizeLow,
            ));
            on.push(false);
        }
        opts.push(Opt::new("close as not planned", Value::CloseIt));
        opts.push(Opt::new("lock as spam", Value::LockIt));
        on.extend([true, true]);
        if unread {
            opts.push(Opt::head(
                "Older comments were not read: the reporter's among them stay.",
            ));
            on.push(false);
        }
        let title = format!("Spam or slop: {}", self.about(&targets));
        self.open(Kind::Spam, title, opts, on, targets);
    }

    fn dup_picker(&mut self) {
        let targets = self.targets();
        let Some(row) = self.selected() else { return };
        let title = format!("{} is a duplicate of {}", short_ref(row), "\u{2026}");
        self.dialog = Some(Dialog::Dup(DupPicker {
            targets,
            title,
            similar: row.similar.clone(),
            choice: Choice::at(0),
            input: LineInput::default(),
            comment: true,
            problem: None,
        }));
    }

    /// Make a decision into each target's writes and stage it.
    fn decide(&mut self, targets: &[IssueId], d: &Decision) -> Action {
        let mut cmds = Vec::new();
        let mut refused = Vec::new();
        for id in targets {
            let Some(row) = self.row_of(id) else { continue };
            let repo = self.repo_of(row);
            match writes(d, row, repo) {
                Ok(writes) => {
                    let mut all = row
                        .staged
                        .as_ref()
                        .map(|s| s.writes.clone())
                        .unwrap_or_default();
                    for w in writes {
                        if !all.contains(&w) {
                            all.push(w);
                        }
                    }
                    cmds.push(gic_core::triage::Stage {
                        id: id.clone(),
                        seen_updated: row.issue.record.host_updated_at.clone(),
                        writes: all,
                        leaves: Vec::new(),
                    });
                }
                Err(why) => refused.push(format!("{}: {why}", short_ref(row))),
            }
        }
        if !refused.is_empty() {
            self.note = Some(Message::failure(refused.join("; ")));
        }
        if cmds.is_empty() {
            return Action::Consumed;
        }
        self.follow = self.next_after(targets);
        self.marks.clear();
        Action::Send(Command::TriageStage { items: cmds })
    }
}

/// `owner/name#n` as the dialogs say it: the name without the owner.
fn short_ref(r: &Row) -> String {
    let name = &r.issue.record.repo.full_name;
    format!(
        "{}#{}",
        clean(name.rsplit('/').next().unwrap_or(name)),
        r.issue.record.number
    )
}

fn has_label(r: &Row, name: &str) -> bool {
    r.issue
        .record
        .labels
        .iter()
        .any(|l| l.name.eq_ignore_ascii_case(name))
}

fn first_line(text: &str) -> String {
    clean(text.lines().find(|l| !l.trim().is_empty()).unwrap_or(""))
}

fn digits(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |d| d as usize + 1)
}

/// A decision's writes on one issue, or why it cannot go.
fn writes(d: &Decision, row: &Row, repo: Option<&RepoState>) -> Result<Vec<Write>, String> {
    let i = &row.issue.record;
    let has = |name: &str| has_label(row, name);
    Ok(match d {
        Decision::Accept { kind, labels } => {
            let mut out = Vec::new();
            if let Some(k) = kind
                && i.issue_type.clone().flatten().as_deref() != Some(k.as_str())
            {
                out.push(Write::SetType { name: k.clone() });
            }
            let add: Vec<String> = labels.iter().filter(|l| !has(l)).cloned().collect();
            if !add.is_empty() {
                out.push(Write::AddLabels { names: add });
            }
            // By the issue's own labels when the repo's is not known.
            if let Some(intake) = gic_core::triage::label_on(
                i,
                repo.and_then(|r| r.intake.as_deref()),
                repo.is_some_and(|r| r.intake_unknown),
                gic_core::triage::INTAKE_LABELS,
            ) {
                out.push(Write::RemoveLabels {
                    names: vec![intake.to_owned()],
                });
            }
            if out.is_empty() {
                return Err("nothing to change: it has that type and those labels".into());
            }
            out
        }
        Decision::Labels { on, off } => {
            let add: Vec<String> = on.iter().filter(|l| !has(l)).cloned().collect();
            let remove: Vec<String> = off.iter().filter(|l| has(l)).cloned().collect();
            let mut out = Vec::new();
            if !add.is_empty() {
                out.push(Write::AddLabels { names: add });
            }
            if !remove.is_empty() {
                out.push(Write::RemoveLabels { names: remove });
            }
            if out.is_empty() {
                return Err("nothing to change".into());
            }
            out
        }
        Decision::Assign(login) => {
            if i.assignees
                .iter()
                .any(|a| a.login.eq_ignore_ascii_case(login))
            {
                return Err(format!("{} is assigned already", clean(login)));
            }
            vec![Write::Assign {
                logins: vec![login.clone()],
            }]
        }
        Decision::Info(body) => {
            let mut out = Vec::new();
            if let Some(b) = body {
                out.push(Write::Comment {
                    body: b.clone(),
                    asks_info: true,
                });
            }
            if let Some(l) = repo.and_then(|r| r.needs_info.as_deref())
                && !has(l)
            {
                out.push(Write::AddLabels {
                    names: vec![l.to_owned()],
                });
            }
            if out.is_empty() {
                return Err(if repo.is_none_or(|r| r.needs_info_unknown) {
                    "the repo's \u{201c}needs info\u{201d} label is not known: choose a reply"
                        .into()
                } else {
                    "the repo has no \u{201c}needs info\u{201d} label: choose a reply".into()
                });
            }
            out
        }
        Decision::Duplicate { of, comment } => {
            let me = format!("{}#{}", i.repo.full_name, i.number);
            if of.eq_ignore_ascii_case(&me) {
                return Err("an issue cannot be a duplicate of itself".into());
            }
            let mut out = Vec::new();
            if *comment {
                let shown = of
                    .strip_prefix(&format!("{}#", i.repo.full_name))
                    .map_or_else(|| of.clone(), |n| format!("#{n}"));
                out.push(Write::Comment {
                    body: format!("Duplicate of {shown}."),
                    asks_info: false,
                });
            }
            out.push(Write::Close {
                why: CloseWhy::Duplicate,
                duplicate_of: Some(of.clone()),
            });
            out
        }
        Decision::Close(why, body) => {
            let mut out = Vec::new();
            if let Some(b) = body {
                out.push(Write::Comment {
                    body: b.clone(),
                    asks_info: false,
                });
            }
            out.push(Write::Close {
                why: *why,
                duplicate_of: None,
            });
            out
        }
        Decision::Comment(body) => vec![Write::Comment {
            body: body.clone(),
            asks_info: false,
        }],
        Decision::Transfer(to) => {
            if to.eq_ignore_ascii_case(&i.repo.full_name) {
                return Err("it is in that repo already".into());
            }
            vec![Write::Transfer { to: to.clone() }]
        }
        Decision::Spam {
            minimize,
            close,
            lock,
        } => {
            let mut out = Vec::new();
            if let Some(why) = minimize {
                let (comments, _) = gic_core::triage::reporter_comments(i, &row.facts);
                if !comments.is_empty() {
                    out.push(Write::Minimize {
                        comments,
                        why: *why,
                    });
                }
            }
            if *close {
                out.push(Write::Close {
                    why: CloseWhy::NotPlanned,
                    duplicate_of: None,
                });
            }
            if *lock && !row.facts.locked {
                out.push(Write::Lock);
            }
            if out.is_empty() {
                return Err("nothing to do: no comment of the reporter's to minimize".into());
            }
            out
        }
    })
}

impl TriageTab {
    /// A key while a dialog is open: the dialog takes every key.
    pub fn dialog_key(&mut self, key: KeyEvent) -> Action {
        let Some(dialog) = self.dialog.take() else {
            return Action::None;
        };
        match dialog {
            Dialog::Pick(p) => self.pick_key(p, key),
            Dialog::Dup(d) => self.dup_key(d, key),
            Dialog::Send(s) => self.send_key(s, key),
        }
    }

    fn pick_key(&mut self, mut p: Picker, key: KeyEvent) -> Action {
        let ctrl_c =
            key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c');
        if let Some(input) = p.input.as_mut() {
            match input.handle_key(key) {
                InputOutcome::Cancel => {
                    p.input = None;
                    p.problem = None;
                }
                InputOutcome::Submit => {
                    let text = input.value().trim().to_owned();
                    return self.pick_typed(p, &text);
                }
                _ => {}
            }
            self.dialog = Some(Dialog::Pick(p));
            return Action::Consumed;
        }
        let rows = p.opts.len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Action::Consumed,
            _ if ctrl_c => return Action::Consumed,
            KeyCode::Char(' ') if p.kind.checks() => {
                let at = p.choice.get().min(rows.saturating_sub(1));
                if p.opts.get(at).is_some_and(|o| !o.head) {
                    // A type is one of many: choosing one clears the others.
                    if matches!(p.opts[at].value, Value::Type(_)) {
                        let was = p.on[at];
                        for (i, o) in p.opts.iter().enumerate() {
                            if matches!(o.value, Value::Type(_)) {
                                p.on[i] = false;
                            }
                        }
                        p.on[at] = !was;
                    } else if matches!(p.opts[at].value, Value::MinimizeSpam | Value::MinimizeLow) {
                        let was = p.on[at];
                        for (i, o) in p.opts.iter().enumerate() {
                            if matches!(o.value, Value::MinimizeSpam | Value::MinimizeLow) {
                                p.on[i] = false;
                            }
                        }
                        p.on[at] = !was;
                    } else {
                        p.on[at] = !p.on[at];
                    }
                }
            }
            KeyCode::Char('d') if p.kind == Kind::Staged => {
                return self.drop_staged(p, true);
            }
            KeyCode::Char('D') if p.kind == Kind::Staged => {
                return self.drop_staged(p, false);
            }
            KeyCode::Enter => return self.pick_enter(p),
            _ => {
                let before = p.choice.get();
                if p.choice.key(&key, rows) {
                    // Heads are skipped in the direction moved.
                    let down = p.choice.get() >= before;
                    while p.opts.get(p.choice.get()).is_some_and(|o| o.head) {
                        let at = p.choice.get();
                        if down && at + 1 < rows {
                            p.choice.down(rows);
                        } else if !down && at > 0 {
                            p.choice.up();
                        } else {
                            break;
                        }
                    }
                }
            }
        }
        self.dialog = Some(Dialog::Pick(p));
        Action::Consumed
    }

    /// `d` on a staged row's write: drop it (or the whole decision with
    /// `D`, or when it was the last).
    fn drop_staged(&mut self, p: Picker, one: bool) -> Action {
        let Some(id) = p.targets.first().cloned() else {
            return Action::Consumed;
        };
        let Some(staged) = self.row_of(&id).and_then(|r| r.staged.clone()) else {
            return Action::Consumed;
        };
        self.follow = Some(id.clone());
        // A send claimed it and may have sent some of it (review of #610):
        // it is only dropped whole, and `u` never stages it again, or `w`
        // could send it twice.
        if staged.sending {
            self.note = Some(Message::info(
                "dropped it; it may have gone out, so check GitHub".to_owned(),
            ));
            return Action::Send(Command::TriageUnstage {
                items: vec![(id, None)],
            });
        }
        let at = p.choice.get();
        let mut writes = staged.writes.clone();
        if one && at < writes.len() {
            writes.remove(at);
        } else {
            writes.clear();
        }
        if writes.is_empty() {
            self.undo.push(Step::of(vec![(id.clone(), Some(staged))]));
            self.note = Some(Message::info(
                "dropped the decision; u stages it again".to_owned(),
            ));
            return Action::Send(Command::TriageUnstage {
                items: vec![(id, None)],
            });
        }
        let seen_updated = staged.seen_updated.clone();
        Action::Send(Command::TriageStage {
            items: vec![gic_core::triage::Stage {
                id,
                seen_updated,
                writes,
                leaves: Vec::new(),
            }],
        })
    }

    fn pick_typed(&mut self, mut p: Picker, text: &str) -> Action {
        let at = p.choice.get();
        match p.opts.get(at).map(|o| o.value.clone()) {
            Some(Value::TypeLogin) => {
                if text.is_empty()
                    || !text
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                {
                    p.problem = Some("a login is letters, digits and hyphens".into());
                    self.dialog = Some(Dialog::Pick(p));
                    return Action::Consumed;
                }
                self.remember(p.kind, &p.opts[at].label);
                self.decide(&p.targets, &Decision::Assign(text.to_owned()))
            }
            Some(Value::Date) => match gic_core::triage::parse_day(text) {
                Some(day_ms) => {
                    self.remember(p.kind, &p.opts[at].label);
                    self.snooze(&p.targets, day_ms + 9 * 3_600_000)
                }
                None => {
                    p.problem = Some("a date is YYYY-MM-DD".into());
                    self.dialog = Some(Dialog::Pick(p));
                    Action::Consumed
                }
            },
            _ => Action::Consumed,
        }
    }

    fn snooze(&mut self, targets: &[IssueId], until_ms: i64) -> Action {
        let mut items = Vec::new();
        for id in targets {
            if let Some(r) = self.row_of(id) {
                let activity = gic_core::triage::activity(&r.issue.record, &r.facts);
                items.push((id.clone(), until_ms, activity));
            }
        }
        self.follow = self.next_after(targets);
        self.marks.clear();
        self.note = Some(Message::info(format!(
            "snoozed until {} UTC; it comes back early on new activity that is not a bot's",
            gic_core::time::utc_minute(until_ms)
        )));
        Action::Send(Command::TriageSnooze { items })
    }

    fn pick_enter(&mut self, mut p: Picker) -> Action {
        let at = p.choice.get();
        let Some(opt) = p.opts.get(at).cloned() else {
            return Action::Consumed;
        };
        if opt.head {
            self.dialog = Some(Dialog::Pick(p));
            return Action::Consumed;
        }
        let checked = |p: &Picker, f: &dyn Fn(&Value) -> bool| -> Vec<Value> {
            p.opts
                .iter()
                .zip(&p.on)
                .filter(|(o, on)| **on && f(&o.value))
                .map(|(o, _)| o.value.clone())
                .collect()
        };
        match p.kind {
            Kind::Snooze => match opt.value {
                Value::Days(n) => {
                    self.remember(p.kind, &opt.label);
                    let now = self.now_ms.get();
                    self.snooze(&p.targets, now + n * DAY_MS)
                }
                Value::Date => {
                    p.input = Some(LineInput::default());
                    self.dialog = Some(Dialog::Pick(p));
                    Action::Consumed
                }
                _ => Action::Consumed,
            },
            Kind::Accept => {
                let kind = checked(&p, &|v| matches!(v, Value::Type(_)))
                    .into_iter()
                    .find_map(|v| match v {
                        Value::Type(t) => t,
                        _ => None,
                    });
                let labels = checked(&p, &|v| matches!(v, Value::Label(_)))
                    .into_iter()
                    .filter_map(|v| match v {
                        Value::Label(l) => Some(l),
                        _ => None,
                    })
                    .collect();
                self.remember(p.kind, &opt.label);
                self.decide(&p.targets, &Decision::Accept { kind, labels })
            }
            Kind::Labels => {
                let (mut on, mut off) = (Vec::new(), Vec::new());
                for (o, is_on) in p.opts.iter().zip(&p.on) {
                    if let Value::Label(l) = &o.value {
                        if *is_on {
                            on.push(l.clone());
                        } else {
                            off.push(l.clone());
                        }
                    }
                }
                self.remember(p.kind, &opt.label);
                self.decide(&p.targets, &Decision::Labels { on, off })
            }
            Kind::Spam => {
                let has = |v: &Value| checked(&p, &|x| x == v).len() == 1;
                let minimize = if has(&Value::MinimizeSpam) {
                    Some(Minimize::Spam)
                } else if has(&Value::MinimizeLow) {
                    Some(Minimize::LowQuality)
                } else {
                    None
                };
                let d = Decision::Spam {
                    minimize,
                    close: has(&Value::CloseIt),
                    lock: has(&Value::LockIt),
                };
                self.decide(&p.targets, &d)
            }
            Kind::Assign => match opt.value {
                Value::Login(l) => {
                    self.remember(p.kind, &opt.label);
                    self.decide(&p.targets, &Decision::Assign(l))
                }
                Value::TypeLogin => {
                    p.input = Some(LineInput::default());
                    self.dialog = Some(Dialog::Pick(p));
                    Action::Consumed
                }
                _ => Action::Consumed,
            },
            Kind::Transfer => match opt.value {
                Value::Repo(to) => {
                    self.remember(p.kind, &opt.label);
                    self.decide(&p.targets, &Decision::Transfer(to))
                }
                _ => Action::Consumed,
            },
            Kind::Close => {
                self.remember(p.kind, &opt.label);
                match opt.value {
                    Value::Done => {
                        self.decide(&p.targets, &Decision::Close(CloseWhy::Completed, None))
                    }
                    Value::NotPlanned => {
                        self.decide(&p.targets, &Decision::Close(CloseWhy::NotPlanned, None))
                    }
                    Value::DoneWithText | Value::NotPlannedWithText => {
                        let why = if opt.value == Value::DoneWithText {
                            CloseWhy::Completed
                        } else {
                            CloseWhy::NotPlanned
                        };
                        self.dialog = Some(Dialog::Pick(p));
                        self.reply_picker(Kind::CloseText(why))
                    }
                    _ => Action::Consumed,
                }
            }
            Kind::Info | Kind::Comment | Kind::CloseText(_) => {
                self.remember(p.kind, &opt.label);
                let reporter = self
                    .row_of(p.targets.first().unwrap_or(&dummy_id()))
                    .map(|r| r.issue.record.author_login.clone());
                let body = match &opt.value {
                    Value::Reply(i) => {
                        self.replies.as_ref().and_then(|(r, _)| r.get(*i)).map(|r| {
                            let repo = p
                                .targets
                                .first()
                                .and_then(|id| self.row_of(id))
                                .map(|r| r.issue.record.repo.full_name.clone())
                                .unwrap_or_default();
                            gic_core::triage::fill(
                                &r.body,
                                reporter.clone().flatten().as_deref(),
                                &repo,
                                None,
                            )
                        })
                    }
                    Value::Editor => {
                        self.edit = Some(match p.kind {
                            Kind::Info => EditFor::Info(p.targets.clone()),
                            Kind::CloseText(why) => EditFor::Close(p.targets.clone(), why),
                            _ => EditFor::Comment(p.targets.clone()),
                        });
                        return Action::Edit(String::new());
                    }
                    _ => None,
                };
                match (p.kind, body) {
                    (Kind::Info, body) => self.decide(&p.targets, &Decision::Info(body)),
                    (Kind::CloseText(why), body) => {
                        self.decide(&p.targets, &Decision::Close(why, body))
                    }
                    (_, Some(body)) => self.decide(&p.targets, &Decision::Comment(body)),
                    (_, None) => Action::Consumed,
                }
            }
            Kind::Staged => {
                self.dialog = Some(Dialog::Pick(p));
                Action::Consumed
            }
        }
    }

    fn dup_key(&mut self, mut d: DupPicker, key: KeyEvent) -> Action {
        let rows = d.similar.len() + 1;
        match key.code {
            KeyCode::Esc => return Action::Consumed,
            KeyCode::Tab => d.comment = !d.comment,
            KeyCode::Up | KeyCode::Down => {
                d.choice.key(&key, rows);
            }
            KeyCode::Enter => {
                let typed = d.input.value().trim().trim_start_matches('#').to_owned();
                let of = if typed.is_empty() {
                    d.similar
                        .get(d.choice.get())
                        .map(|s| format!("{}#{}", s.full_name, s.number))
                } else if let Ok(n) = typed
                    .parse::<u64>()
                    .map_err(|_| ())
                    .and_then(|n| if n > 0 { Ok(n) } else { Err(()) })
                {
                    d.targets
                        .first()
                        .and_then(|id| self.row_of(id))
                        .map(|r| format!("{}#{n}", r.issue.record.repo.full_name))
                } else if gic_core::grammar::IssueTarget::parse(&typed).is_ok() {
                    Some(typed.clone())
                } else {
                    d.problem = Some("type a number, #123 or owner/repo#123".into());
                    None
                };
                if let Some(of) = of {
                    let targets = d.targets.clone();
                    let comment = d.comment;
                    return self.decide(&targets, &Decision::Duplicate { of, comment });
                }
            }
            _ => {
                if matches!(d.input.handle_key(key), InputOutcome::Changed) {
                    d.problem = None;
                    d.choice = Choice::at(d.similar.len());
                }
            }
        }
        self.dialog = Some(Dialog::Dup(d));
        Action::Consumed
    }

    /// Keys of the send dialog, as in every write's dialog: `y` and `Y`
    /// send, `n`, `q`, Esc, Enter and Ctrl-C close, and another key never
    /// closes it.
    fn send_key(&mut self, s: Send, key: KeyEvent) -> Action {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        let closes = match key.code {
            KeyCode::Char('n' | 'N' | 'q') => plain,
            KeyCode::Char('c') => key.modifiers.contains(KeyModifiers::CONTROL),
            KeyCode::Esc | KeyCode::Enter => true,
            _ => false,
        };
        match s {
            Send::Reading { .. } if closes => Action::Consumed,
            Send::Reading { early } => {
                let early = early || (plain && matches!(key.code, KeyCode::Char('y' | 'Y')));
                self.dialog = Some(Dialog::Send(Send::Reading { early }));
                Action::Consumed
            }
            Send::Ready { .. } if closes => Action::Consumed,
            Send::Ready { batch, mut kept } => {
                let list = self.list.get_mut();
                match key.code {
                    KeyCode::Char('y' | 'Y') if plain && self.shown.get() => {
                        let held: Vec<IssueId> = (batch.issues.iter())
                            .filter(|i| i.changed.is_some() && i.refused.is_none())
                            .filter(|i| !kept.contains(&i.id))
                            .map(|i| i.id.clone())
                            .collect();
                        self.dialog = Some(Dialog::Send(Send::Sending {
                            batch: batch.clone(),
                            sent: None,
                        }));
                        return Action::Send(Command::TriageSend { batch, held });
                    }
                    // Not for an issue that is not on the screen.
                    KeyCode::Char('k') if plain && list.any_changed() => {
                        if let Some(c) = list.chosen()
                            && kept.insert(c.id.clone())
                        {
                            list.keep_chosen();
                            // It changes what `y` sends.
                            self.shown.set(false);
                        }
                    }
                    KeyCode::Char('d') if plain => {
                        if let Some(c) = list.chosen() {
                            let (id, name) = (c.id.clone(), clean(&c.reference));
                            let staged = self.row_of(&id).and_then(|r| r.staged.clone());
                            self.undo.push(Step::of(vec![(id.clone(), staged)]));
                            self.note = Some(Message::info(format!(
                                "dropped the decision on {name}; u stages it again"
                            )));
                            return Action::Send(Command::TriageUnstage {
                                items: vec![(id, None)],
                            });
                        }
                    }
                    KeyCode::Char('j') | KeyCode::Down => list.step(true),
                    KeyCode::Char('k') | KeyCode::Up => list.step(false),
                    KeyCode::PageDown | KeyCode::Char(' ') => list.page_by(true),
                    KeyCode::PageUp => list.page_by(false),
                    _ => {}
                }
                self.dialog = Some(Dialog::Send(Send::Ready { batch, kept }));
                Action::Consumed
            }
            Send::Sending { batch, sent } => {
                // A write on its way cannot be called back.
                self.dialog = Some(Dialog::Send(Send::Sending { batch, sent }));
                Action::Consumed
            }
            Send::Done(_) | Send::Refused(_) => match key.code {
                KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q' | 'n') => Action::Consumed,
                // The dialog closes: the staged inverse shows in STAGED.
                KeyCode::Char('u') if matches!(&s, Send::Done(sent) if self.offers(sent)) => {
                    self.undo()
                }
                _ => {
                    self.dialog = Some(Dialog::Send(s));
                    Action::Consumed
                }
            },
        }
    }

    /// The editor closed with the text for a decision.
    pub fn edited(&mut self, text: std::result::Result<String, String>) -> Action {
        let Some(edit) = self.edit.take() else {
            return Action::None;
        };
        let text = match text {
            Ok(t) => t,
            Err(e) => {
                self.note = Some(Message::failure(e));
                return Action::Consumed;
            }
        };
        let body = match gic_core::review::check_body(&text) {
            Ok(b) => b.text,
            Err(e) => {
                self.note = Some(Message::failure(format!("{e}; nothing was staged")));
                return Action::Consumed;
            }
        };
        match edit {
            EditFor::Info(t) => self.decide(&t, &Decision::Info(Some(body))),
            EditFor::Close(t, why) => self.decide(&t, &Decision::Close(why, Some(body))),
            EditFor::Comment(t) => self.decide(&t, &Decision::Comment(body)),
        }
    }

    /// The session staged nothing: the inverse on its way is kept, and
    /// the tab says so (#684).
    fn unstaged_inverse(&mut self, done: &[StagedNow]) -> bool {
        let Some(item) = self.staging.take_if(|_| done.is_empty()) else {
            return false;
        };
        let why = self.not_staged_words(None);
        self.note = Some(Message::failure(why.clone()));
        // In the issue view no banner, and no `u` for it.
        if self.only.is_none() {
            self.not_staged = Some((item.id.clone(), why));
        }
        self.inverse.push(item);
        true
    }

    /// The session said just now that it staged no inverse, not yet why.
    fn unstaged_now(&self) -> bool {
        (self.not_staged.as_ref()).is_some_and(|(_, w)| *w == self.not_staged_words(None))
    }

    /// In the issue view `u` is no key: it says what is so.
    fn not_staged_words(&self, why: Option<&str>) -> String {
        let why = why.map(|w| format!(": {}", clean(w))).unwrap_or_default();
        let next = match self.only {
            Some(_) => "nothing went to GitHub",
            None => "u tries again",
        };
        format!("the inverse was not staged{why}; {next}")
    }

    /// An inverse of this send is still here: `u` in its dialog stages it.
    fn offers(&self, sent: &Sent) -> bool {
        self.undo.is_empty()
            && self.inverse.last().is_some_and(|x| {
                (sent.issues.iter())
                    .any(|i| i.id == x.id && i.updated == x.updated && i.inverse == x.writes)
            })
    }

    pub fn update(&mut self, event: &Update) {
        match event {
            Update::TriageQueue(q) => self.set_queue(q.clone()),
            // Why, right after it: a later failure is another one.
            Update::TriageFailed(why) if self.unstaged_now() => {
                let why = self.not_staged_words(Some(why));
                self.note = Some(Message::failure(why.clone()));
                if let Some((_, words)) = &mut self.not_staged {
                    *words = why;
                }
            }
            Update::TriageFailed(why) => {
                self.failed = Some(why.clone());
                self.note = Some(Message::failure(format!("{}: {}", "triage", clean(why))));
            }
            Update::TriageStaged(done) if self.unstaged_inverse(done) => {}
            Update::TriageStaged(done) if !done.is_empty() => {
                let ours = (self.staging).take_if(|x| done.iter().any(|d| x.is(d)));
                // Staged from another view on the stack: this one holds the
                // same inverse (review of #734).
                let inverse = ours.clone().or_else(|| {
                    let at = (self.inverse.iter()).position(|x| done.iter().any(|d| x.is(d)))?;
                    Some(self.inverse.remove(at))
                });
                self.undo.push(Step {
                    items: (done.iter())
                        .map(|d| (d.id.clone(), d.before.clone()))
                        .collect(),
                    inverse: inverse.clone(),
                });
                self.not_staged = None;
                if let Some(x) = ours {
                    let words: Vec<String> = x.writes.iter().map(Write::words).collect();
                    // In the issue view its confirm is on screen next.
                    let next = match self.only {
                        Some(_) => "",
                        None => "; w sends it",
                    };
                    self.note = Some(Message::info(format!(
                        "staged the inverse: {}{next}",
                        words.join(" \u{b7} ")
                    )));
                    self.follow = Some(x.id);
                }
                // The other sent decisions keep their inverses.
                if inverse.is_none() {
                    self.inverse.clear();
                }
                if self
                    .only
                    .as_ref()
                    .is_some_and(|id| done.iter().any(|d| d.id == *id))
                {
                    self.confirm = true;
                }
            }
            Update::TriageReplies { replies, error } => {
                self.replies = Some((replies.clone(), error.clone()));
                if let Some(kind) = self.replies_for.take()
                    && matches!(self.dialog, Some(Dialog::Pick(ref p)) if p.kind == kind)
                {
                    let _ = self.show_replies(kind);
                }
            }
            Update::TriagePrepared(batch) => {
                if let Some(Dialog::Send(Send::Reading { .. })) = &self.dialog {
                    self.shown.set(false);
                    *self.list.get_mut() = SendList::default();
                    self.dialog = Some(Dialog::Send(Send::Ready {
                        batch: batch.clone(),
                        kept: HashSet::new(),
                    }));
                }
            }
            Update::TriageRefused(why) => {
                if matches!(self.dialog, Some(Dialog::Send(_))) {
                    self.dialog = Some(Dialog::Send(Send::Refused(why.clone())));
                } else {
                    self.note = Some(Message::failure(clean(why)));
                }
            }
            Update::TriageSent(sent) => {
                if sent.done {
                    for i in &sent.issues {
                        if !i.inverse.is_empty() {
                            self.not_staged = None;
                            self.inverse.push(Inverse {
                                id: i.id.clone(),
                                updated: i.updated.clone(),
                                writes: i.inverse.clone(),
                                stays: i.stays.clone(),
                            });
                        }
                    }
                    self.undo.clear();
                }
                // The send of this view: another one on the stack shows its
                // own dialog (#747).
                if let Some(Dialog::Send(Send::Sending { batch, .. })) = &self.dialog {
                    self.dialog = Some(Dialog::Send(if sent.done {
                        Send::Done(sent.clone())
                    } else {
                        Send::Sending {
                            batch: batch.clone(),
                            sent: Some(sent.clone()),
                        }
                    }));
                }
            }
            _ => {}
        }
    }
}

fn dummy_id() -> IssueId {
    IssueId {
        host: gic_proto::Host::github_com(),
        repo_db_id: 1,
        number: 1,
    }
}

/// A dialog's title, its keys, its lines and the chosen line.
/// `⋯ 3 more lines`.
fn more_lines(n: usize, t: &Theme) -> String {
    let lines = if n == 1 { "line" } else { "lines" };
    format!("{} {n} more {lines}", t.icons.ellipsis)
}

type DialogText = (
    String,
    Vec<(&'static str, &'static str)>,
    Vec<Line<'static>>,
    Option<usize>,
);

/// The pane's label column (the mockup's): `Reporter` and `Comments`
/// need a space after them.
const LABEL: usize = 9;

/// `label` in its column, then `value`, wrapped under the value.
fn fact(label: &str, value: Vec<Span<'static>>, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    let lead = LABEL + 1;
    super::text::wrap_fact(&Line::from(value), cols.saturating_sub(lead))
        .into_iter()
        .enumerate()
        .map(|(i, mut row)| {
            let head = if i == 0 {
                Span::styled(format!(" {label:<LABEL$}"), t.faint)
            } else {
                Span::raw(" ".repeat(lead))
            };
            row.spans.insert(0, head);
            row
        })
        .collect()
}

/// The pane: its scroll, the issue it shows and that issue's text.
#[derive(Default)]
struct Pane {
    draw: super::preview::Preview,
    of: std::cell::RefCell<Option<IssueId>>,
    text: std::cell::RefCell<Option<PaneText>>,
}

/// An issue's text in the pane, wrapped once: each wrap costs more than
/// a frame has (NEX-55).
struct PaneText {
    id: IssueId,
    cols: usize,
    stamp: u32,
    /// Its ages read the same at these times.
    now_ms: std::ops::Range<i64>,
    rows: std::rc::Rc<Vec<Line<'static>>>,
}

impl Pane {
    fn text(&self, row: &Row, ctx: &Ctx<'_>, cols: usize) -> std::rc::Rc<Vec<Line<'static>>> {
        let (id, stamp) = (&row.issue.id, ctx.theme.stamp());
        if let Some(kept) = self.text.borrow().as_ref().filter(|k| {
            k.id == *id && k.cols == cols && k.stamp == stamp && k.now_ms.contains(&ctx.now_ms)
        }) {
            return kept.rows.clone();
        }
        let (rows, until) = pane_text(row, ctx, cols);
        let rows = std::rc::Rc::new(rows);
        self.text.replace(Some(PaneText {
            id: id.clone(),
            cols,
            stamp,
            now_ms: ctx.now_ms..until,
            rows: rows.clone(),
        }));
        rows
    }
}

/// The most lines of a description and of one comment in the pane, and
/// the most rows they take: GitHub's limit is 65,536 characters, which
/// can be one line.
const BODY_LINES: usize = 40;
const BODY_ROWS: usize = 200;
const WORDS_LINES: usize = 8;
const WORDS_ROWS: usize = 40;

/// `text` in `out`, wrapped, up to `most` lines and rows; a mark says
/// that more is not shown. Hidden characters are counted at each line.
fn host_text(
    out: &mut Vec<Line<'static>>,
    text: &str,
    most: (usize, usize),
    cols: usize,
    t: &Theme,
) {
    let (lines, rows) = most;
    let from = out.len();
    let mut cut = text.lines().nth(lines).is_some();
    // The hidden characters of a line that is not shown whole.
    let mut unshown = 0;
    let mark = |hidden: usize| {
        let words = format!(" {} {hidden}", t.icons.hidden);
        (hidden > 0).then(|| Span::styled(words, t.warn))
    };
    for l in text.lines().take(lines) {
        let left = rows.saturating_sub(out.len() - from);
        if left == 0 {
            cut = true;
            break;
        }
        let hidden = gic_core::text::hidden_chars(l, false);
        let (wrapped, more) = first_rows(l, left, cols, mark(hidden));
        out.extend(wrapped);
        if more {
            unshown = hidden;
            cut = true;
            break;
        }
    }
    if cut {
        let words = format!(" {} more not shown", t.icons.ellipsis);
        let mut spans = vec![Span::styled(words, t.muted)];
        spans.extend(mark(unshown));
        out.push(Line::from(spans));
    }
}

/// The first `most` rows of `line`, and whether more follow; `end` after
/// a line that shows whole.
fn first_rows(
    line: &str,
    most: usize,
    cols: usize,
    end: Option<Span<'static>>,
) -> (Vec<Line<'static>>, bool) {
    // A row holds `cols` characters or fewer, but for those with no cell.
    let mut chars = (most + 1).saturating_mul(cols.max(1));
    loop {
        let cut = line.char_indices().nth(chars).map(|(i, _)| i);
        let mut spans = vec![Span::raw(clean(&line[..cut.unwrap_or(line.len())]))];
        if cut.is_none() {
            spans.extend(end.clone());
        }
        let (rows, more) = super::preview::padded_to(&Line::from(spans), cols, most);
        if more || cut.is_none() {
            return (rows, more);
        }
        chars = chars.saturating_mul(2);
    }
}

/// The text under the pane's facts: the description, the last words; and
/// the time until which its ages read the same.
fn pane_text(row: &Row, ctx: &Ctx<'_>, cols: usize) -> (Vec<Line<'static>>, i64) {
    let (t, now) = (ctx.theme, ctx.now_ms);
    let mut until = i64::MAX;
    let r = &row.issue.record;
    let mut lines = Vec::new();
    let body = r.body.as_deref().unwrap_or_default();
    if body.trim().is_empty() {
        lines.push(Line::styled(" No description.", t.muted));
    } else {
        host_text(&mut lines, body, (BODY_LINES, BODY_ROWS), cols, t);
    }
    let words: Vec<(&gic_core::triage::Said, &str)> = row
        .facts
        .recent
        .iter()
        .filter_map(|(id, body)| {
            let s = row.facts.said.iter().find(|s| s.node_id == *id)?;
            (s.kind != gic_proto::AuthorKind::Bot).then_some((s, body.as_str()))
        })
        .collect();
    if !words.is_empty() {
        lines.push(Line::raw(""));
        lines.push(section_head("LAST WORDS", "", cols, t));
        for (s, body) in words {
            until = until.min(gic_core::time::age_changes_at(now, s.at_ms));
            let who = gic_core::triage::Who::word(match s.association.as_str() {
                "OWNER" | "MEMBER" | "COLLABORATOR" => Who::Member,
                _ if s.login == r.author_login => Who::Reporter,
                _ => Who::Other,
            });
            lines.extend(padded(
                &Line::styled(
                    format!(
                        "{} ({who}) \u{b7} {}",
                        super::text::author(s.login.as_deref(), s.kind, ctx.me),
                        ago(now, s.at_ms)
                    ),
                    t.muted,
                ),
                cols,
            ));
            if s.minimized {
                lines.push(Line::styled(" hidden on GitHub", t.faint));
                continue;
            }
            host_text(&mut lines, body, (WORDS_LINES, WORDS_ROWS), cols, t);
        }
    }
    (lines, until)
}

/// WAIT's text and tone: warn from `warn_ms`, alert from `alert_ms`.
fn wait_cell(row: &Row, q: &Queue, now: i64, t: &Theme) -> (String, Style) {
    // Not known whether it still waits (#645): never a wait that grows.
    if row.known != Known::Current {
        return (t.icons.unknown.to_owned(), t.warn);
    }
    match row.wait_from_ms() {
        Some(from) => {
            let waited = now - from;
            let tone = if waited >= q.alert_ms {
                t.alert
            } else if waited >= q.warn_ms {
                t.warn
            } else {
                t.muted
            };
            (age(now, from), tone)
        }
        None => (String::new(), t.muted),
    }
}

/// LAST: who wrote the newest comment and when; `none` with no comment.
fn last_text(row: &Row, now: i64) -> String {
    match row.judged.last {
        Some((who, at)) => format!("{} {}", who.word(), age(now, at)),
        None => "none".into(),
    }
}

/// WHY: the rule and the tags; a staged row says its writes.
fn why_text(row: &Row) -> (String, bool) {
    if let Some(s) = &row.staged {
        let words: Vec<String> = s.writes.iter().map(Write::words).collect();
        if s.sending {
            // A send claimed it and did not end (review of #610).
            return (
                format!(
                    "may have gone out: check GitHub, Enter then D drops it \u{b7} {}",
                    words.join(" \u{b7} ")
                ),
                true,
            );
        }
        let known = row
            .known
            .words()
            .map_or(String::new(), |w| format!("{w} \u{b7} "));
        return (format!("{known}\u{2192} {}", words.join(" \u{b7} ")), true);
    }
    let mut parts: Vec<String> = row.known.words().map(str::to_owned).into_iter().collect();
    parts.extend(row.judged.rules.iter().map(|r| r.words().to_owned()));
    parts.extend(row.tags.iter().map(gic_core::triage::Tag::words));
    (parts.join(" \u{b7} "), false)
}

impl TriageTab {
    /// The note after the tabs: the repos and the order, or what is
    /// staged.
    pub fn title_note(&self) -> String {
        let Some(q) = &self.queue else {
            return "oldest wait first".into();
        };
        let repos = q.triaged();
        let lead = if repos == 0 {
            String::new()
        } else {
            format!("{} \u{b7} ", count(repos as u64, "repo", "repos"))
        };
        let note = match q.staged() {
            0 if !self.marks.is_empty() => format!("{lead}{} marked", self.marks.len()),
            0 => format!("{lead}oldest wait first"),
            n => format!("{lead}{n} staged, w sends"),
        };
        let note = match q.not_read() {
            0 => note,
            n => format!("{note} \u{b7} {n} not read again"),
        };
        match q.decisions_not_shown {
            0 => note,
            n => format!(
                "{note} \u{b7} {}: check GitHub",
                count(n as u64, "decision not shown", "decisions not shown")
            ),
        }
    }

    /// The tab's sync, for the header's freshness.
    pub fn sync(&self) -> Option<&gic_core::cache::SyncStatus> {
        self.queue.as_ref().and_then(|q| q.sync.as_ref())
    }

    /// Repos whose last read failed, by name.
    fn failed_repos(&self) -> Vec<String> {
        self.queue
            .iter()
            .flat_map(|q| q.repos.iter())
            .filter(|r| r.triaged && r.sync.as_ref().is_some_and(|s| s.last_error.is_some()))
            .map(|r| clean(&r.full_name))
            .collect()
    }

    /// The last read of the cache failed.
    pub fn failed(&self) -> bool {
        self.failed.is_some()
    }

    /// The banner: the tab's sync failed, or a repo's read did.
    pub fn banner(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        if let Some(why) = &self.failed {
            return Some(super::form::banner(
                &format!("cannot read the cache: {}", clean(why)),
                t,
            ));
        }
        // The app's banner says that nothing can be read (#774).
        let failed = (self.sync().filter(|_| ctx.blocked.is_none()))
            .and_then(|s| super::form::sync_banner(s, ctx.now_ms, t));
        if failed.is_some() {
            return failed;
        }
        let on = |style: Style| t.surface.patch(style);
        let failed = self.failed_repos();
        if failed.is_empty() {
            // Only while it is the next thing `u` does.
            return (self.not_staged.as_ref())
                .filter(|(id, _)| {
                    self.undo.is_empty() && self.inverse.last().is_some_and(|x| x.id == *id)
                })
                .map(|(_, why)| super::form::banner(why, t));
        }
        Some(
            Line::from(Span::styled(
                format!(
                    " {} read failed: {} \u{b7} rows not read are from an earlier read ",
                    t.icons.error,
                    failed.join(", ")
                ),
                on(t.warn),
            ))
            .style(t.surface),
        )
    }

    /// Rows show: the banner over them takes one line.
    pub fn has_rows(&self) -> bool {
        !self.rows.is_empty()
    }

    /// The list, the pane and the dialog.
    pub fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, pane_on: bool) {
        let t = ctx.theme;
        self.now_ms.set(ctx.now_ms);
        let Some(q) = self.queue.as_deref() else {
            super::form::draw(
                frame,
                area,
                vec![match ctx.blocked {
                    // The banner says why (NEX-224).
                    _ if self.failed.is_some() => super::form::says("Not read", &[], t),
                    Some(b) => b.not_read(t),
                    None => super::form::loading("the triage queue", t),
                }],
            );
            self.render_dialog(frame, ctx);
            return;
        };
        if self.rows.is_empty() {
            super::form::draw(frame, area, self.empty_text(q, ctx));
            self.render_dialog(frame, ctx);
            return;
        }
        let (list, pane) = match self.selected() {
            Some(row) if pane_on => {
                let (list, pane) = super::preview::place(frame, area, t);
                (list, Some((pane, row)))
            }
            _ => (area, None),
        };
        if let Some((pane, row)) = pane {
            self.render_pane(frame, pane, row, ctx);
        }
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(list);
        let view = self
            .viewport
            .get()
            .resize(usize::from(body.height), self.slots.len())
            .follow(
                self.cursor
                    .selected()
                    .and_then(|p| self.row_slot.get(p).copied()),
            );
        // The lane's head stays on screen above its first row.
        let view = match self
            .cursor
            .selected()
            .and_then(|p| self.row_slot.get(p).copied())
        {
            Some(s) if s == view.offset + 1 || s == view.offset => {
                let lane_head = (0..=s)
                    .rev()
                    .find(|i| matches!(self.slots[*i], Slot::Lane(_)))
                    .unwrap_or(view.offset);
                Viewport {
                    offset: view.offset.min(lane_head),
                    ..view
                }
            }
            _ => view,
        };
        self.viewport.set(view);
        let one_repo = q.triaged() == 1;
        let whole = list.width == area.width;
        let c = Columns::of(list.width, whole, one_repo, self.widest);
        frame.render_widget(crate::components::text::Row(header_line(&c, t)), head);
        let lines: Vec<Line<'static>> = view
            .range()
            .map(|i| self.slot_line(self.slots[i], q, &c, ctx))
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        // The cursor for screen readers (NEX-85), unless a dialog is open.
        if self.dialog.is_none()
            && let Some(s) = self
                .cursor
                .selected()
                .and_then(|p| self.row_slot.get(p))
                .and_then(|s| s.checked_sub(view.offset))
        {
            ctx.select_row(body, s);
        }
        self.render_dialog(frame, ctx);
    }

    fn slot_line(&self, slot: Slot, q: &Queue, c: &Columns, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        match slot {
            Slot::Blank => Line::raw(""),
            Slot::Lane(li) => {
                let (lane, rows) = &q.lanes[li];
                let mut spans = vec![
                    Span::styled(format!("  {}", lane.title()), t.title),
                    Span::styled(format!("  {}", rows.len()), t.muted),
                ];
                if *lane == Lane::Staged {
                    spans.push(Span::styled(
                        "  \u{b7} u undoes the last \u{b7} enter edits \u{b7} w sends",
                        t.faint,
                    ));
                }
                Line::from(spans)
            }
            Slot::OnReporter => {
                let longest = q.on_reporter.first().map(|(_, at)| age(now, *at));
                let unknown = match q.on_reporter_unknown {
                    0 => String::new(),
                    n => format!(" \u{b7} {n} not known"),
                };
                Line::styled(
                    format!(
                        "  {} WAITING ON REPORTER {}{}{unknown}",
                        t.icons.folded,
                        q.on_reporter.len(),
                        longest.map_or(String::new(), |a| format!(" \u{b7} longest {a}"))
                    ),
                    t.muted,
                )
            }
            Slot::Snoozed => {
                let next = q
                    .snoozed
                    .first()
                    .map(|(_, at)| format!(" \u{b7} next wakes in {}", age(*at, now)));
                Line::styled(
                    format!(
                        "  {} SNOOZED {}{}",
                        t.icons.folded,
                        q.snoozed.len(),
                        next.unwrap_or_default()
                    ),
                    t.muted,
                )
            }
            Slot::Row(pos) => {
                let Some(row) = self.row(pos) else {
                    return Line::raw("");
                };
                let selected = self.cursor.selected() == Some(pos);
                let line = row_line(row, q, c, self.marks.contains(&row.issue.id), selected, ctx);
                if selected {
                    line.style(t.selected)
                } else {
                    line
                }
            }
        }
    }

    /// The tab with no row: why, never a blank list.
    fn empty_text(&self, q: &Queue, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let synced = q.sync.as_ref().and_then(|s| s.last_synced_at_ms);
        let mut out = Vec::new();
        let says = |s: &str, hints: &[(&'static str, &str)]| super::form::says(s, hints, t);
        if q.triaged() == 0 {
            match (synced, ctx.blocked) {
                // No read runs, so none is claimed (NEX-224).
                (None, Some(b)) => out.push(b.not_read(t)),
                (None, None) if q.unknown_repos > 0 || q.repos.is_empty() => {
                    out.push(super::form::loading("which repos you can triage", t));
                }
                _ => {
                    // What gic knows of each repo, never more (#776): a
                    // permission it did not read is not known.
                    let known = q.repos.iter().filter_map(|r| r.permission.as_deref());
                    let low = (known.clone())
                        .filter(|p| !gic_core::triage::can_triage(p))
                        .count();
                    let off = known.filter(|p| gic_core::triage::can_triage(p)).count();
                    let mut parts = Vec::new();
                    if low > 0 {
                        parts.push(format!(
                            "{} less than triage permission",
                            count(low as u64, "gives you", "give you")
                        ));
                    }
                    if off > 0 {
                        parts.push(format!(
                            "{} no issues (archived, or issues off)",
                            count(off as u64, "takes", "take")
                        ));
                    }
                    if q.unknown_repos > 0 {
                        parts.push(format!("{} not known", q.unknown_repos));
                    }
                    out.push(says(
                        if q.unknown_repos > 0 {
                            "No repo that gic knows you can triage"
                        } else {
                            "No repo here that you can triage"
                        },
                        &[],
                    ));
                    let looked = count(q.repos.len() as u64, "repo", "repos");
                    let said = match parts.is_empty() {
                        true => format!("gic looked at {looked}."),
                        false => format!("gic looked at {looked}: {}.", parts.join(", ")),
                    };
                    out.push(says(&said, &[]));
                    out.push(Line::raw(""));
                    out.push(says("Add a repo you triage to config.toml:", &[]));
                    // The config to write, in the keys' tone.
                    out.push(Line::styled(
                        "   [issues.triage]  repos = [\"owner/name\"]",
                        t.key,
                    ));
                }
            }
            return out;
        }
        out.push(says("Nothing waits on you", &[]));
        let mut facts = vec![count(q.triaged() as u64, "repo", "repos")];
        facts.push(format!("{} waiting on a reporter", q.on_reporter.len()));
        if q.on_reporter_unknown > 0 {
            facts.push(format!("{} not known", q.on_reporter_unknown));
        }
        facts.push(format!("{} snoozed", q.snoozed.len()));
        facts.push(match synced {
            Some(at) => format!("synced {}", ago(now, at)),
            None => "not synced yet".into(),
        });
        out.push(says(&facts.join(" \u{b7} "), &[]));
        if q.unknown_repos > 0 {
            out.push(super::form::warns(
                &format!(
                    "{} not read yet: they count {}",
                    count(q.unknown_repos as u64, "repo", "repos"),
                    t.icons.unknown
                ),
                t,
            ));
        }
        // A read cut at the limit (review of #610): older issues are not
        // known, so "nothing waits" holds only for what was read.
        let part = |small: bool| {
            q.repos
                .iter()
                .filter(|r| r.triaged)
                .filter_map(|r| r.sync.as_ref())
                .filter(|s| s.complete == Some(false))
                .filter(|s| {
                    s.total
                        .is_some_and(|t| t <= gic_core::triage::REPO_LIMIT as u64)
                        == small
                })
                .count()
        };
        // A small repo has no older issues: its issues changed while gic
        // read them (#645).
        let moved = part(true);
        if moved > 0 {
            out.push(super::form::warns(
                &format!(
                    "{} read in part: the issues changed during the read; sync again",
                    count(moved as u64, "repo", "repos"),
                ),
                t,
            ));
        }
        let cut = part(false);
        if cut > 0 {
            out.push(super::form::warns(
                &format!(
                    "{} read in part: the newest {} open issues each; older ones are not known",
                    count(cut as u64, "repo", "repos"),
                    gic_core::triage::REPO_LIMIT
                ),
                t,
            ));
        }
        out.push(Line::raw(""));
        // The first tab as the config names it (#684); with the Triage tab
        // alone there is none.
        let first = (self.first_tab.as_ref()).map(|t| format!("shows {}", clean(t)));
        let mut next = Vec::new();
        if let Some(first) = &first {
            next.push(("1", first.as_str()));
        }
        next.push((":next", "shows your reviews"));
        out.push(says("Next", &next));
        out
    }

    /// The pane: who spoke, the facts, how old they are, the description,
    /// the last words.
    fn render_pane(&self, frame: &mut Frame, area: Rect, row: &Row, ctx: &Ctx<'_>) {
        let widths = super::preview::Cols::of(area.width);
        let top = super::preview::Top {
            title: Some(row.issue.record.title.clone()),
            lines: self.pane_facts(row, ctx, widths),
            size: None,
            size_later: false,
        };
        let age = format!("data from {}", ago(ctx.now_ms, row.facts_at_ms));
        // Another issue shows from its top.
        if self.pane.of.borrow().as_ref() != Some(&row.issue.id) {
            self.pane.of.replace(Some(row.issue.id.clone()));
            self.pane.draw.to_top();
        }
        let text = self.pane.text(row, ctx, widths.whole);
        self.pane
            .draw
            .render_text(frame, area, top, (age, String::new()), text, ctx);
    }

    /// The ref line, then the facts: one list in a pane at the right, two
    /// columns of it in a pane below the rows (#735).
    fn pane_facts(
        &self,
        row: &Row,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let (cols, below) = (widths.fact, widths.two());
        let r = &row.issue.record;
        let j = &row.judged;
        let mut lines = Vec::new();
        let reporter = super::text::author(r.author_login.as_deref(), r.author_kind, ctx.me);
        let mut parts = vec![
            format!("{}#{}", clean(&r.repo.full_name), r.number),
            match row.known {
                Known::NotRead => format!("{} open or closed not known", t.icons.unknown),
                Known::Left => row.issue.standing().words().to_owned(),
                Known::Current | Known::Changed => "open".to_owned(),
            },
            reporter.clone(),
        ];
        if row.tags.contains(&gic_core::triage::Tag::FirstTime) {
            parts.push("first-time contributor".into());
        }
        parts.push(ago(now, r.created_at_ms));
        let whole = widths.whole;
        lines.extend(padded(
            &Line::styled(parts.join(" \u{b7} "), t.muted),
            whole,
        ));
        if !below {
            lines.push(Line::raw(""));
        }
        if row.known != Known::Current {
            let words = match row.known {
                Known::NotRead => format!(
                    "Not read again: last read open {}. Open it with o to see.",
                    ago(now, row.open_at_ms)
                ),
                Known::Left => "Not open now: it closed, moved or was deleted.".into(),
                _ => "GitHub updated it since gic read it: who spoke last is not known.".into(),
            };
            lines.extend(padded(&Line::styled(words, t.warn), whole));
            if !below {
                lines.push(Line::raw(""));
            }
        }
        // Below the rows each row counts: no head, and no blank row in the
        // facts, so the two columns are of one height.
        lines.push(if below {
            Line::raw("")
        } else {
            section_head("WHO SPOKE", "", cols, t)
        });
        let member = match (&j.first_reply, j.member_known) {
            (_, false) => vec![Span::styled(
                "member reply: not known (older comments or events not read)",
                t.muted,
            )],
            (gic_core::triage::FirstReply::Yes { login, at_ms }, _) => {
                // In half a pane the two fit one row without the words.
                let after = if below { "" } else { " after it opened" };
                let mut s = vec![Span::raw(format!(
                    "first {} +{}{after}",
                    super::text::author(Some(login), gic_proto::AuthorKind::Unknown, ctx.me),
                    age(*at_ms, r.created_at_ms)
                ))];
                if let Some((Some(l), at)) = &j.last_member {
                    s.push(Span::styled(
                        format!(
                            " \u{b7} last {} {}",
                            super::text::author(Some(l), gic_proto::AuthorKind::Unknown, ctx.me),
                            ago(now, *at)
                        ),
                        t.muted,
                    ));
                }
                s
            }
            (gic_core::triage::FirstReply::No, _) => match &j.last_member {
                Some((Some(l), at)) => vec![Span::raw(format!(
                    "no reply \u{b7} {} acted {}",
                    clean(l),
                    ago(now, *at)
                ))],
                _ => {
                    let mut s = vec![Span::styled("no reply yet", t.notable)];
                    if let Some(from) = row.wait_from_ms() {
                        s.push(Span::raw(format!(" \u{b7} waits {}", age(now, from))));
                    }
                    s
                }
            },
            (gic_core::triage::FirstReply::NotKnown, _) => {
                let mut s = vec![Span::styled(
                    "first: not known (older comments not read)",
                    t.muted,
                )];
                if let Some((Some(l), at)) = &j.last_member {
                    s.push(Span::styled(
                        format!(
                            " \u{b7} last {} {}",
                            super::text::author(Some(l), gic_proto::AuthorKind::Unknown, ctx.me),
                            ago(now, *at)
                        ),
                        t.muted,
                    ));
                }
                s
            }
        };
        lines.extend(fact("Member", member, cols, t));
        let rep = match j.last_reporter_ms {
            Some(at) if at == r.created_at_ms => {
                format!("opened {}, no comment since", ago(now, at))
            }
            Some(at) => format!("last spoke {}", ago(now, at)),
            None => "not known".into(),
        };
        lines.extend(fact("Reporter", vec![Span::raw(rep)], cols, t));
        let cnt = j.counts;
        let mut said = format!(
            "{} member \u{b7} {} reporter \u{b7} {} bot \u{b7} {} other",
            cnt.member, cnt.reporter, cnt.bot, cnt.other
        );
        let unread = row
            .facts
            .comments_total
            .saturating_sub(row.facts.said.len() as u64);
        if unread > 0 {
            said.push_str(&format!(" \u{b7} {unread} older not read"));
        }
        lines.extend(fact("Comments", vec![Span::raw(said)], cols, t));
        if !below {
            lines.push(Line::raw(""));
        }
        if r.labels_total > 0 {
            let names: Vec<String> = r.labels.iter().map(|l| clean(&l.name)).collect();
            lines.extend(fact(
                "Labels",
                vec![Span::raw(names.join(" \u{b7} "))],
                cols,
                t,
            ));
        }
        let kind = match &r.issue_type {
            Some(Some(k)) => Span::raw(clean(k)),
            Some(None) => Span::styled("not set", t.muted),
            None => Span::styled(super::status::NOT_KNOWN, t.muted),
        };
        let assign = if r.assignees_total == 0 {
            Span::styled("nobody", t.muted)
        } else {
            Span::raw(
                r.assignees
                    .iter()
                    .map(|a| super::text::author(Some(&a.login), a.kind, ctx.me))
                    .collect::<Vec<_>>()
                    .join(" \u{b7} "),
            )
        };
        if below {
            // One row of two short facts: the text keeps one.
            let both = vec![kind, Span::styled(" \u{b7} assign ", t.faint), assign];
            lines.extend(fact("Type", both, cols, t));
        } else {
            lines.extend(fact("Type", vec![kind], cols, t));
            lines.extend(fact("Assign", vec![assign], cols, t));
        }
        if let Some(f) = &r.fixes
            && f.total > 0
        {
            let prs: Vec<String> = f.prs.iter().map(|p| format!("#{}", p.number)).collect();
            lines.extend(fact("PRs", vec![Span::raw(prs.join(" "))], cols, t));
        }
        if row.similar.is_empty() {
            lines.extend(fact(
                "Similar",
                vec![Span::styled("none stored", t.muted)],
                cols,
                t,
            ));
        }
        for (i, s) in row.similar.iter().enumerate() {
            lines.extend(fact(
                // Below the rows each starts a fact: the columns can part
                // between two.
                if i == 0 || below { "Similar" } else { "" },
                vec![
                    Span::raw(format!("#{} {}", s.number, clean(&s.title))),
                    Span::styled(format!(" {}", s.standing), t.muted),
                ],
                cols,
                t,
            ));
        }
        for (i, s) in row.facts.suggestions.iter().flatten().enumerate() {
            let mut v = vec![Span::raw(gic_core::triage::suggestion_words(s))];
            if let Some(why) = &s.rationale {
                v.push(Span::styled(format!(" \u{b7} {}", clean(why)), t.muted));
            }
            let label = if i == 0 || below { "GitHub" } else { "" };
            lines.extend(fact(label, v, cols, t));
        }
        if let Some(repo) = self.repo_of(row) {
            let policy = match repo.creation_policy.as_deref() {
                Some("COLLABORATORS_ONLY") => Some("only collaborators can open issues"),
                Some("ALL") => Some("anyone can open issues"),
                _ => None,
            };
            if let Some(p) = policy {
                lines.extend(fact("Repo", vec![Span::styled(p, t.muted)], cols, t));
            }
        }
        if row.facts.locked {
            lines.extend(fact(
                "Locked",
                vec![Span::styled("yes", t.notable)],
                cols,
                t,
            ));
        }
        lines
    }

    pub fn scroll_pane(&self, down: bool) {
        self.pane.draw.scroll(down);
    }

    /// The open dialog, over the view.
    pub fn render_dialog(&self, frame: &mut Frame, ctx: &Ctx<'_>) {
        let Some(dialog) = &self.dialog else { return };
        let t = ctx.theme;
        let area = frame.area();
        let room = usize::from(area.width.saturating_sub(4).min(80)).saturating_sub(4);
        self.shown.set(false);
        if let Dialog::Send(Send::Ready { batch, kept }) = dialog {
            return self.render_ready(frame, batch, kept, room, ctx);
        }
        let (title, keys, lines, chosen): DialogText = match dialog {
            Dialog::Pick(p) => {
                let mut lines = Vec::new();
                let mut chosen = None;
                for (i, o) in p.opts.iter().enumerate() {
                    if o.head {
                        lines.push(Line::styled(format!(" {}", clean(&o.label)), t.faint));
                        continue;
                    }
                    let mark = if p.kind.checks() {
                        if p.on[i] { "[x] " } else { "[ ] " }
                    } else {
                        ""
                    };
                    let mut spans = vec![Span::raw(format!(
                        " {mark}{}",
                        cut(&clean(&o.label), room.saturating_sub(4), t.icons.ellipsis)
                    ))];
                    if !o.note.is_empty() {
                        let used = 1 + mark.len() + width(&o.label);
                        spans.push(Span::styled(
                            format!(
                                "  {}",
                                cut(&o.note, room.saturating_sub(used + 2), t.icons.ellipsis)
                            ),
                            t.muted,
                        ));
                    }
                    let line = Line::from(spans);
                    if i == p.choice.get() {
                        chosen = Some(lines.len());
                        lines.push(super::popup::with_cursor(line, t).style(t.selected));
                    } else {
                        lines.push(line);
                    }
                }
                if let Some(input) = &p.input {
                    lines.push(Line::raw(""));
                    lines.push(Line::from(vec![
                        Span::styled(" > ", t.key),
                        Span::raw(input.value().to_owned()),
                    ]));
                }
                if let Some(why) = &p.problem {
                    lines.push(Line::styled(format!(" {}", clean(why)), t.warn));
                }
                // A send claimed it: some of it may have gone out.
                let sending = p
                    .targets
                    .first()
                    .and_then(|id| self.row_of(id))
                    .and_then(|r| r.staged.as_ref())
                    .is_some_and(|s| s.sending);
                if p.kind == Kind::Staged && !sending {
                    lines.push(Line::raw(""));
                    lines.push(Line::styled(" Nothing went to GitHub yet.", t.muted));
                }
                let keys: Vec<(&str, &str)> = match p.kind {
                    Kind::Staged if sending => vec![("D", "drop it"), ("esc", "close")],
                    Kind::Staged => vec![
                        ("d", "drop this write"),
                        ("D", "drop all"),
                        ("esc", "close"),
                    ],
                    k if k.checks() => vec![
                        ("space", "toggle"),
                        ("enter", "stage"),
                        ("j/k", "move"),
                        ("esc", "cancel"),
                    ],
                    _ if p.input.is_some() => vec![("enter", "stage"), ("esc", "back")],
                    _ => vec![("enter", "stage"), ("j/k", "move"), ("esc", "cancel")],
                };
                (p.title.clone(), keys, lines, chosen)
            }
            Dialog::Dup(d) => {
                let mut lines = vec![Line::styled(" similar issues, from the cache", t.faint)];
                let mut chosen = None;
                for (i, s) in d.similar.iter().enumerate() {
                    let line = Line::from(vec![
                        Span::raw(format!(" #{:<6} ", s.number)),
                        Span::raw(cut(
                            &clean(&s.title),
                            room.saturating_sub(30),
                            t.icons.ellipsis,
                        )),
                        Span::styled(format!("  {}", s.standing), t.muted),
                    ]);
                    if i == d.choice.get() && d.input.value().is_empty() {
                        chosen = Some(lines.len());
                        lines.push(super::popup::with_cursor(line, t).style(t.selected));
                    } else {
                        lines.push(line);
                    }
                }
                if d.similar.is_empty() {
                    lines.push(Line::styled(" none stored", t.muted));
                }
                lines.push(Line::from(vec![
                    Span::styled(" #  ", t.key),
                    if d.input.value().is_empty() {
                        Span::styled("type a number", t.faint)
                    } else {
                        Span::raw(clean(d.input.value()))
                    },
                ]));
                lines.push(Line::raw(""));
                let typed = d.input.value().trim().trim_start_matches('#');
                let of = if typed.is_empty() {
                    d.similar
                        .get(d.choice.get())
                        .map_or_else(|| "#n".to_owned(), |s| format!("#{}", s.number))
                } else {
                    format!("#{}", clean(typed))
                };
                lines.push(Line::from(vec![
                    Span::styled(" comment (optional)  ", t.muted),
                    Span::raw(if d.comment {
                        format!("\u{201c}Duplicate of {of}.\u{201d}")
                    } else {
                        "none".to_owned()
                    }),
                ]));
                if let Some(why) = &d.problem {
                    lines.push(Line::styled(format!(" {}", clean(why)), t.warn));
                }
                (
                    d.title.clone(),
                    vec![
                        ("enter", "stage"),
                        ("tab", "comment"),
                        ("\u{2191}/\u{2193}", "move"),
                        ("esc", "cancel"),
                    ],
                    lines,
                    chosen,
                )
            }
            Dialog::Send(s) => self.send_lines(s, room, ctx),
        };
        // As wide as its widest line, title or keys, within the screen.
        let keys_w: usize = keys
            .iter()
            .map(|(k, d)| width(k) + width(d) + 4)
            .sum::<usize>()
            + 2;
        let widest = lines
            .iter()
            .map(super::text::line_width)
            .chain([width(&title) + 6, keys_w])
            .max()
            .unwrap_or(0);
        let width = u16::try_from(widest + 3)
            .unwrap_or(u16::MAX)
            .clamp(44, 84)
            .min(area.width.saturating_sub(4));
        let height = u16::try_from(lines.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        // The chosen row stays inside a box shorter than its list.
        let inner_rows = usize::from(height.saturating_sub(2));
        let skip = chosen.map_or(0, |c| super::popup::skip_to(c, inner_rows));
        let shown: Vec<Line<'static>> = lines.into_iter().skip(skip).collect();
        frame.render_widget(
            Paragraph::new(shown).block(t.popup(&clean(&title), &keys)),
            rect,
        );
    }

    /// A prepared send. The count of writes, the account and the age stay
    /// on the screen; the list scrolls under them. `y` is offered, and
    /// works, once each row of the list was on the screen.
    fn render_ready(
        &self,
        frame: &mut Frame,
        batch: &Batch,
        kept: &HashSet<IssueId>,
        room: usize,
        ctx: &Ctx<'_>,
    ) {
        let t = ctx.theme;
        let mut list = self.list.borrow_mut();
        list.lay_out(batch, kept, room);
        let sends = format!(
            "y sends {} as {} \u{b7} read again ",
            count(list.steps() as u64, "write", "writes"),
            clean(&batch.viewer)
        );
        // The age's cells are free in any case: the box does not move with
        // the clock.
        let age = format!("{:<AGO_W$}", ago(ctx.now_ms, batch.read_at_ms));
        let mut head: Vec<Line<'static>> = super::text::wrap(&format!("{sends}{age}"), room)
            .into_iter()
            .map(|part| Line::styled(format!(" {part}"), t.body))
            .collect();
        head.push(Line::raw(""));
        let title = format!(
            "Send {}",
            count(
                batch.issues.len() as u64,
                "staged decision",
                "staged decisions"
            )
        );
        let area = frame.area();
        let narrow = area.width.saturating_sub(4);
        let widest = (head.iter().map(super::text::line_width))
            .chain([list.widest(), width(&title) + 6])
            .chain([(width(&sends) + AGO_W + 1).min(room + 1)])
            .max()
            .unwrap_or(0);
        let box_w = u16::try_from(widest + 3)
            .unwrap_or(u16::MAX)
            .clamp(48, 84)
            .min(narrow);
        let inner = usize::from(box_w.saturating_sub(2));
        let high = usize::from(area.height.saturating_sub(2));
        let all = head.len() + list.len();
        let cut_off = all > high;
        let free = high.saturating_sub(head.len());
        // The row that says how much more there is.
        let page = if cut_off {
            free.saturating_sub(1)
        } else {
            list.len()
        };
        type Keys = Vec<(&'static str, &'static str)>;
        let keys_of =
            |send: Option<&'static str>, scroll: Option<&'static str>, acts: [bool; 2]| {
                let mut keys: Keys = Vec::new();
                keys.extend(send.map(|y| (y, "send")));
                keys.extend(scroll.map(|key| (key, "scroll")));
                let acts = [("k", "keep"), ("d", "drop")].into_iter().zip(acts);
                keys.extend(acts.filter(|(_, on)| *on).map(|(key, _)| key));
                keys.push(("n/esc", "not now"));
                keys
            };
        // Up, while `k` keeps.
        let up = if list.any_changed() { "up" } else { "k" };
        // As `Theme::popup` draws them. At most: no key moves the box.
        let most = keys_of(None, cut_off.then_some(up), [list.any_changed(); 2]);
        let most_send = keys_of(Some("y"), None, [list.any_changed(); 2]);
        let keys_w =
            |keys: &Keys| (keys.iter().map(|(k, d)| width(k) + width(d) + 4)).sum::<usize>() - 1;
        let width_of = super::text::line_width;
        list.fit(page);
        let mut lines = head;
        lines.extend(list.draw(batch, kept, t));
        let fits = inner >= SEND_COLS
            && list.widest() <= inner
            && lines.iter().all(|l| width_of(l) <= inner)
            && keys_w(&most).max(keys_w(&most_send)) <= inner
            && (!cut_off || page >= SEND_ROWS);
        if fits {
            list.showed();
        } else {
            list.hide();
        }
        let armed = fits && list.read() && list.steps() > 0;
        self.shown.set(armed);
        let rest = list.rest();
        // Where rows are left to read; with none, where the list goes on.
        let scroll = if rest.unread_below > 0 {
            Some("j")
        } else if rest.unread_above > 0 {
            Some(up)
        } else if rest.below > 0 {
            Some("j")
        } else {
            (rest.above > 0).then_some(up)
        };
        let acts = list
            .chosen()
            .map_or([false; 2], |c| [!kept.contains(&c.id), true]);
        let (title, keys) = if fits {
            let send = armed.then_some("y");
            (title, keys_of(send, scroll.filter(|_| !armed), acts))
        } else {
            ("too small: enlarge".to_owned(), vec![("n/esc", "not now")])
        };
        if cut_off && fits {
            let ell = t.icons.ellipsis;
            let words = if rest.unread_below == 0 && rest.unread_above > 0 {
                let n = rest.unread_above;
                format!("{ell} {} above not read", count(n as u64, "line", "lines"))
            } else if rest.below > 0 {
                more_lines(rest.below, t)
            } else {
                format!("{ell} the end of the list")
            };
            lines.push(Line::styled(format!(" {words}"), t.muted));
        }
        drop(list);
        let height = u16::try_from(all + 2).unwrap_or(u16::MAX).min(area.height);
        let rect = centred(area, box_w, height);
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(&clean(&title), &keys)),
            rect,
        );
    }

    /// The app covers the view: nothing is armed.
    pub fn disarm(&self) {
        self.shown.set(false);
    }

    /// The send dialog's lines.
    fn send_lines(&self, s: &Send, room: usize, ctx: &Ctx<'_>) -> DialogText {
        let t = ctx.theme;
        let wrap_into = |text: &str, style: Style, out: &mut Vec<Line<'static>>| {
            for part in super::text::wrap(&clean(text), room) {
                out.push(Line::styled(format!(" {part}"), style));
            }
        };
        match s {
            Send::Reading { early } => {
                let mut lines = Vec::new();
                let n = self.queue.as_ref().map_or(0, |q| q.staged());
                wrap_into(
                    &format!(
                        "Reading {} again on GitHub{}",
                        count(n as u64, "staged issue", "staged issues"),
                        t.icons.ellipsis
                    ),
                    t.muted,
                    &mut lines,
                );
                if *early {
                    lines.push(Line::styled(
                        " y waits until every issue is read; nothing was sent",
                        t.warn,
                    ));
                }
                (
                    "Send the staged decisions".into(),
                    vec![("y", "send, once read"), ("esc", "cancel")],
                    lines,
                    None,
                )
            }
            Send::Refused(why) => {
                let mut lines = Vec::new();
                wrap_into(why, t.warn, &mut lines);
                lines.push(Line::styled(" Nothing was sent.", t.muted));
                (
                    "Nothing was sent".into(),
                    vec![("esc", "close")],
                    lines,
                    None,
                )
            }
            // `render_ready` draws it.
            Send::Ready { .. } => (String::new(), Vec::new(), Vec::new(), None),
            Send::Sending { batch, sent } => {
                let mut lines = Vec::new();
                for i in &batch.issues {
                    let done = sent
                        .as_ref()
                        .and_then(|s| s.issues.iter().find(|x| x.id == i.id));
                    let state = match done {
                        Some(d) if d.steps.iter().all(|(_, o)| *o == Outcome::Sent) => {
                            ("sent", t.good)
                        }
                        Some(_) => ("see below", t.warn),
                        None => ("waiting", t.muted),
                    };
                    lines.push(Line::from(vec![
                        Span::styled(format!(" {}", clean(&i.reference)), t.body),
                        Span::styled(format!("  {}", state.0), state.1),
                    ]));
                }
                lines.push(Line::raw(""));
                lines.push(Line::styled(
                    format!(" sending{}, one write at a time", t.icons.ellipsis),
                    t.muted,
                ));
                ("Sending".into(), vec![], lines, None)
            }
            Send::Done(sent) => {
                let mut lines = Vec::new();
                for i in &sent.issues {
                    lines.push(Line::styled(format!(" {}", clean(&i.reference)), t.body));
                    for (words, o) in &i.steps {
                        let (glyph, style) = match o {
                            Outcome::Sent => (t.icons.ok, t.good),
                            Outcome::Unknown(_) => (t.icons.unknown, t.warn),
                            Outcome::Failed(_) => (t.icons.bad, t.alert),
                            Outcome::NotSent(_) => (t.icons.none, t.muted),
                        };
                        lines.push(Line::from(vec![
                            Span::styled(format!("   {glyph} "), style),
                            Span::raw(cut(&clean(words), room.saturating_sub(6), t.icons.ellipsis)),
                        ]));
                        if let Some(m) = o.message() {
                            wrap_into(
                                &format!("     {}: {m}", o.word().replace('_', " ")),
                                style,
                                &mut lines,
                            );
                        }
                    }
                    if let Some(why) = &i.refresh_failed {
                        wrap_into(
                            &format!(
                                "   read after the send failed: {why}; the row is from before it"
                            ),
                            t.warn,
                            &mut lines,
                        );
                    }
                }
                if let Some(why) = &sent.stopped {
                    lines.push(Line::raw(""));
                    wrap_into(&format!("Stopped: {why}"), t.warn, &mut lines);
                }
                let mut keys = vec![("esc", "close")];
                if self.offers(sent) {
                    lines.push(Line::raw(""));
                    lines.push(Line::styled(
                        " u stages the inverse of a sent decision",
                        t.muted,
                    ));
                    // `u` stages the last one: what stays, for each of them.
                    for i in sent.issues.iter().rev().filter(|i| !i.stays.is_empty()) {
                        wrap_into(
                            &format!(" not taken back on {}: {}", i.reference, i.stays.join(", ")),
                            t.notable,
                            &mut lines,
                        );
                    }
                    keys.insert(0, ("u", "undo"));
                }
                ("Sent".into(), keys, lines, None)
            }
        }
    }
}

/// `s` in at most `max` cells, cut with `ellipsis`; not padded, so a
/// dialog is as wide as its text.
fn cut(s: &str, max: usize, ellipsis: &str) -> String {
    fit(s, max, ellipsis).trim_end().to_owned()
}

/// The list's head.
fn header_line(c: &Columns, t: &Theme) -> Line<'static> {
    let mut s = String::from(" WAIT  ");
    let mut push = |text: &str, w: usize, right_align: bool| {
        if w == 0 {
            return;
        }
        if right_align {
            s.push_str(&format!("{text:>w$} "));
        } else {
            s.push_str(&format!("{text:<w$} "));
        }
    };
    push("REPO", c.repo, false);
    push("#", c.number, true);
    push("TITLE", c.title, false);
    push("REPORTER", c.reporter, false);
    push("LAST", c.last, false);
    s.push_str("WHY");
    Line::styled(s, t.muted)
}

/// One row: WAIT REPO # TITLE REPORTER LAST WHY.
fn row_line(
    row: &Row,
    q: &Queue,
    c: &Columns,
    marked: bool,
    selected: bool,
    ctx: &Ctx<'_>,
) -> Line<'static> {
    let t = ctx.theme;
    let now = ctx.now_ms;
    let ell = t.icons.ellipsis;
    let r = &row.issue.record;
    let (wait, tone) = wait_cell(row, q, now, t);
    // A marked row shows its mark where the cursor goes: the selected
    // row's style shows the cursor's place.
    let lead = if marked {
        Span::styled(t.icons.mark.to_owned(), t.new)
    } else if selected {
        Span::styled(t.icons.cursor.to_owned(), t.accent)
    } else {
        Span::raw(" ")
    };
    let mut spans = vec![
        lead,
        Span::styled(right(&wait, 4, ell), tone),
        Span::raw("  "),
    ];
    if c.repo > 0 {
        let name = &r.repo.full_name;
        spans.push(Span::styled(
            fit(&clean(name.rsplit('/').next().unwrap_or(name)), c.repo, ell),
            t.muted,
        ));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        right(&format!("#{}", r.number), c.number, ell),
        t.muted,
    ));
    spans.push(Span::raw(" "));
    spans.push(Span::styled(fit(&clean(&r.title), c.title, ell), t.body));
    spans.push(Span::raw(" "));
    if c.reporter > 0 {
        spans.extend(super::text::author_cell(
            r.author_login.as_deref(),
            r.author_kind,
            ctx.me,
            c.reporter,
            t,
        ));
        spans.push(Span::raw(" "));
    }
    if c.last > 0 {
        let last = last_text(row, now);
        let style = match row.judged.last.map(|l| l.0) {
            Some(Who::Reporter | Who::Other) => t.notable,
            _ => t.muted,
        };
        spans.push(Span::styled(fit(&last, c.last, ell), style));
        spans.push(Span::raw(" "));
    }
    let (why, staged) = why_text(row);
    let style = if staged {
        t.accent
    } else if !row.judged.member_known || row.known != Known::Current {
        t.warn
    } else {
        t.muted
    };
    spans.push(Span::styled(fit(&clean(&why), c.why, ell), style));
    Line::from(spans)
}
