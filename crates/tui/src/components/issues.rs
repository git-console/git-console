//! The issues view (NEX-422, `docs/specs/issues.md`): a top-level view on
//! `I` and `:issues`, with its own tabs (Assigned, Reported, Mentioned, or
//! the config's `[[issues.tabs]]`), the Flow row and the shared preview.
//!
//! The row is the fix chain: S, how the issue stands; FIX, the PR GitHub
//! links as closing it, with that PR's own state; the ship tag after the
//! title; UPD, the age of the last update. Every fact comes from core
//! (`issues::fix_of`, `issues::ship_of`, `issues::Standing`): the view only
//! words them. What is not known is `?` or nothing, never a guess.

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{IssuePreview, IssueTabSize, IssueTabView, StoredIssue, SyncStatus};
use ngt_core::filter::Facets;
use ngt_core::issues::{ClosedBy, Fix, FixPr, FixState, Reply, Ship, ShipUnknown, Standing, Tab};
use ngt_core::session::{Command, ISSUES_LIMIT, Update, schedule};
use ngt_core::web::Page;
use ngt_proto::{AuthorKind, CiState, IssueId, PrState, ReviewDecision};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use super::facets;
use super::filter_line::{self, FilterLine};
use super::landed::title_before_note;
use super::list_view::{ListCursor, Viewport};
use super::preview::{fact, padded};
use super::rows::{Gone, Place, Places};
use super::status::{Fresh, Message, count};
use super::tabs::Fit;
use super::text::{clean, fit, right, width};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{age, ago};
use crate::keys::{self, Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;
use crate::theme::Theme;

/// The view's name, and its key among top-level views.
pub const NAME: &str = "issues";

/// A tab's last whole read and last try, as its sync says them.
type ReadMark = (Option<i64>, Option<i64>);

/// Data older than two missed polls is STALE, as in the PR list.
const STALE_AFTER_MS: i64 = 2 * schedule::FOCUSED.as_millis() as i64;

/// At most this many rows changed by one read get a tint (doc 39 §10).
const TINTS_AT_MOST: usize = 8;

/// Rows of the description the pane holds; omitted rows are counted.
const BODY_ROWS: usize = 200;

/// The view's keys (NEX-44). The index is the action in `run`.
const KEYS: &[Entry] = &[
    // NEX-423: Enter opens the issue view.
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open",
        priority: 1,
        group: Group::Navigate,
        short: "open",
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
        priority: 2,
        group: Group::Navigate,
        short: "move",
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
    // It reads the tab from GitHub (NEX-231: "sync").
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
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
        priority: 4,
        group: Group::Navigate,
        short: "tabs",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 5,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "filter by value",
        priority: 5,
        group: Group::View,
        short: "values",
    },
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-441: the PR the FIX column shows.
    crate::keys::ROW_DIFF,
    crate::keys::ROW_CHECKS,
    crate::keys::ROW_XRAY,
];

const OPEN: usize = 0;
const MOVE: usize = 1;
const ENDS: usize = 2;
const PAGE: usize = 3;
const SYNC: usize = 4;
const FILTER: usize = 5;
const CLEAR: usize = 6;
const TABS: usize = 7;
const BROWSE: usize = 8;
const FACETS: usize = 10;
const PREVIEW: usize = 11;
const SCROLL_PREVIEW: usize = 12;
const DIFF: usize = 13;
const CHECKS: usize = 14;
const XRAY: usize = 15;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

/// What a tab says of its size (NEX-405 rules, as the PR list's).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Size {
    /// Never synced, or not read: not known, never 0.
    Unknown,
    /// The last read did not see every issue, or the list stops at its
    /// limit: `n of total` or `n+`, in warn.
    Short(String),
    /// The issues in the scope.
    Rows(usize),
}

impl Size {
    fn of(sync: Option<&SyncStatus>, n: usize, held: usize, scoped: bool) -> Self {
        let short = |text: String| Self::Short(if scoped { format!("{held}+") } else { text });
        match sync {
            None
            | Some(SyncStatus {
                last_synced_at_ms: None,
                ..
            }) => Self::Unknown,
            Some(SyncStatus {
                complete: Some(false),
                total,
                ..
            }) => short(incomplete_count(n, *total)),
            Some(SyncStatus {
                total: Some(total), ..
            }) if cut_at_limit(n, *total) => short(format!("{n} of {total}")),
            Some(_) => Self::Rows(held),
        }
    }
}

/// The list stopped at its limit and the host has more.
fn cut_at_limit(n: usize, total: u64) -> bool {
    n >= ISSUES_LIMIT && total > n as u64
}

/// "n of total" only when the host's total is known and larger.
fn incomplete_count(n: usize, total: Option<u64>) -> String {
    match total {
        Some(total) if total > n as u64 => format!("{n} of {total}"),
        _ => format!("{n}+"),
    }
}

/// Each tab's size from its stored size, under `scope`.
fn counts(
    tabs: &[Tab],
    sizes: &[IssueTabSize],
    scope: Option<&ngt_core::scope::Scope>,
) -> Vec<Size> {
    tabs.iter()
        .map(|tab| {
            let Some(size) = sizes.iter().find(|z| z.key == tab.key) else {
                return Size::Unknown;
            };
            let held = size
                .repos
                .iter()
                .filter(|(repo, _)| scope.is_none_or(|s| s.holds(repo)))
                .map(|(_, n)| n)
                .sum();
            Size::of(size.sync.as_ref(), size.rows(), held, scope.is_some())
        })
        .collect()
}

/// The preview's last answer for one issue.
enum Read {
    Stored(Arc<IssuePreview>),
    /// Not in this account's cache.
    Missing,
    /// The cache could not read it: why.
    Failed(String),
}

/// Column widths for a list width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    /// `#4812+2`: the FIX column's number and count of others.
    fix: usize,
    repo: usize,
    /// The REPO column has room for every row's owner (at most
    /// `REPO_WIDE` cells): names show whole, else without the owner.
    owners: bool,
    number: usize,
    title: usize,
    updated: usize,
}

/// The widest values of the columns that size to their rows, measured
/// when the rows change, never at a frame (crates/tui/AGENTS.md).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Widest {
    fix: usize,
    number: usize,
    /// The widest `owner/name`, and the widest name alone.
    repo: usize,
    name: usize,
}

/// `REPO` at most, from 140 columns (as the PR list).
const REPO_WIDE: usize = 28;

impl Columns {
    /// The lead (cursor, S and a space), FIX's glyph and a space, then
    /// every column with the space after it, but the title's.
    fn fixed(&self) -> usize {
        3 + 2
            + [self.fix, self.repo, self.number, self.updated]
                .iter()
                .filter(|w| **w > 0)
                .map(|w| w + 1)
                .sum::<usize>()
    }

    fn of(total: u16, terminal: u16, one_repo: bool, w: Widest) -> Self {
        let total = usize::from(total);
        let wide = total >= 140;
        let mut c = Self {
            owners: false,
            fix: w.fix.max(3),
            repo: match (wide, one_repo) {
                (true, _) => w.repo.clamp(4, REPO_WIDE),
                (false, true) => 0,
                (false, false) => w.name.clamp(4, 14),
            },
            number: w.number.max(1),
            title: 0,
            updated: 4,
        };
        if total.saturating_sub(c.fixed()) < 12 {
            c.repo = 0;
        }
        c.title = total.saturating_sub(c.fixed() + 1);
        let repo = if c.repo > 0 { REPO_WIDE.min(w.repo) } else { 0 };
        super::landed::share_title(
            usize::from(terminal),
            &mut c.title,
            &mut [(&mut c.repo, repo)],
        );
        c.owners = c.repo > 0 && c.repo >= w.repo.min(REPO_WIDE);
        c
    }
}

/// A description's rows, for the issue, the width and the theme stamp
/// they were built for.
type Body = (IssueId, usize, u32, Rc<Vec<Line<'static>>>);

pub struct IssuesView {
    tabs: Vec<Tab>,
    active: usize,
    /// The issue last chosen in each tab, by its key (NEX-257).
    picks: Places<String, IssueId>,
    account: Option<String>,
    host: String,
    /// The tab on screen as the session last sent it.
    view: Option<Arc<IssueTabView>>,
    /// The cache could not read the tab: why.
    failed: Option<String>,
    filter: Option<FilterLine<StoredIssue>>,
    values: Arc<ngt_core::complete::Values>,
    /// Positions in `issues()` of the rows shown, in the tab's order.
    shown: Vec<usize>,
    facets: facets::Picker,
    scope: ngt_core::scope::Active,
    /// Rows the scope hides that pass the filter, and the rows in scope.
    outside: usize,
    in_scope: usize,
    sizes: Vec<IssueTabSize>,
    counts: Vec<Size>,
    widest: Widest,
    /// A row shown has a closing PR. Set where the rows are built.
    any_fix: bool,
    now_ms: Cell<i64>,
    /// The key of the tab a sync reads now.
    syncing: Option<String>,
    /// The session connects (NEX-182).
    connecting: bool,
    note: Option<Message>,
    blocked: Option<(String, Option<String>)>,
    cursor: ListCursor,
    viewport: Cell<Viewport>,
    /// Rows a read changed (NEX-255): marked until selected.
    marks: HashSet<IssueId>,
    marks_shown: usize,
    tints: HashMap<IssueId, (ngt_core::changes::Change, Cell<Option<i64>>)>,
    burst: bool,
    /// The rows a sync's pages changed so far, counted against
    /// `TINTS_AT_MOST` as one read (second review of NEX-422): the tab's
    /// key, the whole read and the last try its pages follow, and the
    /// rows. A failed walk stores a newer try: the next walk counts from
    /// 0, not on top of the failed one (NEX-422 follow-up).
    walk: Option<(String, ReadMark, HashSet<IssueId>)>,
    /// The order on screen before a read, while marks are pending.
    hold: Option<Vec<IssueId>>,
    /// The pane's scroll and its drawing (`render_top`, no key).
    pane_draw: super::preview::Preview,
    pane: super::preview::Shared,
    /// What the pane last asked for, with its row's read time.
    sent: Option<(IssueId, i64)>,
    /// Read the selected row again after a tab update.
    refresh: bool,
    read: Option<(IssueId, Read)>,
    /// The description's rows for an issue, a width and a theme.
    body: RefCell<Option<Body>>,
    wait: super::status::Wait,
    size: Cell<(u16, u16)>,
    /// The Triage tab, the last tab (NEX-424).
    triage: super::triage::TriageTab,
}

impl IssuesView {
    pub fn new(tabs: Vec<Tab>) -> Self {
        let mut tabs = if tabs.is_empty() {
            Tab::defaults()
        } else {
            tabs
        };
        tabs.push(ngt_core::triage::tab());
        Self {
            tabs,
            active: 0,
            picks: Places::default(),
            account: None,
            host: "github.com".into(),
            view: None,
            failed: None,
            filter: None,
            values: Arc::default(),
            shown: Vec::new(),
            facets: facets::Picker::default(),
            scope: ngt_core::scope::Active::Off,
            outside: 0,
            in_scope: 0,
            sizes: Vec::new(),
            counts: Vec::new(),
            widest: Widest::default(),
            any_fix: false,
            now_ms: Cell::new(0),
            syncing: None,
            connecting: false,
            note: None,
            blocked: None,
            cursor: ListCursor::new(0),
            viewport: Cell::new(Viewport::default()),
            marks: HashSet::new(),
            marks_shown: 0,
            tints: HashMap::new(),
            burst: false,
            walk: None,
            hold: None,
            pane_draw: super::preview::Preview::default(),
            pane: super::preview::Shared::default(),
            sent: None,
            refresh: false,
            read: None,
            body: RefCell::new(None),
            wait: super::status::Wait::default(),
            size: Cell::new((0, 0)),
            triage: super::triage::TriageTab::new(),
        }
    }

    /// Writes are refused here (`--read-only`): `w` says so.
    pub fn with_read_only(mut self, on: bool) -> Self {
        self.triage.read_only = on;
        self
    }

    /// The Triage tab is on screen.
    fn on_triage(&self) -> bool {
        self.tab().key == ngt_core::triage::TAB_KEY
    }

    /// `tab`, BackTab and the digits: another tab.
    fn tab_key(&mut self, key: KeyEvent) -> Action {
        let n = self.tabs.len();
        let next = match key.code {
            KeyCode::Tab => (self.active + 1) % n,
            KeyCode::BackTab => (self.active + n - 1) % n,
            KeyCode::Char(d @ '1'..='9') => usize::from(d as u8 - b'1'),
            _ => return Action::None,
        };
        match self.switch(next) {
            Action::None => Action::Consumed,
            other => other,
        }
    }

    /// The account on screen (`login@host`), when the app knows it: the
    /// pane says "you" for the viewer's own reports.
    pub fn with_account(mut self, label: Option<&str>) -> Self {
        if let Some(label) = label {
            self.set_account(label);
        }
        self
    }

    /// What narrows the rows: a tab's place holds under it.
    fn under(&self) -> String {
        let filter = self.filter.as_ref().map(FilterLine::text);
        super::rows::under(filter, &self.scope)
    }

    fn tab(&self) -> &Tab {
        &self.tabs[self.active]
    }

    fn issues(&self) -> &[StoredIssue] {
        self.view.as_ref().map_or(&[], |v| v.issues.as_slice())
    }

    fn sync(&self) -> Option<&SyncStatus> {
        self.view.as_ref().and_then(|v| v.sync.as_ref())
    }

    fn selected(&self) -> Option<&StoredIssue> {
        self.cursor.selected().and_then(|pos| self.shown_issue(pos))
    }

    fn shown_issue(&self, pos: usize) -> Option<&StoredIssue> {
        self.shown.get(pos).and_then(|&i| self.issues().get(i))
    }

    fn preview_room(&self) -> bool {
        super::preview::room(self.size.get())
    }

    fn preview_on(&self) -> bool {
        !self.pane.hidden() && self.preview_room()
    }

    /// The scope the rows and the counts are under: none while the `/`
    /// filter asks for a repo outside it.
    fn tab_scope(&self) -> Option<&ngt_core::scope::Scope> {
        match self.filter.as_ref().map(FilterLine::applied) {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        }
    }

    /// Show another tab: until its rows come, none, never the old tab's
    /// rows under the new name.
    fn switch(&mut self, index: usize) -> Action {
        if index >= self.tabs.len() || index == self.active {
            return Action::None;
        }
        if let Some(i) = self.selected() {
            let place = Place {
                at: self.cursor.selected().unwrap_or(0),
                key: Some(i.id.clone()),
                offset: self.viewport.get().offset,
            };
            self.picks
                .leave(self.tab().key.clone(), place, self.under());
        }
        self.active = index;
        self.view = None;
        self.failed = None;
        self.shown.clear();
        self.marks_shown = 0;
        self.hold = None;
        self.cursor = ListCursor::new(0);
        self.viewport.set(Viewport::default());
        Action::Send(Command::IssueTab {
            tab: index,
            sync: false,
        })
    }

    /// Filter and order the rows; keep `keep` selected if it is shown,
    /// else the first row when `first`, else the cursor's place.
    fn refilter(&mut self, keep: Option<IssueId>, first: bool) {
        let filter = self.filter.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let scope = self.tab_scope().cloned();
        let held = |i: &StoredIssue| {
            scope
                .as_ref()
                .is_none_or(|s| s.holds(&i.record.repo.full_name))
        };
        let mut outside = 0;
        self.shown = self
            .issues()
            .iter()
            .enumerate()
            .filter(|(_, i)| filter.is_none_or(|f| f.matches(*i, now)))
            .filter(|(_, i)| {
                let held = held(i);
                outside += usize::from(!held);
                held
            })
            .map(|(i, _)| i)
            .collect();
        self.outside = outside;
        self.in_scope = self.issues().iter().filter(|i| held(i)).count();
        self.counts = counts(&self.tabs, &self.sizes, scope.as_ref());
        let issues = self.view.as_ref().map_or(&[][..], |v| v.issues.as_slice());
        self.marks_shown = self
            .shown
            .iter()
            .filter(|&&i| self.marks.contains(&issues[i].id))
            .count();
        // While marks are pending, rows keep their place (NEX-255).
        if let Some(before) = self.hold.take()
            && self.marks_shown > 0
        {
            let place: HashMap<&IssueId, usize> =
                before.iter().enumerate().map(|(i, id)| (id, i)).collect();
            self.shown
                .sort_by_key(|&i| place.get(&issues[i].id).map_or((0, 0), |p| (1, *p)));
        }
        self.widest = widest(self.shown.iter().filter_map(|&i| issues.get(i)));
        self.any_fix = (self.shown.iter().filter_map(|&i| issues.get(i)))
            .any(|i| Subject::of_issue(i).pr.is_some());
        self.cursor.set_total(self.shown.len());
        let found = keep.and_then(|id| {
            (0..self.shown.len()).find(|&pos| self.shown_issue(pos).is_some_and(|i| i.id == id))
        });
        match found {
            Some(pos) => self.cursor.select(pos),
            None if first && !self.shown.is_empty() => self.cursor.select(0),
            None => {}
        }
    }

    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => {
                let keep = self.selected().map(|i| i.id.clone());
                self.refilter(keep, true);
            }
            filter_line::Step::Cleared => self.clear_filter(),
            filter_line::Step::Move(KeyCode::Up) => self.cursor.up(),
            filter_line::Step::Move(_) => self.cursor.down(),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    fn clear_filter(&mut self) {
        let keep = self.selected().map(|i| i.id.clone());
        self.filter = None;
        self.refilter(keep, false);
    }

    fn facet_data(&self) -> Facets {
        let issues = self.issues();
        Facets::for_rows(
            self.shown.iter().filter_map(|&i| issues.get(i)),
            self.now_ms.get(),
        )
    }

    /// Another account: nothing of the old one stays on screen.
    fn set_account(&mut self, label: &str) {
        if self.account.as_deref().is_some_and(|old| old != label) {
            self.view = None;
            self.failed = None;
            self.shown.clear();
            self.filter = None;
            self.facets = facets::Picker::default();
            self.picks.clear();
            self.scope = ngt_core::scope::Active::Off;
            self.outside = 0;
            self.sizes.clear();
            self.counts.clear();
            self.blocked = None;
            self.syncing = None;
            self.cursor = ListCursor::new(0);
            self.viewport.set(Viewport::default());
            self.pane.set_hidden(false);
            self.pane_draw.clear();
            self.sent = None;
            self.read = None;
            self.body.replace(None);
            // An issue's ID is the same in each account on one host.
            self.marks.clear();
            self.marks_shown = 0;
            self.tints.clear();
            self.burst = false;
            self.walk = None;
            self.hold = None;
            self.triage.reset();
        }
        self.account = Some(label.to_owned());
        self.triage
            .set_viewer(label.rsplit_once('@').map(|(login, _)| login));
        if let Some((_, host)) = label.rsplit_once('@') {
            self.host = host.to_owned();
        }
    }

    /// The tab's rows as stored: the selected issue stays selected; marks
    /// what changed since the last read of the same tab, once it had a
    /// whole sync (NEX-255).
    fn set_view(&mut self, view: Arc<IssueTabView>) {
        let keep = self.selected().map(|i| i.id.clone());
        let picked = match &self.view {
            Some(_) => None,
            None => self.picks.back(&self.tab().key, &self.under()),
        };
        let changed = match &self.view {
            Some(old)
                if old
                    .sync
                    .as_ref()
                    .is_some_and(|s| s.last_synced_at_ms.is_some()) =>
            {
                ngt_core::issues::changes(&old.issues, &view.issues)
            }
            _ => Vec::new(),
        };
        let listed: HashSet<&IssueId> = view.issues.iter().map(|i| &i.id).collect();
        self.marks.retain(|id| listed.contains(id));
        self.tints.retain(|id, _| listed.contains(id));
        // A sync's pages and its whole read are one read for the limit:
        // counted from its first page until a newer whole read comes.
        let synced = |v: &IssueTabView| {
            let s = v.sync.as_ref();
            (
                s.and_then(|s| s.last_synced_at_ms),
                s.map(|s| s.last_attempt_at_ms),
            )
        };
        let key = self.tab().key.clone();
        let before = self.view.as_deref().map_or((None, None), synced);
        let mut walk = match self.walk.take() {
            Some(w) if w.0 == key && w.1 == before => w,
            _ => (key, before, HashSet::new()),
        };
        walk.2.extend(changed.iter().map(|(id, _)| id.clone()));
        let tinted = walk.2.len() <= TINTS_AT_MOST;
        if !tinted {
            // The read is big: none of its rows tints.
            self.tints.retain(|id, _| !walk.2.contains(id));
        }
        if synced(&view) == before {
            self.walk = Some(walk);
        }
        self.burst = !tinted || (self.burst && self.marks_shown > 0);
        for (id, change) in changed {
            if tinted {
                self.tints.insert(id.clone(), (change, Cell::new(None)));
            }
            self.marks.insert(id);
        }
        if !self.marks.is_empty() {
            let shown: Vec<IssueId> = (0..self.shown.len())
                .filter_map(|pos| self.shown_issue(pos).map(|i| i.id.clone()))
                .collect();
            self.hold = Some(shown);
        }
        self.view = Some(view);
        self.failed = None;
        // A new read of the tab: the pane reads its row again.
        self.refresh = true;
        let first = picked.as_ref().is_some_and(|(_, g)| *g == Gone::First);
        if let Some((place, _)) = &picked {
            // Its row and the rows around it, as the user left them.
            self.cursor.set_total(self.issues().len());
            self.cursor.select(place.at);
            self.viewport.set(Viewport {
                offset: place.offset,
                ..self.viewport.get()
            });
        }
        // A sync keeps the place, never goes to the top (NEX-441).
        self.refilter(keep.or(picked.and_then(|(p, _)| p.key)), first);
        self.seen();
    }

    /// The selected row is seen: its mark goes.
    fn seen(&mut self) {
        if let Some(id) = self.selected().map(|i| i.id.clone())
            && self.marks.remove(&id)
        {
            self.marks_shown = self.marks_shown.saturating_sub(1);
        }
        if self.marks_shown == 0 {
            self.burst = false;
        }
    }

    fn tinted(
        &self,
        line: Line<'static>,
        id: &IssueId,
        selected: bool,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let Some((change, since)) = self.tints.get(id) else {
            return line;
        };
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        let under = if selected {
            ctx.theme.selected.bg
        } else {
            None
        };
        match crate::fx::tint(*change, start, ctx.now_ms, under, ctx.theme).colour {
            Some(colour) => {
                let style = line.style.bg(colour);
                line.style(style)
            }
            None => line,
        }
    }

    /// Stale: no good sync yet, the last one failed, or two polls missed.
    fn is_stale(&self, now_ms: i64) -> bool {
        match self.sync() {
            None => true,
            Some(s) => {
                s.last_error.is_some()
                    || s.last_synced_end_ms
                        .or(s.last_synced_at_ms)
                        .is_none_or(|t| now_ms - t > STALE_AFTER_MS)
            }
        }
    }

    fn reading(&self) -> bool {
        self.syncing.as_deref() == Some(self.tab().key.as_str())
    }

    fn fresh_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let s = if self.on_triage() {
            self.triage.sync()
        } else {
            self.sync()
        };
        let failed = match (
            &self.blocked,
            &self.failed,
            s.and_then(|s| s.last_error.as_ref()),
        ) {
            (Some((message, _)), _, _) => Some(message.clone()),
            (None, Some(_), _) if !self.on_triage() => Some(super::status::READ_FAILED.to_owned()),
            (None, _, Some(_)) => Some(super::status::SYNC_FAILED.to_owned()),
            (None, _, None) => None,
        };
        Fresh {
            at_ms: s.and_then(|s| s.last_synced_at_ms),
            reading: self.reading(),
            connecting: self.connecting,
            failed: failed.as_deref(),
            stale_after_ms: STALE_AFTER_MS,
            ended_ms: s.and_then(|s| s.last_synced_end_ms),
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    /// What tab `i` says of its size: the one on screen counts its rows
    /// as shown; the others their stored sizes.
    fn size_of(&self, i: usize) -> Size {
        if self.tabs[i].key == ngt_core::triage::TAB_KEY {
            return self.triage.count().map_or(Size::Unknown, Size::Rows);
        }
        if i == self.active && self.view.is_some() {
            let scoped = self.tab_scope().is_some();
            Size::of(self.sync(), self.issues().len(), self.in_scope, scoped)
        } else {
            self.counts.get(i).cloned().unwrap_or(Size::Unknown)
        }
    }

    fn tab_spans(&self, ctx: &Ctx<'_>, cols: usize) -> (Vec<Span<'static>>, Fit) {
        let t = ctx.theme;
        let tab = |i: usize| -> (String, Style, bool) {
            match self.size_of(i) {
                Size::Unknown => (t.icons.unknown.to_owned(), t.muted, false),
                Size::Short(text) => (format!("({text})"), t.warn, true),
                Size::Rows(n) => (n.to_string(), t.muted, false),
            }
        };
        if self.tabs.len() == 1 {
            let (count, tone, _) = tab(0);
            let tone = match self.size_of(0) {
                Size::Rows(_) if t.has_colour() => t.accent,
                _ => tone,
            };
            return (
                vec![
                    Span::styled(format!(" {} ", clean(&self.tab().title)), t.body),
                    Span::styled(format!("{count} "), tone),
                ],
                Fit::Whole,
            );
        }
        let names: Vec<String> = self.tabs.iter().map(|tab| clean(&tab.title)).collect();
        let tabs: Vec<_> = names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let (count, tone, short) = tab(i);
                super::tabs::Tab {
                    name,
                    count,
                    tone,
                    short,
                }
            })
            .collect();
        super::tabs::spans(t, &tabs, self.active, cols)
    }

    /// The tabs, the filter's chips, the marks' chip and the order, on
    /// one line, as the PR list's.
    fn title_line(&self, ctx: &Ctx<'_>, cols: usize) -> Line<'static> {
        let t = ctx.theme;
        let mut filter: Vec<Span<'static>> = match &self.filter {
            Some(f) if f.shown() => f.chips(t, self.shown.len(), self.in_scope),
            _ => Vec::new(),
        };
        if self.burst && self.marks_shown > 0 {
            filter.push(Span::styled(
                format!("{} {} updated ", t.icons.mark, self.marks_shown),
                t.new,
            ));
        }
        let mut note = if self.on_triage() {
            filter.clear();
            vec![Span::styled(
                format!(" {} ", self.triage.title_note()),
                t.muted,
            )]
        } else if t.has_colour() {
            vec![
                Span::styled(" sort ", t.faint),
                Span::styled(format!("updated {} ", t.icons.sort_desc), t.muted),
            ]
        } else {
            vec![Span::raw(format!(" sort: updated {} ", t.icons.sort_desc))]
        };
        let wide = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
        let room =
            |filter: &[Span], note: &[Span]| cols.saturating_sub(wide(filter) + 2 + wide(note));
        let (mut spans, mut fits) = self.tab_spans(ctx, room(&filter, &note));
        if fits < Fit::Whole {
            filter.clear();
            if let Some(f) = self.filter.as_ref().filter(|f| f.shown()) {
                filter.extend(f.count_only(t, self.shown.len(), self.in_scope));
            }
            (spans, fits) = self.tab_spans(ctx, room(&filter, &note));
        }
        if fits == Fit::Cut {
            note.clear();
            spans = self.tab_spans(ctx, room(&filter, &note)).0;
        }
        let note_w = wide(&note);
        spans.extend(filter);
        let used = wide(&spans) + 2 + note_w;
        spans.push(Span::styled(t.icons.rule.repeat(2), t.rule));
        spans.extend(note);
        spans.push(Span::styled(
            t.icons.rule.repeat(cols.saturating_sub(used)),
            t.rule,
        ));
        Line::from(spans)
    }

    /// Why the tab cannot be read, or that a sync failed: the rows are
    /// the last good ones, and how old they are (as the PR list's).
    fn banner(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let on = |style: Style| t.surface.patch(style);
        if let Some((message, hint)) = &self.blocked {
            let mut text = format!(" {} {}", t.icons.bad, clean(message));
            if let Some(h) = hint {
                text.push_str(&format!(" · {}", clean(h)));
            }
            return Some(
                Line::from(Span::styled(format!("{text} "), on(t.alert))).style(t.surface),
            );
        }
        if let Some(why) = &self.failed {
            return Some(
                Line::from(Span::styled(
                    format!(" {} cannot read the cache: {} ", t.icons.bad, clean(why)),
                    on(t.alert),
                ))
                .style(t.surface),
            );
        }
        let s = self.sync()?;
        let err = s.last_error.as_ref()?;
        let now = ctx.now_ms;
        let mut why = format!(
            " {} sync failed {}: {}",
            t.icons.error,
            ago(now, s.last_attempt_at_ms),
            clean(&err.message)
        );
        if let Some(at) = s.next_allowed_at_ms.filter(|at| *at > now) {
            why.push_str(&format!(" · next try in {}", super::pr_list::wait(now, at)));
        }
        let mut spans = vec![Span::styled(why, on(t.warn))];
        if let Some(at) = s.last_synced_at_ms {
            spans.push(Span::styled(
                format!(" · showing data from {} ", ago(now, at)),
                on(t.body),
            ));
        }
        Some(Line::from(spans).style(t.surface))
    }

    /// The row under the list: what makes it incomplete, in warn.
    fn status_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let Some(s) = self.sync().filter(|_| self.blocked.is_none()) else {
            return Line::default();
        };
        let warn = |text: String| Span::styled(text, t.warn);
        let n = self.issues().len();
        let mut spans: Vec<Span<'static>> = Vec::new();
        if let Some(h) = &s.hidden {
            spans.push(warn(format!(
                " · {} {} hidden: {} · {}",
                t.icons.error,
                h.count,
                clean(&h.why),
                clean(&h.hint)
            )));
        } else if s.complete == Some(false) {
            spans.push(warn(format!(
                " · incomplete: {} shown",
                incomplete_count(n, s.total)
            )));
        } else if let Some(total) = s.total.filter(|t| cut_at_limit(n, *t)) {
            spans.push(warn(format!(" · first {n} of {total} shown")));
        }
        // A wait with no failure of its own: a rate limit elsewhere holds
        // every tab and section of the account.
        if let Some(at) = s
            .next_allowed_at_ms
            .filter(|at| *at > now && s.last_error.is_none())
        {
            spans.push(warn(format!(
                " · rate limited: next sync in {}",
                super::pr_list::wait(now, at)
            )));
        }
        if let Some(first) = spans.first_mut()
            && let Some(rest) = first.content.strip_prefix(" · ")
        {
            first.content = format!(" {rest}").into();
        }
        Line::from(spans)
    }

    /// `2 issues outside scope work · S changes the scope`.
    fn outside_line(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let label = self
            .scope
            .scope()
            .filter(|_| self.outside > 0)
            .map(|s| clean(s.label()))?;
        let t = ctx.theme;
        Some(Line::from(vec![
            Span::styled(
                format!(
                    " {} outside scope {label} · ",
                    count(self.outside as u64, "issue", "issues")
                ),
                t.muted,
            ),
            Span::styled("S", t.key),
            Span::styled(" changes the scope", t.muted),
        ]))
    }

    /// A tab with no rows. Never "nothing here" without a good sync.
    fn empty_text(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let now = ctx.now_ms;
        let host = &self.host;
        let ell = ctx.theme.icons.ellipsis;
        let lines: Vec<String> = match (&self.view, &self.failed, &self.blocked) {
            (None, Some(why), _) => vec![format!("Could not read the tab: {why}")],
            (None, None, _) => vec![super::status::reading("the stored issues", ell)],
            (Some(v), _, blocked) => match (v.sync.as_ref(), blocked) {
                (None, Some((message, hint))) => vec![
                    format!("Could not load the tab: {message}"),
                    hint.clone().unwrap_or_default(),
                ],
                (None, None) if self.reading() => vec![format!("Fetching from {host}{ell}")],
                (None, None) => vec!["Not synced yet. Press r to sync.".into()],
                (Some(s), _) => match (s.last_synced_at_ms, &s.last_error) {
                    (None, Some(err)) => vec![
                        format!("Could not load the tab: {}", err.message),
                        "Press r to retry.".into(),
                    ],
                    (None, None) => vec![format!("Fetching from {host}{ell}")],
                    (Some(at), Some(_)) => vec![
                        format!(
                            "No issues matched at the last successful check, {}.",
                            ago(now, at)
                        ),
                        "The latest check failed; see above. Press r to retry.".into(),
                    ],
                    (Some(at), None) if self.is_stale(now) => vec![
                        format!(
                            "No issues matched at the last successful check, {}.",
                            ago(now, at)
                        ),
                        "This may be out of date. Press r to sync now.".into(),
                    ],
                    (Some(at), None) => vec![
                        format!("No issues in \u{201c}{}\u{201d}.", self.tab().title),
                        format!("Last checked {} on {host}.", ago(now, at)),
                        "Press r to sync now.".into(),
                    ],
                },
            },
        };
        let mut out = vec![Line::raw("")];
        out.extend(
            lines
                .into_iter()
                .filter(|l| !l.is_empty())
                .map(|l| Line::raw(format!("   {}", clean(&l)))),
        );
        out
    }

    fn browse(&self) -> Action {
        self.selected().map_or(Action::Consumed, |i| {
            Action::Send(Command::Browse(page_of(i)))
        })
    }

    /// The pane's answer for `id`, when it is the last one.
    fn read_of(&self, id: &IssueId) -> Option<&Read> {
        self.read.as_ref().filter(|(k, _)| k == id).map(|(_, r)| r)
    }

    /// The selected issue in the pane: its facts from the row, its
    /// description and first reply from the cache.
    fn render_pane(&self, frame: &mut Frame, area: Rect, issue: &StoredIssue, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width);
        let read = self.read_of(&issue.id);
        let me = self.me();
        let mut lines = pane_facts(issue, read, me, ctx, cols);
        lines.push(Line::raw(""));
        lines.extend(self.description(issue, read, ctx, cols));
        let top = super::preview::Top {
            title: Some(issue.record.title.clone()),
            lines,
            size: None,
            size_later: false,
        };
        self.pane_draw.render_top(frame, area, top, None, ctx);
    }

    fn me(&self) -> Option<&str> {
        self.account.as_deref().and_then(|a| a.split('@').next())
    }

    /// The description from the pane's read, wrapped once per issue,
    /// width and theme.
    fn description(
        &self,
        issue: &StoredIssue,
        read: Option<&Read>,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let head = |more: &str| super::preview::section_head("DESCRIPTION", more, cols, t);
        let preview = match read {
            None => {
                return vec![
                    head(""),
                    Line::styled(
                        self.wait
                            .label("the description", t.icons.ellipsis, ctx.now_ms),
                        t.muted,
                    ),
                ];
            }
            Some(Read::Missing) => {
                let mut out = vec![head("")];
                out.extend(padded(
                    &Line::styled(
                        "Not in this account's cache. Press r to sync the tab.",
                        t.warn,
                    ),
                    cols,
                ));
                return out;
            }
            Some(Read::Failed(why)) => {
                let mut out = vec![head("")];
                out.extend(padded(
                    &Line::styled(
                        format!("{} cannot read the cache: {}", t.icons.bad, clean(why)),
                        t.alert,
                    ),
                    cols,
                ));
                return out;
            }
            Some(Read::Stored(p)) => p,
        };
        let tasks = match preview.doc.tasks {
            Some(tasks) => format!(" · {} of {} tasks done", tasks.done, tasks.total),
            None => String::new(),
        };
        let mut out = vec![head(&tasks)];
        if preview.doc.lines.is_empty() {
            out.push(Line::styled(" No description.", t.muted));
            return out;
        }
        let cached = self
            .body
            .borrow()
            .as_ref()
            .filter(|(id, w, stamp, _)| *id == issue.id && *w == cols && *stamp == t.stamp())
            .map(|(_, _, _, rows)| rows.clone());
        let rows = cached.unwrap_or_else(|| {
            let shown = super::doc::rows(&preview.doc, cols, false, Some(BODY_ROWS), t);
            let mut rows = shown.rows;
            if shown.left > 0 || preview.doc.has_folds() {
                let mut more = Vec::new();
                if shown.left > 0 {
                    more.push(format!(
                        "+{} not shown",
                        count(shown.left as u64, "line", "lines")
                    ));
                }
                if preview.doc.has_folds() {
                    more.push("folded content not shown".to_owned());
                }
                rows.push(Line::styled(
                    format!(" {} {}", t.icons.ellipsis, more.join(" · ")),
                    t.muted,
                ));
            }
            let rows = Rc::new(rows);
            self.body
                .replace(Some((issue.id.clone(), cols, t.stamp(), rows.clone())));
            rows
        });
        out.extend(rows.iter().cloned());
        out
    }
}

/// The issue's page on the host.
pub(super) fn page_of(i: &StoredIssue) -> Page {
    Page::Issue {
        repo: i.record.repo.full_name.clone(),
        number: i.record.number,
    }
}

/// The widest FIX number, issue number and repo name of `rows`.
fn widest<'a>(rows: impl Iterator<Item = &'a StoredIssue>) -> Widest {
    let mut w = Widest::default();
    for i in rows {
        w.number = w.number.max(1 + digits(i.record.number));
        let name = &i.record.repo.full_name;
        w.repo = w.repo.max(width(name));
        w.name = w.name.max(width(name.rsplit('/').next().unwrap_or(name)));
        if let Some(text) = fix_number(i) {
            w.fix = w.fix.max(width(&text));
        }
    }
    w
}

fn digits(n: u64) -> usize {
    n.checked_ilog10().map_or(1, |d| d as usize + 1)
}

/// The FIX column's number: `#4812`, `#4812+2` with others, or `+2` when
/// none was read.
fn fix_number(i: &StoredIssue) -> Option<String> {
    let fixes = i.record.fixes.as_ref()?;
    match ngt_core::issues::fix_of(Some(fixes)) {
        Fix::Pr { at, others, .. } => {
            let n = fixes.prs.get(at)?.number;
            Some(if others > 0 {
                format!("#{n}+{others}")
            } else {
                format!("#{n}")
            })
        }
        Fix::Unread { total } => Some(format!("+{total}")),
        Fix::NotRead | Fix::None => None,
    }
}

/// The S column's glyph and tone.
pub(super) fn standing_glyph(s: Standing, t: &Theme) -> (&'static str, Style) {
    let i = &t.icons;
    match s {
        Standing::Open => (i.expected, t.body),
        Standing::Done => (i.ok, t.good),
        Standing::NotPlanned => (i.none, t.muted),
        Standing::Duplicate => (i.duplicate, t.muted),
        Standing::Closed | Standing::NotKnown => (i.unknown, t.muted),
    }
}

/// A fix state's glyph and tone.
pub(super) fn fix_glyph(s: FixState, t: &Theme) -> (&'static str, Style) {
    let i = &t.icons;
    match s {
        FixState::Merged => (i.ok, t.good),
        FixState::Failing => (i.bad, t.alert),
        FixState::Approved => (i.approved, t.good),
        FixState::Open => (i.pending, t.pending),
        FixState::Draft => (i.expected, t.muted),
        FixState::Closed => (i.none, t.muted),
    }
}

/// The FIX column's glyph and tone: `?` when not known, blank when no PR
/// links the issue.
pub(super) fn fix_cell(i: &StoredIssue, t: &Theme) -> (&'static str, Style) {
    match ngt_core::issues::fix_of(i.record.fixes.as_ref()) {
        Fix::None => (" ", Style::new()),
        Fix::NotRead | Fix::Unread { .. } | Fix::Pr { sure: false, .. } => {
            (t.icons.unknown, t.muted)
        }
        Fix::Pr { state, .. } => fix_glyph(state, t),
    }
}

/// The repo of the fix whose release `Ship` names, when it is not the
/// issue's own: `owner/name` with `owners`, else `name`.
pub(super) fn ship_repo(i: &StoredIssue, owners: bool) -> Option<String> {
    let pr = i.record.fixes.as_ref()?.prs.get(i.ship_at?)?;
    if pr.repo.db_id == i.record.repo.db_id {
        return None;
    }
    let name = pr.repo.full_name.as_str();
    let shown = if owners {
        name
    } else {
        name.rsplit('/').next().unwrap_or(name)
    };
    Some(clean(shown))
}

/// The title's tags, each in its tone: the ship tag first, then what
/// else the row is (docs/specs/issues.md). `owners`: the row has room
/// for a repo's owner.
fn tags(i: &StoredIssue, owners: bool, t: &Theme) -> Vec<(String, Style)> {
    let mut out = Vec::new();
    let standing = i.standing();
    if i.ship.tagged(standing) {
        match &i.ship {
            Ship::In {
                release,
                prerelease,
            } => {
                let pre = if *prerelease { t.icons.pre } else { "" };
                // A fix in another repo ships in that repo's release.
                let repo = ship_repo(i, owners).map_or(String::new(), |r| format!("{r} "));
                out.push((format!("in {repo}{}{pre}", clean(release)), t.good));
            }
            Ship::NotReleased => out.push(("not released".into(), t.notable)),
            Ship::Reverted => out.push(("reverted".into(), t.notable)),
            _ => {}
        }
    }
    match standing {
        Standing::NotPlanned => out.push(("not planned".into(), t.faint)),
        Standing::Duplicate => out.push(("duplicate".into(), t.faint)),
        _ => {}
    }
    if i.moved_to.is_some() {
        out.push(("moved".into(), t.notable));
    }
    if i.record.dependencies.is_some_and(|d| d.blocked_by_open > 0) {
        out.push(("blocked".into(), t.notable));
    }
    let fixes = i.record.fixes.as_ref();
    if let (Some(f), Fix::Pr { at, .. }) = (fixes, ngt_core::issues::fix_of(fixes))
        && f.prs
            .get(at)
            .is_some_and(|p| p.author_kind == AuthorKind::Bot)
    {
        out.push(("agent".into(), t.muted));
    }
    // NEX-426: the type, then single select fields' values; they give
    // way first.
    if let Some(Some(kind)) = &i.record.issue_type {
        out.push((clean(kind), t.muted));
    }
    for f in i.record.fields.iter().flat_map(|f| &f.items) {
        if f.kind == ngt_core::issues::FieldKind::SingleSelect {
            out.extend(f.values.iter().map(|v| (clean(v), t.muted)));
        }
    }
    out
}

/// An issue's fields in words (NEX-426): `Priority P1 · Effort 3`, a
/// multi select's options with commas, and `2 more` for values GitHub
/// has that ngt did not read. `None`: none set.
pub(super) fn fields_words(f: &ngt_core::issues::IssueFields) -> Option<String> {
    let mut parts: Vec<String> = f
        .items
        .iter()
        .map(|f| {
            let values: Vec<String> = f.values.iter().map(|v| clean(v)).collect();
            format!("{} {}", clean(&f.name), values.join(", "))
        })
        .collect();
    if f.more() > 0 {
        parts.push(format!("{} more", f.more()));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The Fields fact (NEX-426): the fields set, `? not known` when not
/// read, and nothing when none is set.
pub(super) fn fields_fact(
    r: &ngt_core::issues::IssueRecord,
    t: &Theme,
) -> Option<Vec<Span<'static>>> {
    match &r.fields {
        None => Some(vec![Span::styled(
            format!("{} {}", t.icons.unknown, super::status::NOT_KNOWN),
            t.muted,
        )]),
        Some(f) => fields_words(f).map(|w| vec![Span::raw(w)]),
    }
}

/// One row of the list.
fn row(i: &StoredIssue, c: &Columns, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let ell = t.icons.ellipsis;
    let (s, s_style) = standing_glyph(i.standing(), t);
    let (f, f_style) = fix_cell(i, t);
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(s, s_style),
        Span::raw(" "),
        Span::styled(f, f_style),
        Span::raw(" "),
    ];
    // The number of the PR shown, muted; its others' count faint.
    let fix = fix_number(i).unwrap_or_default();
    let (num, more) = match fix.split_once('+') {
        Some((n, m)) => (n.to_owned(), format!("+{m}")),
        None => (fix, String::new()),
    };
    spans.push(Span::styled(num.clone(), t.muted));
    spans.push(Span::styled(more.clone(), t.faint));
    spans.push(Span::raw(
        " ".repeat(c.fix.saturating_sub(width(&num) + width(&more)) + 1),
    ));
    if c.repo > 0 {
        let name = i.record.repo.full_name.as_str();
        // The owner too where the column has room (from 140 columns).
        let short = if c.owners {
            name
        } else {
            name.rsplit('/').next().unwrap_or(name)
        };
        spans.push(Span::styled(fit(&clean(short), c.repo, ell), t.muted));
        spans.push(Span::raw(" "));
    }
    spans.push(Span::styled(
        right(&format!("#{}", i.record.number), c.number, ell),
        t.muted,
    ));
    spans.push(Span::raw(" "));
    // The tags after the title, at its end; brackets without the
    // terminal's tones (ADR 0005).
    let bare = t.toned();
    let tags = tags(i, c.owners, t);
    let tag_text: Vec<String> = tags
        .iter()
        .map(|(tag, _)| {
            if bare {
                tag.clone()
            } else {
                format!("[{tag}]")
            }
        })
        .collect();
    let tags_w: usize = tag_text.iter().map(|s| width(s) + 1).sum();
    // Tags give way to a title of fewer than 12 cells, the last first.
    let mut keep = tags.len();
    while keep > 0 && c.title < 12 + tag_text[..keep].iter().map(|s| width(s) + 1).sum::<usize>() {
        keep -= 1;
    }
    let tags_w = if keep == tags.len() {
        tags_w
    } else {
        tag_text[..keep].iter().map(|s| width(s) + 1).sum()
    };
    let title_w = c.title.saturating_sub(tags_w);
    let title = clean(&i.record.title);
    spans.push(Span::styled(
        title_before_note(&title, cols, title_w, ell),
        t.body,
    ));
    for ((_, style), text) in tags.iter().zip(&tag_text).take(keep) {
        spans.push(Span::raw(" "));
        spans.push(Span::styled(text.clone(), *style));
    }
    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        right(&age(ctx.now_ms, i.record.updated_at_ms), c.updated, ell),
        t.muted,
    ));
    Line::from(spans)
}

/// The words for a fix PR's CI at its read.
pub(super) fn ci_words(pr: &FixPr) -> &'static str {
    match (pr.ci_known, pr.ci_state) {
        (false, _) => "CI not known",
        (true, None) => "no checks",
        (true, Some(CiState::Success)) => "CI passing",
        (true, Some(CiState::Failure | CiState::Error)) => "CI failing",
        (true, Some(CiState::Pending | CiState::Expected)) => "CI running",
    }
}

/// The words for a fix PR's review decision at its read.
pub(super) fn review_words(pr: &FixPr) -> &'static str {
    match (pr.review_known, pr.review_decision) {
        (false, _) => "review not known",
        (true, None) => "no review required",
        (true, Some(ReviewDecision::Approved)) => "approved",
        (true, Some(ReviewDecision::ChangesRequested)) => "changes requested",
        (true, Some(ReviewDecision::ReviewRequired)) => "review required",
    }
}

/// `alice`, or `(dependabot)` for a bot, or `(unknown)`.
pub(super) fn who(login: Option<&str>, kind: AuthorKind) -> String {
    clean(&super::text::author_in_text(login, kind))
}

/// The pane's facts of `issue`, from its row and the pane's read
/// (docs/specs/issues.md: The preview).
fn pane_facts(
    issue: &StoredIssue,
    read: Option<&Read>,
    me: Option<&str>,
    ctx: &Ctx<'_>,
    cols: usize,
) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let now = ctx.now_ms;
    let r = &issue.record;
    let mut out = Vec::new();
    // The ref line: ref, reporter, how it stands, type.
    let reporter = match r.author_login.as_deref() {
        Some(a) if Some(a) == me => "you".to_owned(),
        login => who(login, r.author_kind),
    };
    let mut parts = vec![
        format!("{}#{}", clean(&r.repo.full_name), r.number),
        reporter,
        issue.standing().words().to_owned(),
    ];
    if let Some(Some(kind)) = &r.issue_type {
        parts.push(clean(kind));
    }
    out.extend(padded(&Line::styled(parts.join(" · "), t.muted), cols));
    if issue.moved_to.is_some() {
        // Its new place by name, from the pane's read; never the ID.
        let to = match read {
            Some(Read::Stored(p)) if p.issue.id == issue.id => p.moved_ref.as_deref(),
            _ => None,
        };
        let words = match to {
            Some(to) => format!("moved to {}", clean(to)),
            None => "moved to another repo".to_owned(),
        };
        out.extend(padded(&Line::styled(words, t.notable), cols));
    }
    out.push(Line::raw(""));
    out.extend(fix_facts(issue, t, cols));
    if let Some(ship) = ship_words(issue, t) {
        out.extend(fact("Ship", ship, cols, t));
    }
    if r.labels_total > 0 {
        let mut names: Vec<String> = r.labels.iter().map(|l| clean(&l.name)).collect();
        let more = r.labels_total.saturating_sub(r.labels.len() as u64);
        if more > 0 {
            names.push(format!("{more} more"));
        }
        out.extend(fact("Labels", vec![Span::raw(names.join(" · "))], cols, t));
    }
    match &r.issue_type {
        Some(Some(_)) | Some(None) => {}
        None => out.extend(fact(
            "Type",
            vec![Span::styled(super::status::NOT_KNOWN, t.muted)],
            cols,
            t,
        )),
    }
    if let Some(words) = fields_fact(r, t) {
        out.extend(fact("Fields", words, cols, t));
    }
    let assign = if r.assignees_total == 0 {
        vec![Span::styled("nobody", t.muted)]
    } else {
        let mut names: Vec<String> = r
            .assignees
            .iter()
            .map(|a| who(Some(&a.login), a.kind))
            .collect();
        let more = r.assignees_total.saturating_sub(r.assignees.len() as u64);
        if more > 0 {
            names.push(format!("{more} more"));
        }
        vec![Span::raw(names.join(" · "))]
    };
    out.extend(fact("Assign", assign, cols, t));
    if let Some(Read::Stored(p)) = read
        && let Some(reply) = &p.reply
    {
        let words = match reply {
            Reply::First {
                login,
                association,
                wait_ms,
                ..
            } => vec![Span::raw(format!(
                "first +{} ({}, {})",
                age(*wait_ms, 0),
                clean(login),
                association.to_lowercase()
            ))],
            Reply::None => vec![Span::styled("no member reply yet", t.notable)],
            Reply::NotKnown => vec![Span::styled("not known (older comments not read)", t.muted)],
        };
        out.extend(fact("Reply", words, cols, t));
    }
    if let Some(d) = r.dependencies.filter(|d| d.blocked_by_open > 0) {
        out.extend(fact(
            "Blocked",
            vec![Span::styled(
                format!(
                    "by {}",
                    count(d.blocked_by_open, "open issue", "open issues")
                ),
                t.notable,
            )],
            cols,
            t,
        ));
    }
    if let Some(sub) = r.sub_issues.filter(|s| s.total > 0) {
        out.extend(fact(
            "Subs",
            vec![Span::raw(format!(
                "{} of {} closed",
                sub.completed, sub.total
            ))],
            cols,
            t,
        ));
    }
    let comments = match r.comments_total {
        Some(n) => count(n, "comment", "comments"),
        None => "comments not known".to_owned(),
    };
    out.extend(padded(
        &Line::styled(
            format!(
                "updated {} · {comments} · data from {}",
                ago(now, r.updated_at_ms),
                ago(now, issue.fetched_at_ms)
            ),
            t.muted,
        ),
        cols,
    ));
    out
}

/// The Fix fact: each closing PR read, the one the row shows first, or
/// what closed the issue when no PR links it.
pub(super) fn fix_facts(issue: &StoredIssue, t: &Theme, cols: usize) -> Vec<Line<'static>> {
    let r = &issue.record;
    let mut out = Vec::new();
    let Some(fixes) = r.fixes.as_ref() else {
        return fact(
            "Fix",
            vec![Span::styled(
                format!(
                    "{} not known (the closing PRs were not read)",
                    t.icons.unknown
                ),
                t.muted,
            )],
            cols,
            t,
        );
    };
    let shown = match ngt_core::issues::fix_of(Some(fixes)) {
        Fix::Pr { at, .. } => Some(at),
        _ => None,
    };
    let mut order: Vec<usize> = (0..fixes.prs.len()).collect();
    order.sort_by_key(|i| (Some(*i) != shown, FixState::of(&fixes.prs[*i]), *i));
    for (n, i) in order.into_iter().enumerate() {
        let pr = &fixes.prs[i];
        let state = FixState::of(pr);
        let (g, style) = fix_glyph(state, t);
        let label = if n == 0 { "Fix" } else { "" };
        let mut words = format!(
            " #{} by {}",
            pr.number,
            who(pr.author_login.as_deref(), pr.author_kind)
        );
        if pr.repo.full_name != r.repo.full_name {
            words = format!(
                " {}#{} by {}",
                clean(&pr.repo.full_name),
                pr.number,
                who(pr.author_login.as_deref(), pr.author_kind)
            );
        }
        words.push_str(&format!(" · {}", state.word()));
        out.extend(fact(
            label,
            vec![Span::styled(g, style), Span::raw(words)],
            cols,
            t,
        ));
        // An open PR's review and CI, each unless its state said it.
        if pr.state == PrState::Open {
            let words: Vec<&str> = [
                (state != FixState::Approved).then(|| review_words(pr)),
                (state != FixState::Failing).then(|| ci_words(pr)),
            ]
            .into_iter()
            .flatten()
            .collect();
            if !words.is_empty() {
                out.extend(fact(
                    "",
                    vec![Span::styled(words.join(" · "), t.muted)],
                    cols,
                    t,
                ));
            }
        }
    }
    let more = fixes.total.saturating_sub(fixes.prs.len() as u64);
    if more > 0 {
        out.extend(fact(
            if fixes.prs.is_empty() { "Fix" } else { "" },
            vec![Span::styled(
                format!(
                    "{} {} not read",
                    t.icons.unknown,
                    count(more, "more PR links it,", "more PRs link it,")
                ),
                t.muted,
            )],
            cols,
            t,
        ));
    }
    if fixes.total == 0 {
        let words = match r.closer.as_ref().map(|c| (&c.by, c.actor.as_ref())) {
            Some((ClosedBy::Pr { pr }, _)) => format!(
                "closed by {}#{}, which GitHub does not list as closing",
                clean(&pr.full_name),
                pr.number
            ),
            Some((ClosedBy::Commit { oid }, _)) => format!(
                "closed by commit {}, and no PR links it",
                oid.chars().take(7).collect::<String>()
            ),
            Some((ClosedBy::NoCloser, Some(a))) => {
                format!("closed by {}, no PR links it", who(Some(&a.login), a.kind))
            }
            Some((ClosedBy::NoCloser, None)) => "no PR links it".to_owned(),
            Some((ClosedBy::Project, _)) => {
                "closed by a project's automation, no PR links it".to_owned()
            }
            Some((ClosedBy::Unknown, _)) => {
                "no PR links it; what closed it is not known".to_owned()
            }
            None => "no PR links it".to_owned(),
        };
        out.extend(fact("Fix", vec![Span::styled(words, t.muted)], cols, t));
    }
    out
}

/// The Ship fact's words; `None` when no PR links the issue. A fix in
/// another repo names that repo. An issue closed as not planned or as a
/// duplicate was not fixed by the PR that links it: as the row shows no
/// ship tag, the line says only where that PR is (second review of
/// NEX-422).
pub(super) fn ship_words(issue: &StoredIssue, t: &Theme) -> Option<Vec<Span<'static>>> {
    let repo = ship_repo(issue, true);
    let in_repo = repo.as_ref().map_or(String::new(), |r| format!(" in {r}"));
    let standing = issue.standing();
    if !issue.ship.tagged(standing) {
        let what = match &issue.ship {
            Ship::In {
                release,
                prerelease,
            } => {
                let pre = if *prerelease { " (pre-release)" } else { "" };
                let repo = repo.as_ref().map_or(String::new(), |r| format!("{r} "));
                Some(format!("the linked PR is in {repo}{}{pre}", clean(release)))
            }
            Ship::NotReleased => Some(format!("the linked PR merged{in_repo}, not released")),
            _ => None,
        };
        if let Some(what) = what {
            return Some(vec![Span::styled(
                format!("{what}; the issue was {}", standing.words()),
                t.muted,
            )]);
        }
    }
    Some(match &issue.ship {
        Ship::NoFix => return None,
        Ship::NotMerged => vec![Span::styled("not merged", t.muted)],
        Ship::In {
            release,
            prerelease,
        } => {
            let pre = if *prerelease { " (pre-release)" } else { "" };
            let repo = repo.map_or(String::new(), |r| format!("{r} "));
            vec![
                Span::styled(t.icons.ok, t.good),
                Span::styled(format!(" in {repo}{}{pre}", clean(release)), t.good),
            ]
        }
        Ship::NotReleased => vec![Span::styled(
            format!("merged{in_repo}, not released"),
            t.notable,
        )],
        Ship::NoReleases => vec![Span::styled(
            match &repo {
                Some(r) => format!("merged; {r} makes no releases"),
                None => "merged; the repo makes no releases".to_owned(),
            },
            t.muted,
        )],
        Ship::Reverted => vec![Span::styled(
            format!("merged{in_repo}, but its merge was reverted"),
            t.notable,
        )],
        Ship::MergedOpen => vec![Span::styled(
            format!("merged{in_repo}, but the issue is open"),
            t.notable,
        )],
        Ship::Unknown(why) => vec![Span::styled(
            format!("{} ({})", super::status::NOT_KNOWN, unknown_words(*why)),
            t.muted,
        )],
    })
}

fn unknown_words(why: ShipUnknown) -> &'static str {
    why.words()
}

/// The view's key among top-level views.
pub(crate) fn view_key() -> String {
    NAME.to_owned()
}

impl Component for IssuesView {
    fn name(&self) -> &'static str {
        "issues"
    }

    /// `d`, `C` and `T` keep their cells on an issue with no fix read
    /// (NEX-441), while another row shown has one.
    fn reserved(&self, index: usize) -> bool {
        self.answers(index)
            && if self.on_triage() {
                self.triage.any_fix()
            } else {
                self.any_fix
            }
    }

    fn subject(&self) -> Subject<'_> {
        let row = if self.on_triage() {
            self.triage.selected().map(|r| &r.issue)
        } else {
            self.selected()
        };
        row.map_or_else(Subject::default, Subject::of_issue)
    }

    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        if self.on_triage() {
            super::triage::VERBS
        } else {
            VERBS
        }
    }

    /// `d`, `C` and `T` on an issue with no fix read say why.
    fn answers(&self, index: usize) -> bool {
        let verb = self.row_verbs().iter().any(|(i, _)| *i == index);
        verb && !self.typing() && self.subject().issue.is_some()
    }

    fn keymap(&self) -> &'static [Entry] {
        if self.on_triage() {
            super::triage::KEYS
        } else {
            KEYS
        }
    }

    fn edited(&mut self, text: std::result::Result<String, String>) -> Action {
        self.triage.edited(text)
    }

    fn filter_to(&mut self, query: &str) -> Action {
        let filter = self.filter.get_or_insert_with(FilterLine::new);
        filter.set_text(query);
        filter.stop_editing();
        self.filter_step(filter_line::Step::Changed)
    }

    fn outside_scope(&self, scope: &ngt_core::scope::Scope) -> bool {
        self.filter
            .as_ref()
            .is_some_and(|f| scope.asked_outside(f.applied()))
    }

    fn scope_tally(&self) -> Option<ngt_core::scope::Tally> {
        self.view.as_ref()?;
        let filter = self.filter.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut tally = ngt_core::scope::Tally::new(
            filter
                .into_iter()
                .flat_map(|f| f.full_repos().map(str::to_owned)),
        );
        for i in self.issues() {
            if filter.is_some_and(|f| !f.matches(i, now)) {
                continue;
            }
            tally.add(&i.record.repo.full_name);
        }
        Some(tally)
    }

    fn available(&self, index: usize) -> bool {
        if self.on_triage() {
            use super::triage as tr;
            return match index {
                tr::TABS => self.tabs.len() > 1,
                tr::SYNC => true,
                tr::PREVIEW => self.preview_room(),
                tr::SCROLL_PREVIEW => self.preview_on() && self.triage.selected().is_some(),
                i => self.triage.available(i),
            };
        }
        match index {
            CLEAR => self.filter.is_some(),
            TABS => self.tabs.len() > 1,
            FACETS => !self.shown.is_empty(),
            OPEN | MOVE | ENDS | PAGE | BROWSE => self.selected().is_some(),
            PREVIEW => self.preview_room(),
            SCROLL_PREVIEW => self.preview_on() && self.selected().is_some(),
            _ => true,
        }
    }

    fn take_message(&mut self) -> Option<Message> {
        self.triage.take_message().or_else(|| self.note.take())
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        self.fresh_line(ctx)
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        // A triage dialog shows its keys on its border.
        if self.on_triage() && self.triage.typing() {
            return Some(&[]);
        }
        self.filter
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        if self.on_triage() {
            return self.triage.typing();
        }
        self.facets.is_open() || self.filter.as_ref().is_some_and(FilterLine::editing)
    }

    fn next_frame_ms(&self, now_ms: i64, t: &Theme) -> Option<i64> {
        let wait = self
            .selected()
            .filter(|i| self.preview_on() && self.read_of(&i.id).is_none())
            .and_then(|_| self.wait.next_frame_ms(now_ms));
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .chain(wait)
            .min()
    }

    /// The selected issue from the cache, when the pane shows and it is
    /// not read yet for this row, or the tab was read again.
    fn wants_preview(&mut self) -> Option<Command> {
        // The Triage tab's rows hold what its pane shows.
        if !self.preview_on() || self.on_triage() {
            return None;
        }
        let (id, stamp) = self.selected().map(|i| (i.id.clone(), i.fetched_at_ms))?;
        let want = (id, stamp);
        if !self.refresh && self.sent.as_ref() == Some(&want) {
            return None;
        }
        self.refresh = false;
        if self.sent.as_ref().is_none_or(|(k, _)| *k != want.0) {
            self.pane_draw.to_top();
            self.wait.end();
        }
        let cmd = Command::IssuePreview(want.0.clone());
        self.sent = Some(want);
        Some(cmd)
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane = pane.clone();
    }

    fn share_facet_memory(&mut self, memory: &facets::Shared) {
        self.facets.share(memory);
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("issues"))
    }

    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        if self.on_triage() {
            let q = self.triage.queue();
            return vec![
                Fact::new(
                    "waiting",
                    q.map_or_else(
                        || super::status::NOT_KNOWN.to_owned(),
                        |q| count(q.waiting() as u64, "issue", "issues"),
                    ),
                ),
                Fact::new(
                    "staged",
                    q.map_or_else(|| "none".to_owned(), |q| q.staged().to_string()),
                ),
                Fact::new(
                    "repos",
                    q.map_or_else(
                        || super::status::NOT_KNOWN.to_owned(),
                        |q| q.triaged().to_string(),
                    ),
                ),
            ];
        }
        let total = self.in_scope;
        let shown = self.shown.len();
        let outside = match self.outside {
            0 => String::new(),
            n => format!(", {n} outside"),
        };
        let filter = self
            .filter
            .as_ref()
            .map(|f| f.text().trim().to_owned())
            .filter(|t| !t.is_empty());
        vec![
            Fact::new(
                "showing",
                match &self.view {
                    None => super::status::NOT_KNOWN.to_owned(),
                    Some(_) if shown == total => {
                        format!("{}{outside}", count(total as u64, "issue", "issues"))
                    }
                    Some(_) => format!("{shown} of {total} issues{outside}"),
                },
            ),
            Fact::new("sort", "updated, newest first"),
            Fact::new("filter", filter.unwrap_or_else(|| "none".to_owned())),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::IssueTab {
            tab: self.active,
            sync: false,
        })
    }

    /// Updates keep it fresh while it is on the stack.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn came_back(&mut self) {
        self.refresh = true;
    }

    fn revived(&mut self, _left: u64) {
        self.refresh = true;
    }

    fn on_leave(&self) -> Option<Command> {
        Some(Command::IssuesLeft)
    }

    fn view_key(&self) -> Option<String> {
        Some(view_key())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.on_triage() && self.triage.dialog_open() {
            return self.triage.dialog_key(key);
        }
        if self.facets.is_open() {
            if let Some(word) = self.facets.key(key) {
                let step = filter_line::toggle(&mut self.filter, &word);
                self.filter_step(step);
            }
            return Action::Consumed;
        }
        if self.filter.as_ref().is_some_and(FilterLine::editing) {
            let Some(f) = self.filter.as_mut() else {
                return Action::None;
            };
            let step = f.key(key, &self.values);
            return self.filter_step(step);
        }
        keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.facets.is_open() {
            self.facets.paste(text);
            return Action::Consumed;
        }
        let Some(f) = self.filter.as_mut().filter(|f| f.editing()) else {
            return Action::None;
        };
        let step = f.paste(text);
        self.filter_step(step)
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        // With no fix: the app opens the others (`row_verbs`).
        if self.answers(index) {
            let why = self.subject().issue.map(crate::subject::no_fix);
            self.note = why.map(Message::info);
            return Action::Consumed;
        }
        if self.on_triage() {
            use super::triage as tr;
            return match index {
                tr::TABS => self.tab_key(key),
                tr::SYNC => Action::Send(Command::IssueTab {
                    tab: self.active,
                    sync: true,
                }),
                tr::PREVIEW => {
                    let (note, cmd) = super::preview::toggle(&self.pane, 'p');
                    self.note = Some(note);
                    Action::Send(cmd)
                }
                tr::SCROLL_PREVIEW => {
                    self.triage.scroll_pane(key.code == KeyCode::Char('J'));
                    Action::Consumed
                }
                i => self.triage.run(i, key),
            };
        }
        match index {
            OPEN => {
                return self.selected().map_or(Action::Consumed, |i| {
                    Action::OpenIssue(
                        Box::new(ngt_core::grammar::IssueTarget::Id(i.id.clone())),
                        Some(Box::new(i.clone())),
                    )
                });
            }
            BROWSE => return self.browse(),
            MOVE => match key.code {
                KeyCode::Char('k') | KeyCode::Up => self.cursor.up(),
                _ => self.cursor.down(),
            },
            ENDS => match key.code {
                KeyCode::Char('G') | KeyCode::End => self.cursor.last(),
                _ => self.cursor.first(),
            },
            PAGE => {
                let page = self.viewport.get().height.saturating_sub(1).max(1);
                let at = self.cursor.selected().unwrap_or(0);
                self.cursor.select(match key.code {
                    KeyCode::PageUp => at.saturating_sub(page),
                    _ => at + page,
                });
            }
            SYNC => {
                // The pane reads its row again after the sync's answer.
                self.refresh = true;
                return Action::Send(Command::IssueTab {
                    tab: self.active,
                    sync: true,
                });
            }
            FILTER => self.filter.get_or_insert_with(FilterLine::new).edit(),
            CLEAR => self.clear_filter(),
            FACETS => {
                self.facets.open(
                    self.facet_data(),
                    self.filter.as_ref().map_or("", FilterLine::text),
                );
            }
            PREVIEW => {
                let (note, cmd) = super::preview::toggle(&self.pane, 'p');
                self.note = Some(note);
                return Action::Send(cmd);
            }
            SCROLL_PREVIEW => self.pane_draw.scroll(key.code == KeyCode::Char('J')),
            TABS => return self.tab_key(key),
            _ => return Action::None,
        }
        self.seen();
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        self.triage.update(event);
        match event {
            Update::Values(values) => self.values = values.clone(),
            Update::IssueTab { key, view } if *key == self.tab().key => {
                self.set_view(view.clone());
                if self.facets.is_open() {
                    let text = self.filter.as_ref().map_or("", FilterLine::text).to_owned();
                    self.facets.refresh(self.facet_data(), &text);
                }
            }
            Update::IssueTabFailed { key, message } if *key == self.tab().key => {
                self.failed = Some(message.clone());
            }
            Update::IssueTabSizes(sizes) => {
                self.sizes = sizes.clone();
                self.counts = counts(&self.tabs, &self.sizes, self.tab_scope());
            }
            Update::IssueSyncing(key) => {
                self.syncing = key.clone();
                if key.as_deref() == Some(self.tab().key.as_str()) {
                    self.blocked = None;
                }
            }
            Update::IssuePreview { id, preview } => {
                if self.sent.as_ref().is_some_and(|(k, _)| k == id) {
                    // A changed description is wrapped again.
                    let same = matches!(
                        (self.read_of(id), preview),
                        (Some(Read::Stored(old)), Some(new)) if old.doc == new.doc
                    );
                    if !same {
                        self.body.replace(None);
                    }
                    self.read = Some((
                        id.clone(),
                        match preview {
                            Some(p) => Read::Stored(p.clone()),
                            None => Read::Missing,
                        },
                    ));
                }
            }
            Update::IssuePreviewFailed { id, message } => {
                if self.sent.as_ref().is_some_and(|(k, _)| k == id)
                    && !matches!(self.read_of(id), Some(Read::Stored(_)))
                {
                    self.read = Some((id.clone(), Read::Failed(message.clone())));
                }
            }
            Update::Reading(r) => {
                self.connecting = r.connecting;
                if r.connecting {
                    self.blocked = None;
                }
            }
            Update::Blocked {
                message,
                remediation,
                ..
            } => self.blocked = Some((message.clone(), remediation.clone())),
            Update::Account { label, .. } => self.set_account(label),
            Update::Prefs(prefs) => self.pane.set_hidden(prefs.hide_preview),
            Update::Scope(scope) => {
                let keep = self.selected().map(|i| i.id.clone());
                self.scope = scope.clone();
                self.refilter(keep, true);
            }
            _ => {}
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(f) = &self.filter {
            let above = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            f.render_popup(frame, above, ctx.theme, &self.values);
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        self.now_ms.set(ctx.now_ms);
        let screen = frame.area();
        self.size.set((screen.width, screen.height));
        if self.on_triage() {
            let banner = self.triage.banner(ctx);
            let [title, banner_area, body] = Layout::vertical([
                Constraint::Length(1),
                Constraint::Length(u16::from(banner.is_some())),
                Constraint::Fill(1),
            ])
            .areas(area);
            frame.render_widget(self.title_line(ctx, usize::from(title.width)), title);
            if let Some(line) = banner {
                frame.render_widget(line, banner_area);
            }
            self.triage.render(frame, body, ctx, self.preview_on());
            return;
        }
        let banner = self.banner(ctx);
        let editing = self.filter.as_ref().is_some_and(FilterLine::editing);
        let status_line = self.status_line(ctx);
        let has_status = editing || status_line.width() > 0;
        let [title, banner_area, body, status] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(u16::from(banner.is_some())),
            Constraint::Fill(1),
            Constraint::Length(u16::from(has_status)),
        ])
        .areas(area);
        frame.render_widget(self.title_line(ctx, usize::from(title.width)), title);
        if let Some(line) = banner {
            frame.render_widget(line, banner_area);
        }
        match &self.filter {
            Some(f) if f.editing() => f.render_input(frame, status, t, &self.values),
            _ => frame.render_widget(status_line, status),
        }
        let draw_facets = |frame: &mut Frame| {
            if self.facets.is_open() {
                self.facets.render(
                    frame,
                    area,
                    t,
                    self.filter.as_ref().map_or("", FilterLine::text),
                );
            }
        };
        if self.view.is_some() && !self.issues().is_empty() && self.shown.is_empty() {
            let query = self
                .filter
                .as_ref()
                .map(FilterLine::text)
                .filter(|q| !q.trim().is_empty());
            let mut lines = vec![Line::raw("")];
            let within = self
                .scope
                .scope()
                .filter(|_| self.outside > 0)
                .map(|s| format!(" in scope {}", clean(s.label())))
                .unwrap_or_default();
            match query {
                Some(q) => lines.push(Line::raw(format!(
                    "   No issues match /{}{within}",
                    clean(q)
                ))),
                None => lines.push(Line::raw(format!("   No issue{within}."))),
            }
            if let Some(line) = self.outside_line(ctx) {
                let mut spans = vec![Span::raw("  ")];
                spans.extend(line.spans);
                lines.push(Line::from(spans));
            }
            if query.is_some() {
                lines.push(Line::from(vec![
                    Span::raw("   "),
                    Span::styled("esc", t.key),
                    Span::styled(" clears the filter · ", t.muted),
                    Span::styled("f", t.key),
                    Span::styled(" picks values that match", t.muted),
                ]));
            }
            frame.render_widget(Paragraph::new(lines), body);
            draw_facets(frame);
            return;
        }
        if self.issues().is_empty() {
            frame.render_widget(
                Paragraph::new(self.empty_text(ctx)).wrap(Wrap { trim: false }),
                body,
            );
            draw_facets(frame);
            return;
        }
        let terminal = body.width;
        let (body, pane) = match self.selected() {
            Some(i) if self.preview_on() => {
                let (list, pane) = super::preview::split(frame, body, t);
                (list, Some((pane, i)))
            }
            _ => (body, None),
        };
        if let Some((pane, issue)) = pane {
            self.render_pane(frame, pane, issue, ctx);
        }
        let outside = self.outside_line(ctx);
        let [head, rows, below] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(line, below);
        }
        let view = self
            .viewport
            .get()
            .resize(usize::from(rows.height), self.shown.len())
            .follow(self.cursor.selected());
        self.viewport.set(view);
        // The repo, when every row on screen is in it (NEX-160).
        let mut on_screen = view.range().filter_map(|pos| self.shown_issue(pos));
        let one_repo = on_screen
            .next()
            .map(|i| &i.record.repo.full_name)
            .filter(|name| on_screen.all(|i| i.record.repo.full_name == **name));
        let c = Columns::of(body.width, terminal, one_repo.is_some(), self.widest);
        let ell = t.icons.ellipsis;
        let mut header = String::from(" S ");
        header.push_str(&fit("FIX", c.fix + 2, ell));
        header.push(' ');
        if c.repo > 0 {
            header.push_str(&fit("REPO", c.repo, ell));
            header.push(' ');
        }
        header.push_str(&right("#", c.number, ell));
        header.push(' ');
        let title = match one_repo.filter(|_| c.repo == 0) {
            Some(repo) => format!("TITLE in {}", clean(repo)),
            None => "TITLE".into(),
        };
        header.push_str(&fit(&title, c.title, ell));
        header.push(' ');
        header.push_str(&right("UPD", c.updated, ell));
        frame.render_widget(Line::styled(header, t.faint), head);
        let cols = usize::from(terminal);
        let lines: Vec<Line> = view
            .range()
            .filter_map(|pos| self.shown_issue(pos).map(|i| (pos, i)))
            .map(|(pos, i)| {
                let mut line = row(i, &c, cols, ctx);
                let selected = Some(pos) == self.cursor.selected();
                let line = if selected {
                    ctx.select_row(rows, pos - view.range().start);
                    if let Some(first) = line.spans.first_mut() {
                        *first = Span::styled(t.icons.cursor, t.accent);
                    }
                    line.style(t.selected)
                } else if self.marks.contains(&i.id) {
                    if let Some(first) = line.spans.first_mut() {
                        *first = Span::styled(t.icons.mark, t.new);
                    }
                    line
                } else {
                    line
                };
                self.tinted(line, &i.id, selected, ctx)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
        draw_facets(frame);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ngt_core::issues::{Fixes, IssueRecord};
    use ngt_proto::{Host, IssueState};

    fn stored(number: u64, updated: i64) -> StoredIssue {
        let repo = ngt_core::cache::RepoRecord {
            db_id: 7,
            node_id: "R_7".into(),
            full_name: "org/app".into(),
            is_private: false,
        };
        StoredIssue {
            id: IssueId {
                host: Host::github_com(),
                repo_db_id: 7,
                number,
            },
            record: IssueRecord {
                repo,
                number,
                node_id: format!("I_{number}"),
                title: format!("issue {number}"),
                body: None,
                state: IssueState::Open,
                state_reason: None,
                state_reason_known: true,
                issue_type: Some(None),
                fields: Some(ngt_core::issues::IssueFields::default()),
                author_login: Some("me".into()),
                author_kind: AuthorKind::User,
                author_association: "OWNER".into(),
                labels: Vec::new(),
                labels_total: 0,
                assignees: Vec::new(),
                assignees_total: 0,
                comments_total: Some(0),
                thumbs_up: Some(0),
                sub_issues: None,
                dependencies: None,
                parent: Some(None),
                duplicate_of: Some(None),
                created_at_ms: 1_000,
                updated_at_ms: updated,
                host_updated_at: "2026-11-16T00:00:00Z".into(),
                closed_at_ms: None,
                fixes: Some(Fixes {
                    total: 0,
                    prs: Vec::new(),
                }),
                closer: None,
            },
            fetched_at_ms: 1,
            fixes_at_ms: Some(1),
            moved_to: None,
            ship: Ship::NoFix,
            ship_at: None,
            state_read: None,
        }
    }

    fn view(synced: i64, issues: Vec<StoredIssue>) -> Arc<IssueTabView> {
        Arc::new(IssueTabView {
            sync: Some(SyncStatus {
                last_attempt_at_ms: synced,
                last_synced_at_ms: Some(synced),
                last_synced_end_ms: None,
                complete: Some(true),
                read_all: Some(true),
                total: None,
                last_error: None,
                next_allowed_at_ms: None,
                hidden: None,
                waiting_error: None,
                asks_error: None,
                since_error: None,
                links_error: None,
            }),
            issues,
        })
    }

    /// Second review of NEX-422: a sync's pages and its whole read count
    /// as one read for the tint limit. Two pages of 5 new rows each pass
    /// it together: no row tints, as for one read of 10. A small read
    /// after it tints again.
    #[test]
    fn a_walks_pages_count_as_one_read_for_tints() {
        let mut v = IssuesView::new(Tab::defaults());
        let old: Vec<StoredIssue> = (1..=3).map(|n| stored(n, 10)).collect();
        v.set_view(view(100, old.clone()));
        assert!(v.tints.is_empty(), "the first read tints nothing");
        // The pages of a walk: the last whole read is still at 100.
        let page = |upto: u64| {
            let mut rows = old.clone();
            rows.extend((10..10 + upto).map(|n| stored(n, 20)));
            rows
        };
        v.set_view(view(100, page(5)));
        assert_eq!(v.tints.len(), 5, "a small page tints");
        v.set_view(view(100, page(10)));
        assert!(v.tints.is_empty(), "10 rows changed in this read");
        assert!(v.burst);
        // The whole read ends the walk.
        v.set_view(view(200, page(10)));
        assert!(v.tints.is_empty());
        let mut next = page(10);
        next[0].record.updated_at_ms = 30;
        v.set_view(view(300, next));
        assert_eq!(v.tints.len(), 1, "a new read counts from 0");
    }

    /// NEX-422 follow-up (L-C): a walk that fails stores its try, not a
    /// sync: the next walk's pages count from 0, not on top of the
    /// failed walk's.
    #[test]
    fn a_failed_walk_does_not_count_against_the_next() {
        let mut v = IssuesView::new(Tab::defaults());
        let old: Vec<StoredIssue> = (1..=3).map(|n| stored(n, 10)).collect();
        v.set_view(view(100, old.clone()));
        let page = |from: u64, upto: u64| {
            let mut rows = old.clone();
            rows.extend((from..from + upto).map(|n| stored(n, 20)));
            rows
        };
        v.set_view(view(100, page(10, 5)));
        assert_eq!(v.tints.len(), 5);
        // The walk fails: the same whole read, a newer try.
        let failed = |rows| {
            let mut f = (*view(100, rows)).clone();
            f.sync.as_mut().unwrap().last_attempt_at_ms = 150;
            Arc::new(f)
        };
        v.set_view(failed(page(10, 5)));
        // The next walk's page of 5 other rows: 5, not 10.
        let mut next = (*failed(page(10, 5))).clone();
        next.issues.extend((30..35).map(|n| stored(n, 20)));
        v.set_view(Arc::new(next));
        assert_eq!(
            v.tints.keys().filter(|id| id.number >= 30).count(),
            5,
            "the next walk tints"
        );
    }

    /// Every width keeps the row inside the list, beside the pane too.
    #[test]
    fn columns_fit_every_width() {
        let w = Widest {
            fix: 7,
            number: 6,
            repo: 30,
            name: 11,
        };
        for total in 30..=260u16 {
            for one_repo in [false, true] {
                let c = Columns::of(total, total, one_repo, w);
                assert!(c.fixed() + c.title < usize::from(total).max(c.fixed() + 1));
            }
        }
        let c80 = Columns::of(80, 80, false, w);
        assert_eq!((c80.repo, c80.fix), (11, 7));
    }
}
