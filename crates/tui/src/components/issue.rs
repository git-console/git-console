//! The issue view (NEX-423, `docs/specs/issues.md`: The issue view): one
//! issue in full. Facts first: State, Fix, Ship, Journey, Blocked, Parent
//! and Sub-issues, Labels, People, Updated. Then the description and the
//! conversation, with the timeline's events between the comments. One
//! column below `TWO_COLUMNS_FROM` (160), two from there as the PR view
//! (facts left; description and conversation right).
//!
//! Every fact comes from core and the cache: the fix and the ship are
//! the row's (`issues::fix_of`, `StoredIssue::ship`, placed by
//! `ship_placed`), the journey is `issue_journey::of`, so this view, the
//! issues list, the CLI and MCP never disagree. A fact ngt does not know
//! says "not known" and why. Host text is cleaned before it is drawn.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{IssuePage, RelatedRows, StoredIssue};
use ngt_core::grammar::{IssueTarget, PrTarget};
use ngt_core::issue_journey::{self, Journey, Kind, State};
use ngt_core::issues::{ClosedBy, Fix, FixState, Ship, Standing};
use ngt_core::landed::{Ci, Release};
use ngt_core::seen::Opened;
use ngt_core::session::{Command, Update};
use ngt_proto::{AuthorKind, IssueState, PrState};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};

use super::issues::{
    ci_words, fix_cell, fix_glyph, page_of, review_words, ship_words, standing_glyph, who,
};
use super::pr_detail::{
    Columns, FOLD_ROWS, LABEL_W, count, hang, hidden_words, journey_track, label, labelled_rows,
    new_mark, wait_span,
};
use super::status::{Fresh, Message, NOT_KNOWN, Wait};
use super::text::{clean, fit, wrap_line};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;
use crate::theme::Theme;

/// The view's name, as the help and `App::shows_a_pr` know it.
pub const NAME: &str = "Issue";

/// Rows of a comment shown before `b` (as a PR's description, folded).
const COMMENT_ROWS: usize = 6;

/// Sub-issues and blockers listed at most; the rest are counted.
const LINKS_SHOWN: usize = 25;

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
        priority: 2,
        group: Group::Navigate,
        short: "scroll",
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
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "top/end",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    // It reads the issue from GitHub (NEX-231: "sync").
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open the fix PR",
        priority: 1,
        group: Group::Navigate,
        short: "fix PR",
    },
    Entry {
        keys: &[Key::char('d')],
        hint: "d",
        label: "the fix PR's diff",
        priority: 4,
        group: Group::GoTo,
        short: "fix diff",
    },
    Entry {
        keys: &[Key::char('C')],
        hint: "C",
        label: "the fix PR's checks",
        priority: 4,
        group: Group::GoTo,
        short: "fix checks",
    },
    Entry {
        keys: &[Key::char('T')],
        hint: "T",
        label: "the fix PR's x-ray",
        priority: HELP_ONLY,
        group: Group::GoTo,
        short: "fix x-ray",
    },
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous new comment",
        priority: 2,
        group: Group::Navigate,
        short: "new comment",
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "sub-issues",
        priority: 3,
        group: Group::View,
        short: "sub-issues",
    },
    Entry {
        keys: &[Key::char('b')],
        hint: "b",
        label: "all text / folded",
        priority: 3,
        group: Group::View,
        short: "fold",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::COPY,
    // NEX-424's triage keys, on this issue (docs/specs/issues.md: the
    // issue view's Keys): the Triage tab's decisions, staged the same way
    // and sent through the same confirm, which shows at once.
    triage_key(super::triage::COMMENT, 5),
    triage_key(super::triage::ASSIGN, 5),
    triage_key(super::triage::LABELS, 5),
    triage_key(super::triage::CLOSE, 5),
    triage_key(super::triage::ACCEPT, HELP_ONLY),
    triage_key(super::triage::INFO, HELP_ONLY),
    triage_key(super::triage::DUPLICATE, HELP_ONLY),
    triage_key(super::triage::TRANSFER, HELP_ONLY),
    triage_key(super::triage::SPAM, HELP_ONLY),
    triage_key(super::triage::SNOOZE, HELP_ONLY),
];

/// A triage key's entry in this view: the Triage tab's own, at this
/// view's priority.
const fn triage_key(index: usize, priority: u8) -> Entry {
    Entry {
        priority,
        ..super::triage::KEYS[index]
    }
}

/// The first triage key's place in `KEYS`, and each one's place in the
/// Triage tab's keys, in the same order.
const TRIAGE_FROM: usize = 13;
const TRIAGE: [usize; 10] = {
    use super::triage as tr;
    [
        tr::COMMENT,
        tr::ASSIGN,
        tr::LABELS,
        tr::CLOSE,
        tr::ACCEPT,
        tr::INFO,
        tr::DUPLICATE,
        tr::TRANSFER,
        tr::SPAM,
        tr::SNOOZE,
    ]
};

const SCROLL: usize = 0;
const PAGE: usize = 1;
const ENDS: usize = 2;
const SYNC: usize = 3;
const OPEN: usize = 4;
const DIFF: usize = 5;
const CHECKS: usize = 6;
const XRAY: usize = 7;
const NEW: usize = 8;
const SUBS: usize = 9;
const FULL: usize = 10;
const BROWSE: usize = 11;

type Rows = Rc<Vec<Line<'static>>>;

/// What the cached rows were built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowsKey {
    cols: usize,
    stamp: u32,
    generation: u64,
    /// The rows say ages: built again each second.
    second: i64,
    wait: i64,
    /// Nothing can be read: the waits say so (#774).
    blocked: bool,
}

/// The rows of one layout.
struct Built {
    /// Over both columns, not scrolled: the title and the ref line.
    over: Rows,
    /// The facts; empty in one column (they lead `text`).
    facts: Rows,
    /// The description and the conversation; in one column, everything.
    /// Cached parts are shared, never copied (as the PR view's `Shown`).
    text: Parts,
    /// The rows of `text` where a new comment starts (NEX-315 rules).
    new_rows: Vec<usize>,
    /// How many rows of `text` the facts and their rule take in one
    /// column: a scroll moves by them across 160 columns.
    lead: usize,
}

/// One comment's rows, kept while their key holds. The head says the
/// comment's age and whether it is new: it is built again only when
/// those words change; the text only for a new page, width, theme or `b`.
struct CommentText {
    cols: usize,
    stamp: u32,
    generation: u64,
    rows: Rows,
    head: Option<(String, bool, Rows)>,
}

/// Rows in parts: each cached part is an `Rc`, shared with the cache.
#[derive(Default)]
struct Parts {
    parts: Vec<Rows>,
    /// Rows not cached anywhere, gathered into one part.
    loose: Vec<Line<'static>>,
    len: usize,
}

impl Parts {
    fn push(&mut self, line: Line<'static>) {
        self.loose.push(line);
        self.len += 1;
    }

    fn extend(&mut self, lines: impl IntoIterator<Item = Line<'static>>) {
        for l in lines {
            self.push(l);
        }
    }

    fn share(&mut self, rows: &Rows) {
        if !self.loose.is_empty() {
            self.parts.push(Rc::new(std::mem::take(&mut self.loose)));
        }
        self.len += rows.len();
        self.parts.push(rows.clone());
    }

    fn done(mut self) -> Self {
        if !self.loose.is_empty() {
            self.parts.push(Rc::new(std::mem::take(&mut self.loose)));
        }
        self
    }

    fn len(&self) -> usize {
        self.len
    }

    /// Rows `skip..skip + take`, copied: only the rows on screen.
    fn rows(&self, skip: usize, take: usize) -> Vec<Line<'static>> {
        self.parts
            .iter()
            .flat_map(|p| p.iter())
            .chain(self.loose.iter())
            .skip(skip)
            .take(take)
            .cloned()
            .collect()
    }
}

/// The fix PR picker (Enter, `d`, `C`, `T` with several PRs).
struct Picker {
    choice: super::popup::Choice,
    goal: Goal,
}

/// The issue view.
pub struct IssueView {
    target: IssueTarget,
    /// The row it was chosen from: its facts show until the page comes.
    row: Option<StoredIssue>,
    page: Option<Arc<IssuePage>>,
    /// The cache does not hold it, and no read stored it.
    missing: bool,
    reading: bool,
    /// Why the last read failed; the stored page stays with its age.
    failed: Option<String>,
    me: Option<String>,
    /// The last visit (NEX-315): `None` until the session says,
    /// `Some(None)` on a first visit.
    opened: Option<Option<Opened>>,
    /// The `LeftPr`/`LeftIssue` commands sent before this view opened: an
    /// earlier open's answer is from before its own save.
    left_before: u64,
    /// The newest detail drawn for `SEEN_AFTER_MS`: what the visit keeps.
    seen_data: Cell<Option<i64>>,
    dwell: Cell<Option<(i64, i64)>>,
    full: bool,
    subs_open: bool,
    scroll: Cell<usize>,
    max_scroll: Cell<usize>,
    height: Cell<usize>,
    drawn_cols: Cell<Option<usize>>,
    /// The first row of each new comment in the text column, as drawn.
    new_rows: RefCell<Vec<usize>>,
    generation: Cell<u64>,
    /// Moves only when the texts change: a new page, or `b`. The cached
    /// description and comment rows are keyed on it (NEX-151 rules).
    texts: Cell<u64>,
    built: RefCell<Option<(RowsKey, Rc<Built>)>>,
    comments: RefCell<Vec<Option<CommentText>>>,
    /// The description's rows, and the width, theme stamp and texts
    /// generation they were built for.
    description: RefCell<Option<(usize, u32, u64, Rows)>>,
    picker: Option<Picker>,
    wait: Wait,
    message: Option<Message>,
    /// The Triage tab's decisions on this issue (NEX-423, NEX-424): made
    /// once the issue's ID is known, fed the queue the session sends.
    triage: Option<super::triage::TriageTab>,
    triage_queue: Option<Arc<ngt_core::triage::Queue>>,
    read_only: bool,
    demo: bool,
    /// A send of a decision on it ended: read the issue again.
    reread: bool,
}

impl IssueView {
    /// The view of the issue `target` names; `row`: the row it was
    /// chosen from.
    pub fn new(target: IssueTarget, row: Option<StoredIssue>) -> Self {
        Self {
            target,
            row,
            page: None,
            missing: false,
            reading: false,
            failed: None,
            me: None,
            opened: None,
            left_before: 0,
            seen_data: Cell::new(None),
            dwell: Cell::new(None),
            full: false,
            subs_open: false,
            scroll: Cell::new(0),
            max_scroll: Cell::new(usize::MAX),
            height: Cell::new(0),
            drawn_cols: Cell::new(None),
            new_rows: RefCell::new(Vec::new()),
            generation: Cell::new(0),
            texts: Cell::new(0),
            built: RefCell::new(None),
            comments: RefCell::new(Vec::new()),
            description: RefCell::new(None),
            picker: None,
            wait: Wait::default(),
            message: None,
            triage: None,
            triage_queue: None,
            read_only: false,
            demo: false,
            reread: false,
        }
    }

    /// Writes are off (NEX-82): the triage keys say so.
    pub fn with_read_only(mut self, on: bool) -> Self {
        self.read_only = on;
        self
    }

    /// `ngt demo`: the triage keys say so in the demo's words.
    pub fn with_demo(mut self, on: bool) -> Self {
        self.demo = on;
        self
    }

    /// The triage decisions of the issue on screen, made for its ID.
    fn triage_for(&mut self) -> Option<&mut super::triage::TriageTab> {
        let id = self.issue()?.id.clone();
        let viewer = self.me.clone();
        if self.triage.as_ref().is_none_or(|t| t.issue() != Some(&id)) {
            let mut t = super::triage::TriageTab::for_issue(id);
            t.read_only = self.read_only;
            t.demo = self.demo;
            t.set_viewer(viewer.as_deref());
            if let Some(q) = &self.triage_queue {
                t.update(&Update::TriageQueue(q.clone()));
            }
            self.triage = Some(t);
        }
        let t = self.triage.as_mut()?;
        t.focus();
        Some(t)
    }

    /// The Triage tab lists this issue: its keys act on it.
    fn in_triage(&self) -> bool {
        let Some(id) = self.issue().map(|i| &i.id) else {
            return false;
        };
        self.triage_queue
            .as_ref()
            .is_some_and(|q| q.rows().any(|r| r.issue.id == *id))
    }

    /// The viewer's login: "you" in the ref line, and their own comments
    /// are never new.
    pub fn with_viewer(mut self, account: Option<&str>) -> Self {
        self.me = account.and_then(|a| a.split('@').next()).map(str::to_owned);
        self
    }

    /// The visit commands sent before it opened (`App::left_sent`).
    pub fn after_left(mut self, sent: u64) -> Self {
        self.left_before = sent;
        self
    }

    /// The issue on screen: the page's, else the row's.
    fn issue(&self) -> Option<&StoredIssue> {
        self.page.as_deref().map(|p| &p.issue).or(self.row.as_ref())
    }

    fn changed(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }

    /// The texts changed: their cached rows are built again.
    fn texts_changed(&self) {
        self.texts.set(self.texts.get().wrapping_add(1));
        self.changed();
    }

    fn visit(&self) -> Option<&Opened> {
        self.opened.as_ref().and_then(Option::as_ref)
    }

    /// A comment GitHub dates `at_ms`, by `by`, is new since the last
    /// visit; a first visit marks nothing.
    fn is_new(&self, at_ms: i64, by: Option<&str>) -> bool {
        self.visit()
            .is_some_and(|v| v.is_new(Some(at_ms), by, self.me.as_deref()))
    }

    /// The closing PRs read, the one the FIX column shows first, then by
    /// state (as the preview lists them).
    fn fix_order(&self) -> Vec<usize> {
        let Some(fixes) = self.issue().and_then(|i| i.record.fixes.as_ref()) else {
            return Vec::new();
        };
        let shown = match ngt_core::issues::fix_of(Some(fixes)) {
            Fix::Pr { at, .. } => Some(at),
            _ => None,
        };
        let mut order: Vec<usize> = (0..fixes.prs.len()).collect();
        order.sort_by_key(|i| (Some(*i) != shown, FixState::of(&fixes.prs[*i]), *i));
        order
    }

    /// The action that opens `goal` for the closing PR at `at`.
    fn open_fix(&mut self, at: usize, goal: Goal) -> Action {
        let Some(pr) = self
            .issue()
            .and_then(|i| i.record.fixes.as_ref())
            .and_then(|f| f.prs.get(at))
        else {
            return Action::Consumed;
        };
        let target = PrTarget::Ref {
            host: None,
            full_name: pr.repo.full_name.clone(),
            number: pr.number,
        };
        Action::Find(target, goal)
    }

    /// Enter, `d`, `C`, `T`: the fix PR's view; a picker with several.
    fn fix_key(&mut self, goal: Goal) -> Action {
        let order = self.fix_order();
        match order.as_slice() {
            [] => {
                self.message = Some(Message::info(
                    "no PR that GitHub links as closing it was read",
                ));
                Action::Consumed
            }
            [one] => self.open_fix(*one, goal),
            _ => {
                self.picker = Some(Picker {
                    choice: super::popup::Choice::at(0),
                    goal,
                });
                Action::Consumed
            }
        }
    }

    /// Keys while the picker is open: it takes every key.
    fn picker_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut p) = self.picker.take() else {
            return Action::None;
        };
        let order = self.fix_order();
        let goal = match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Action::Consumed,
            KeyCode::Enter => Some(p.goal),
            KeyCode::Char('d') => Some(Goal::Diff),
            KeyCode::Char('C') => Some(Goal::Checks),
            KeyCode::Char('T') => Some(Goal::Xray),
            _ => None,
        };
        if let Some(goal) = goal {
            return match p.choice.of(order.len()) {
                Some(row) => self.open_fix(order[row], goal),
                None => Action::Consumed,
            };
        }
        p.choice.key(&key, order.len());
        self.picker = Some(p);
        Action::Consumed
    }

    /// The newest detail on screen counts as seen once it stayed
    /// `SEEN_AFTER_MS` (NEX-315), as in the PR view.
    fn dwell_on(&self, now_ms: i64) {
        let Some(data) = self
            .page
            .as_ref()
            .and_then(|p| p.detail.as_ref())
            .map(|d| d.fetched_at_ms)
        else {
            return;
        };
        let since = match self.dwell.get() {
            Some((d, since)) if d == data => since,
            _ => {
                self.dwell.set(Some((data, now_ms)));
                now_ms
            }
        };
        if now_ms - since >= super::diff::SEEN_AFTER_MS
            && self.seen_data.get().is_none_or(|at| at < data)
        {
            self.seen_data.set(Some(data));
        }
    }

    fn page_rows(&self) -> usize {
        self.height.get().saturating_sub(1).max(1)
    }

    /// The rows at `cols`, built again when what they show changes.
    fn rows(&self, ctx: &Ctx<'_>, cols: usize) -> Rc<Built> {
        let key = RowsKey {
            cols,
            stamp: ctx.theme.stamp(),
            generation: self.generation.get(),
            second: ctx.now_ms.div_euclid(1000),
            wait: self.wait.step(ctx.now_ms),
            blocked: ctx.blocked.is_some(),
        };
        if let Some((k, built)) = self.built.borrow().as_ref()
            && *k == key
        {
            return built.clone();
        }
        let built = Rc::new(self.build(ctx, cols));
        self.built.replace(Some((key, built.clone())));
        built
    }

    fn build(&self, ctx: &Ctx<'_>, width: usize) -> Built {
        let t = ctx.theme;
        let c = Columns::of(width);
        let Some(issue) = self.issue() else {
            let mut over = if self.missing {
                let words = "Not in this account's cache, and GitHub did not give it";
                super::form::missing(words, ("r", "reads it again"), width, t)
            } else {
                let said = super::form::waiting(&self.wait, "the issue", ctx);
                super::text::wrap_indented(&said, width)
            };
            if let Some(f) = self.failed.as_ref().filter(|_| !self.reading) {
                let why = format!("{} · {f}", super::status::SYNC_FAILED);
                over.extend(super::text::wrap_indented(
                    &super::form::failed(&why, t),
                    width,
                ));
            }
            return Built {
                over: Rc::new(over),
                facts: Rc::default(),
                text: Parts::default(),
                new_rows: Vec::new(),
                lead: 0,
            };
        };
        let journey = self
            .page
            .as_deref()
            .map(|p| issue_journey::of_page(p, ctx.now_ms));
        let title_cols = if c.two() { c.both() } else { width };
        let mut over = wrap_line(
            &Line::styled(format!(" {}", clean(&issue.record.title)), t.title),
            title_cols,
        );
        over.extend(wrap_line(&self.ref_line(issue, ctx), title_cols));
        let facts: Vec<Line<'static>> = self
            .fact_lines(issue, journey.as_ref(), ctx, c.fact_cols())
            .into_iter()
            .flat_map(|l| hang(l, c.fact_cols()))
            .collect();
        let mut text = Parts::default();
        let mut lead = 0;
        if c.two() {
            over.push(Line::raw(""));
        } else {
            text.extend(facts.iter().cloned());
            text.push(Line::styled(
                format!(" {}", t.icons.rule.repeat(width.saturating_sub(2))),
                t.rule,
            ));
            lead = text.len();
        }
        text.share(&self.description_rows(ctx, c.text));
        let mut new_rows = Vec::new();
        self.conversation_rows(issue, ctx, c.text, &mut text, &mut new_rows);
        Built {
            over: Rc::new(over),
            facts: Rc::new(if c.two() { facts } else { Vec::new() }),
            text: text.done(),
            new_rows,
            lead,
        }
    }

    /// The ref line: ref, how it stands, type, reporter, when it opened;
    /// where a moved issue lives now.
    fn ref_line(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let r = &issue.record;
        let mut parts = vec![
            format!("{}#{}", clean(&r.repo.full_name), r.number),
            issue.standing().words().to_owned(),
        ];
        if let Some(Some(kind)) = &r.issue_type {
            parts.push(clean(kind));
        }
        let reporter = who(r.author_login.as_deref(), r.author_kind, self.me.as_deref());
        parts.push(format!("by {reporter}"));
        parts.push(format!("opened {}", ago(ctx.now_ms, r.created_at_ms)));
        let mut spans = vec![Span::styled(format!(" {}", parts.join(" · ")), t.muted)];
        if issue.moved_to.is_some() {
            let to = self
                .page
                .as_ref()
                .and_then(|p| p.moved_ref.as_deref())
                .map_or("another repo".to_owned(), clean);
            spans.push(Span::styled(format!(" · moved to {to}"), t.notable));
        }
        Line::from(spans)
    }

    fn fact_lines(
        &self,
        issue: &StoredIssue,
        journey: Option<&Journey>,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let r = &issue.record;
        let mut out = Vec::new();
        // A failed read first: what is below is older than it looks.
        if let Some(f) = &self.failed {
            let at = self.data_ms().unwrap_or(issue.fetched_at_ms);
            out.push(Line::from(vec![
                label("Sync", t),
                Span::styled(
                    format!(
                        "{} {}: {} · data from {}",
                        t.icons.bad,
                        super::status::SYNC_FAILED,
                        clean(f),
                        ago(now, at)
                    ),
                    t.alert,
                ),
            ]));
        }
        out.push(self.state_line(issue, ctx));
        if let Some(words) = super::issues::status_fact(issue) {
            let mut spans = vec![label("Status", t)];
            spans.extend(words);
            out.push(Line::from(spans));
        }
        out.extend(self.fix_lines(issue, ctx));
        if let Some(mut ship) = ship_words(issue, t) {
            if let (Ship::In { .. }, Some(at)) = (
                &issue.ship,
                journey.and_then(|j| j.stage(Kind::Released).at_ms),
            ) {
                // After the release, before a revert that came later.
                ship.insert(
                    2.min(ship.len()),
                    Span::styled(format!(", released {}", ago(now, at)), t.muted),
                );
            }
            let mut spans = vec![label("Ship", t)];
            spans.extend(ship);
            out.push(Line::from(spans));
        }
        out.extend(self.journey_lines(issue, journey, ctx, cols));
        out.extend(self.blocked_lines(issue, ctx));
        out.extend(self.parent_line(issue, ctx));
        out.extend(self.sub_lines(issue, ctx));
        if r.labels_total > 0 {
            let mut names: Vec<String> = r.labels.iter().map(|l| clean(&l.name)).collect();
            let more = r.labels_total.saturating_sub(r.labels.len() as u64);
            if more > 0 {
                names.push(format!("{more} more"));
            }
            out.push(Line::from(vec![
                label("Labels", t),
                Span::raw(names.join(" · ")),
            ]));
        }
        if r.issue_type.is_none() {
            out.push(Line::from(vec![
                label("Type", t),
                Span::styled(format!("{} {NOT_KNOWN}", t.icons.unknown), t.muted),
            ]));
        }
        // NEX-426: the issue's fields, or that they were not read.
        if let Some(words) = super::issues::fields_fact(r, t) {
            let mut spans = vec![label("Fields", t)];
            spans.extend(words);
            out.push(Line::from(spans));
        }
        out.push(self.people_line(issue, ctx));
        let comments = match r.comments_total {
            Some(n) => super::status::count(n, "comment", "comments"),
            None => "comments not known".to_owned(),
        };
        let mut updated = vec![ago(now, r.updated_at_ms), comments];
        if let Some(n) = r.thumbs_up.filter(|n| *n > 0) {
            updated.push(format!("{n} +1"));
        }
        updated.push(format!(
            "data from {}",
            ago(now, self.data_ms().unwrap_or(issue.fetched_at_ms))
        ));
        out.push(Line::from(vec![
            label("Updated", t),
            Span::styled(updated.join(" · "), t.muted),
        ]));
        out
    }

    /// When the detail on screen was read; `None`: no detail read.
    fn data_ms(&self) -> Option<i64> {
        self.page
            .as_ref()
            .and_then(|p| p.detail.as_ref())
            .map(|d| d.fetched_at_ms)
    }

    /// State: how it stands, who closed it and when, its assignees, and
    /// the age of the read.
    fn state_line(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let r = &issue.record;
        let standing = issue.standing();
        let (g, style) = standing_glyph(standing, t);
        let mut words = standing.words().to_owned();
        if r.state == IssueState::Closed {
            match r.closer.as_ref().map(|c| (&c.by, c.actor.as_ref())) {
                Some((ClosedBy::Pr { pr }, _)) => {
                    words.push_str(&format!(" by {}", issue_ref(pr, r)));
                }
                Some((ClosedBy::Commit { oid }, _)) => words.push_str(&format!(
                    " by commit {}",
                    clean(&oid.chars().take(7).collect::<String>())
                )),
                Some((ClosedBy::NoCloser, Some(a))) => {
                    words.push_str(&format!(" by {}", who(Some(&a.login), a.kind, ctx.me)));
                }
                Some((ClosedBy::Project, _)) => words.push_str(" by a project's automation"),
                Some((ClosedBy::Unknown, _)) => words.push_str(" (who closed it is not known)"),
                Some((ClosedBy::NoCloser, None)) | None => {}
            }
            if let Some(at) = r.closed_at_ms {
                words.push_str(&format!(" · {}", ago(ctx.now_ms, at)));
            }
        }
        let assigned = if r.assignees_total == 0 && r.state == IssueState::Closed {
            String::new()
        } else if r.assignees_total == 0 {
            " · not assigned".to_owned()
        } else {
            let mut names: Vec<String> = r
                .assignees
                .iter()
                .map(|a| who(Some(&a.login), a.kind, ctx.me))
                .collect();
            let more = r.assignees_total.saturating_sub(r.assignees.len() as u64);
            if more > 0 {
                names.push(format!("{more} more"));
            }
            format!(" · assigned to {}", names.join(", "))
        };
        Line::from(vec![
            label("State", t),
            Span::styled(g, style),
            Span::raw(format!(" {words}{assigned}")),
            Span::styled(
                format!(
                    " (as of {})",
                    ago(
                        ctx.now_ms,
                        issue.state_read.map_or(issue.fetched_at_ms, |s| s.at_ms)
                    )
                ),
                t.muted,
            ),
        ])
    }

    /// Fix: one line per closing PR read, with its title and author, and
    /// a second with an open PR's review and CI; what closed the issue
    /// when no PR links it.
    fn fix_lines(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let r = &issue.record;
        let lead = |first: bool| label(if first { "Fix" } else { "" }, t);
        let Some(fixes) = r.fixes.as_ref() else {
            return vec![Line::from(vec![
                lead(true),
                Span::styled(
                    format!(
                        "{} {NOT_KNOWN} (the closing PRs were not read)",
                        t.icons.unknown
                    ),
                    t.muted,
                ),
            ])];
        };
        let mut out = Vec::new();
        for (n, at) in self.fix_order().into_iter().enumerate() {
            let pr = &fixes.prs[at];
            let state = FixState::of(pr);
            let (g, style) = fix_glyph(state, t);
            let reference = if pr.repo.db_id == r.repo.db_id {
                format!("#{}", pr.number)
            } else {
                format!("{}#{}", clean(&pr.repo.full_name), pr.number)
            };
            let mut spans = vec![
                lead(n == 0),
                Span::styled(g, style),
                Span::raw(format!(" {reference}")),
            ];
            if let Some(title) = &pr.title {
                spans.push(Span::raw(format!(" {}", clean(title))));
            }
            let mut tail = vec![who(pr.author_login.as_deref(), pr.author_kind, ctx.me)];
            match (pr.state, pr.merged_at_ms) {
                (PrState::Merged, Some(at)) => {
                    tail.push(format!("merged {}", ago(ctx.now_ms, at)));
                }
                (PrState::Closed, _) => tail.push("closed".into()),
                _ if pr.is_draft => tail.push("draft".into()),
                _ => {}
            }
            spans.push(Span::styled(format!(" · {}", tail.join(" · ")), t.muted));
            out.push(Line::from(spans));
            if pr.state == PrState::Open {
                let words: Vec<&str> = [
                    (state != FixState::Approved).then(|| review_words(pr)),
                    (state != FixState::Failing).then(|| ci_words(pr, ctx.now_ms)),
                ]
                .into_iter()
                .flatten()
                .collect();
                let mut second = vec![Span::raw(" ".repeat(LABEL_W + 2))];
                if state == FixState::Failing {
                    second.push(Span::styled("CI failing", t.alert));
                    if !words.is_empty() {
                        second.push(Span::styled(" · ", t.muted));
                    }
                }
                second.push(Span::styled(words.join(" · "), t.muted));
                out.push(Line::from(second));
            }
        }
        let more = fixes.total.saturating_sub(fixes.prs.len() as u64);
        if more > 0 {
            out.push(Line::from(vec![
                lead(out.is_empty()),
                Span::styled(
                    format!(
                        "{} {} not read",
                        t.icons.unknown,
                        super::status::count(more, "more PR links it,", "more PRs link it,")
                    ),
                    t.muted,
                ),
            ]));
        }
        if fixes.prs.len() > 1 {
            out.push(Line::from(vec![
                lead(false),
                Span::styled(format!("{} PRs close this issue", fixes.total), t.faint),
            ]));
        }
        if fixes.total == 0 {
            let words = match (
                r.state,
                r.closer.as_ref().map(|c| (&c.by, c.actor.as_ref())),
            ) {
                (IssueState::Open, _) => "no PR links it".to_owned(),
                (_, Some((ClosedBy::Pr { pr }, _))) => format!(
                    "{} closed it; GitHub does not list it as closing",
                    issue_ref(pr, r)
                ),
                (_, Some((ClosedBy::Commit { oid }, _))) => format!(
                    "closed by commit {}, and no PR links it",
                    clean(&oid.chars().take(7).collect::<String>())
                ),
                (_, Some((ClosedBy::NoCloser, Some(a)))) => {
                    format!(
                        "closed by {}, no PR links it",
                        who(Some(&a.login), a.kind, ctx.me)
                    )
                }
                (_, Some((ClosedBy::Project, _))) => {
                    "closed by a project's automation, no PR links it".to_owned()
                }
                (_, Some((ClosedBy::Unknown, _))) => {
                    "no PR links it; what closed it is not known".to_owned()
                }
                _ => "no PR links it".to_owned(),
            };
            out.push(Line::from(vec![lead(true), Span::styled(words, t.muted)]));
        }
        out
    }

    /// Journey (NEX-423): the PR's Journey drawing (NEX-385) over core's
    /// stages: a track from the report to the release, or to now, and the
    /// stages in words with their waits; what ngt does not know says so.
    fn journey_lines(
        &self,
        issue: &StoredIssue,
        journey: Option<&Journey>,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let lead = label("Journey", t);
        let Some(j) = journey else {
            return vec![Line::from(vec![
                lead,
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(" not read yet", t.muted),
            ])];
        };
        let r = &issue.record;
        let open = issue.standing() == Standing::Open;
        let released = j.stage(Kind::Released);
        let merged = j.stage(Kind::Merged).state == State::Done;
        // Merged, and the release waits: the track runs on to now.
        let waits = merged && released.state == State::None && !open;
        let ci_mark = match j.ci {
            Some(Ci::Fail) => (t.icons.bad, t.alert),
            Some(Ci::Cancelled) => (t.icons.none, t.muted),
            _ => (t.icons.ok, t.good),
        };
        let mark = |k: Kind| match k {
            Kind::Opened => (t.icons.expected, t.muted),
            Kind::FirstReply | Kind::Triaged | Kind::FixOpened => (t.icons.pending, t.accent),
            Kind::Merged | Kind::Released => (t.icons.ok, t.good),
            Kind::CiOnMain => ci_mark,
        };
        let start = r.created_at_ms;
        let mut marks: Vec<(i64, (&'static str, Style))> = j
            .stages
            .iter()
            .filter(|s| s.state == State::Done)
            .filter_map(|s| Some((s.at_ms?.max(start), mark(s.kind))))
            .collect();
        // A close that no merged fix explains is a mark of its own: a
        // merge closes the issue itself.
        let closed_alone = j.closed_at_ms.filter(|_| !merged);
        if let Some(at) = closed_alone {
            marks.push((at.max(start), (t.icons.bad, t.muted)));
        }
        marks.sort_by_key(|(at, _)| *at);
        let last = marks.last().map_or(start, |(at, _)| *at);
        if waits {
            marks.push((ctx.now_ms.max(last), (t.icons.expected, t.pending)));
        }
        let until = if open {
            ctx.now_ms.max(last)
        } else {
            marks.last().map_or(start, |(at, _)| *at)
        };
        let track = journey_track(lead, &marks, (start, until), (waits, open), cols, t);

        // A wait names the stage it counts from when that is not the
        // stage listed just before it (review of #611: "triaged +11s"
        // after the first reply counted from the report).
        let plus = |w: Option<issue_journey::Wait>, before: Kind| {
            w.map_or(String::new(), |w| {
                let after = if w.from == before {
                    String::new()
                } else {
                    format!(" after {}", stage_word(w.from))
                };
                format!(" +{}{after}", wait_span(w.ms))
            })
        };
        let stage = |name: String, wait: Option<issue_journey::Wait>, before: Kind| {
            vec![Span::styled(name, t.muted), Span::raw(plus(wait, before))]
        };
        // The last stage listed with a time; the track starts at the
        // report.
        let mut before = Kind::Opened;
        let not_known = |name: &str, why: issue_journey::Why| {
            vec![
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(format!(" {name} not known ({})", why.words()), t.muted),
            ]
        };
        let mut parts: Vec<Vec<Span<'static>>> = Vec::new();

        let reply = j.stage(Kind::FirstReply);
        match reply.state {
            State::Done => {
                let mut s = stage("first reply".into(), reply.wait, before);
                if let Some((login, association)) = &j.reply_by {
                    s.push(Span::styled(
                        format!(
                            " ({}, {})",
                            who(Some(login), AuthorKind::Unknown, ctx.me),
                            role_word(association)
                        ),
                        t.muted,
                    ));
                }
                parts.push(s);
                before = Kind::FirstReply;
            }
            State::None if open => {
                parts.push(vec![Span::styled("no member reply yet", t.notable)]);
            }
            State::None => parts.push(vec![Span::styled("no member reply", t.muted)]),
            State::Unknown(why) => parts.push(not_known("first reply", why)),
            _ => {}
        }
        let triaged = j.stage(Kind::Triaged);
        match triaged.state {
            State::Done => {
                let mut s = stage("triaged".into(), triaged.wait, before);
                if let Some(by) = &j.triaged_by
                    && j.reply_by.as_ref().is_none_or(|(r, _)| r != by)
                {
                    let by = who(Some(by), AuthorKind::Unknown, ctx.me);
                    s.push(Span::styled(format!(" ({by})"), t.muted));
                }
                parts.push(s);
                before = Kind::Triaged;
            }
            State::None if open => parts.push(vec![Span::styled("not triaged", t.muted)]),
            State::Unknown(why) => parts.push(not_known("triage", why)),
            _ => {}
        }
        let fix = j.stage(Kind::FixOpened);
        match fix.state {
            State::Done => {
                parts.push(stage("PR".into(), fix.wait, before));
                before = Kind::FixOpened;
            }
            State::Unknown(why) => parts.push(not_known("fix", why)),
            _ => {}
        }
        let merge = j.stage(Kind::Merged);
        match merge.state {
            State::Done => {
                parts.push(stage("merged".into(), merge.wait, before));
                before = Kind::Merged;
            }
            State::None if fix.state == State::Done => {
                parts.push(vec![Span::styled("not merged", t.muted)]);
            }
            _ => {}
        }
        let branch = j
            .branch
            .as_deref()
            .map_or("the default branch".to_owned(), clean);
        let ci_name = format!("CI on {branch}");
        let ci = j.stage(Kind::CiOnMain);
        // Actions' time, never the end of all CI (#663).
        let took = match plus(ci.wait, before) {
            none if none.is_empty() => {
                (j.ci_no_time.and_then(|n| n.text())).map_or(none, |why| format!(" · {why}"))
            }
            wait => format!(" · Actions{wait}"),
        };
        let words = t.icons.ascii;
        match (ci.state, j.ci) {
            _ if !merged => {}
            (State::Done, Some(Ci::Fail)) => parts.push(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(if words { "failed" } else { t.icons.bad }, t.alert),
                Span::styled(took.clone(), t.alert),
            ]),
            (State::Done, Some(Ci::Cancelled)) => parts.push(vec![
                Span::styled(format!("{ci_name} cancelled"), t.muted),
                Span::raw(took.clone()),
            ]),
            (State::Done, _) => parts.push(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(if words { "passed" } else { t.icons.ok }, t.good),
                Span::raw(took.clone()),
            ]),
            // Runs, waits, or one of the two (#870), as Landed says it.
            (State::None, Some(now)) if now.not_finished() => parts.push(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(
                    if words {
                        now.as_str().to_owned()
                    } else {
                        format!("{} {}", t.icons.pending, now.as_str())
                    },
                    t.pending,
                ),
            ]),
            (State::None, _) => {
                parts.push(vec![Span::styled(format!("no {ci_name}"), t.muted)]);
            }
            (State::Unknown(why), _) => parts.push(not_known(&ci_name, why)),
            _ => {}
        }
        if merged && ci.state == State::Done {
            before = Kind::CiOnMain;
        }
        match released.state {
            _ if !merged => {}
            State::Done => {
                let r = j
                    .release
                    .as_ref()
                    .map_or(Release::Unknown, |(name, pre)| Release::Tag {
                        name: name.clone(),
                        prerelease: *pre,
                    });
                let (name, style) = super::landed::release_label(&r, 40, t);
                let mut part = vec![
                    Span::styled(name, style),
                    Span::raw(plus(released.wait, before)),
                ];
                // The stop it made on the way (#927).
                if let Some((pre, _)) = &j.prerelease {
                    part.push(Span::styled(format!(" · first in {}", clean(pre)), t.muted));
                }
                // A prerelease that is the end: the repo publishes only
                // prereleases (review of #944, as a PR's standing).
                if j.release.as_ref().is_some_and(|(_, pre)| *pre) {
                    part.push(Span::styled(
                        " · this repo publishes only prereleases",
                        t.muted,
                    ));
                }
                parts.push(part);
                before = Kind::Released;
            }
            // In a prerelease, no stable yet: on the way (#927).
            State::None if j.prerelease.is_some() => {
                let pre = j.prerelease.as_ref().map_or("", |(name, _)| name.as_str());
                parts.push(vec![Span::styled(
                    format!("in {} (pre) · no stable yet", clean(pre)),
                    t.pending,
                )]);
            }
            State::None => parts.push(vec![Span::styled("not released yet", t.pending)]),
            State::NoReleases => parts.push(vec![Span::styled("no releases", t.muted)]),
            State::Reverted => parts.push(vec![Span::styled("reverted", t.notable)]),
            State::Unknown(why) => parts.push(not_known("release", why)),
            State::NotClaimed => {}
        }
        // The end: closed without a released fix, or open for how long.
        if let Some(at) = closed_alone {
            // From the latest stage before it, as each stage's wait.
            let wait = j
                .stages
                .iter()
                .filter_map(|s| s.at_ms.filter(|t| *t <= at).map(|t| (t, s.kind)))
                .max()
                .map(|(t, from)| issue_journey::Wait { from, ms: at - t });
            parts.push(stage(issue.standing().words().to_owned(), wait, before));
        } else if open {
            parts.push(vec![Span::styled(
                format!("open {}", wait_span(ctx.now_ms - start)),
                t.muted,
            )]);
        }
        let mut out = vec![track];
        out.extend(labelled_rows(Span::raw(" ".repeat(LABEL_W)), parts, cols));
        if let Some(total) = j.total_ms {
            out.push(Line::from(vec![
                Span::raw(" ".repeat(LABEL_W)),
                Span::styled(format!("report to release: {}", wait_span(total)), t.muted),
            ]));
        }
        out
    }

    /// Blocked: the issues that block it, each with its state and fix;
    /// GitHub's count when they were not read.
    fn blocked_lines(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let r = &issue.record;
        let read = self
            .page
            .as_ref()
            .and_then(|p| p.related.as_ref())
            .and_then(|rel| rel.blocked_by.as_ref());
        let summary = r.dependencies.filter(|d| d.blocked_by_total > 0);
        let Some(d) = summary else {
            return Vec::new();
        };
        match read.filter(|b| !b.issues.is_empty()) {
            Some(rows) => self.link_rows("Blocked", rows, r, ctx),
            None => vec![Line::from(vec![
                label("Blocked", t),
                Span::styled(
                    format!(
                        "by {} of {}",
                        super::status::count(d.blocked_by_open, "open issue", "open issues"),
                        d.blocked_by_total
                    ),
                    if d.blocked_by_open > 0 {
                        t.notable
                    } else {
                        t.muted
                    },
                ),
                Span::styled(
                    if self.reading {
                        " · reading them"
                    } else {
                        " · not read yet"
                    },
                    t.muted,
                ),
            ])],
        }
    }

    /// Parent: its ref and title, and how many of its sub-issues closed.
    fn parent_line(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let r = &issue.record;
        let link = match &r.parent {
            Some(Some(link)) => link,
            Some(None) => return None,
            // The token could not see it (#645): never "no parent".
            None => {
                return Some(Line::from(vec![
                    label("Parent", t),
                    Span::styled(super::status::NOT_KNOWN, t.muted),
                ]));
            }
        };
        let mut spans = vec![label("Parent", t), Span::raw(issue_ref(link, r))];
        if let Some(p) = self.page.as_ref().and_then(|p| p.parent.as_ref()) {
            spans.push(Span::raw(format!(" {}", clean(&p.record.title))));
            if let Some(s) = p.record.sub_issues {
                spans.push(Span::styled(
                    format!(" · {} of {} closed", s.completed, s.total),
                    t.muted,
                ));
            }
        }
        Some(Line::from(spans))
    }

    /// Sub-issues: folded, a count; unfolded (`s`), one row each with its
    /// S and FIX.
    fn sub_lines(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let r = &issue.record;
        let Some(s) = r.sub_issues.filter(|s| s.total > 0) else {
            return Vec::new();
        };
        let read = self
            .page
            .as_ref()
            .and_then(|p| p.related.as_ref())
            .map(|rel| &rel.sub_issues)
            .filter(|rows| !rows.issues.is_empty());
        let (glyph, verb) = if self.subs_open && read.is_some() {
            (t.icons.unfolded, "folds")
        } else {
            (t.icons.folded, "unfolds")
        };
        let mut words = format!(
            "{glyph} {} · {} closed",
            super::status::count(s.total, "sub-issue", "sub-issues"),
            s.completed
        );
        if read.is_some() {
            words.push_str(&format!(" · s {verb}"));
        } else {
            words.push_str(if self.reading {
                " · reading them"
            } else {
                " · not read yet"
            });
        }
        let mut out = vec![Line::from(vec![
            label("Subs", t),
            Span::styled(words, t.muted),
        ])];
        if let (true, Some(rows)) = (self.subs_open, read) {
            out.extend(self.link_rows("", rows, r, ctx));
        }
        out
    }

    /// One row per issue of `rows` (sub-issues or blockers): its S, FIX,
    /// ref and title; then how many were not read.
    fn link_rows(
        &self,
        name: &str,
        rows: &RelatedRows,
        own: &ngt_core::issues::IssueRecord,
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = Vec::new();
        for (n, (link, row)) in rows.issues.iter().take(LINKS_SHOWN).enumerate() {
            let lead = label(if n == 0 { name } else { "" }, t);
            let mut spans = vec![lead];
            match row {
                Some(i) => {
                    let (s, s_style) = standing_glyph(i.standing(), t);
                    let (f, f_style) = fix_cell(i, t);
                    spans.push(Span::styled(s, s_style));
                    spans.push(Span::raw(" "));
                    spans.push(Span::styled(f, f_style));
                    spans.push(Span::raw(format!(
                        " {} {}",
                        issue_ref(link, own),
                        clean(&i.record.title)
                    )));
                }
                None => {
                    spans.push(Span::styled(t.icons.unknown, t.muted));
                    spans.push(Span::raw(format!("   {}", issue_ref(link, own))));
                    spans.push(Span::styled(" (not in the cache)", t.muted));
                }
            }
            out.push(Line::from(spans));
        }
        let shown = rows.issues.len().min(LINKS_SHOWN) as u64;
        let more = rows.total.saturating_sub(shown);
        if more > 0 {
            out.push(Line::from(vec![
                label(if out.is_empty() { name } else { "" }, t),
                Span::styled(
                    format!("{} {more} more not shown", t.icons.ellipsis),
                    t.muted,
                ),
            ]));
        }
        out
    }

    /// People: the reporter, agents among the assignees, and how many
    /// people wrote in the conversation when every comment was read.
    fn people_line(&self, issue: &StoredIssue, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let r = &issue.record;
        let reporter = who(r.author_login.as_deref(), r.author_kind, self.me.as_deref());
        let mut parts = vec![format!("{reporter} reported")];
        let agents: Vec<String> = r
            .assignees
            .iter()
            .filter(|a| a.kind == AuthorKind::Bot)
            .map(|a| clean(&a.login))
            .collect();
        if !agents.is_empty() {
            parts.push(format!("agent {}", agents.join(", ")));
        }
        if let Some(d) = self.page.as_ref().and_then(|p| p.detail.as_ref())
            && !d.older
            && d.comments_total <= d.comments.len() as u64
        {
            let mut people: Vec<&str> = d
                .comments
                .iter()
                .filter(|c| c.author_kind != AuthorKind::Bot)
                .filter_map(|c| c.author_login.as_deref())
                .collect();
            people.sort_unstable();
            people.dedup();
            if !people.is_empty() {
                parts.push(super::status::count(
                    people.len() as u64,
                    "person in the conversation",
                    "people in the conversation",
                ));
            }
        }
        Line::from(vec![
            label("People", t),
            Span::styled(parts.join(" · "), t.muted),
        ])
    }

    /// The description (NEX-161 rules): folded to `FOLD_ROWS` rows with
    /// closed folds, or all with `b`; hidden characters marked.
    fn description_rows(&self, ctx: &Ctx<'_>, cols: usize) -> Rc<Vec<Line<'static>>> {
        let t = ctx.theme;
        if self.page.is_none() {
            return Rc::new(self.description_of(ctx, cols));
        }
        if let Some((c, stamp, texts, rows)) = self.description.borrow().as_ref()
            && *c == cols
            && *stamp == t.stamp()
            && *texts == self.texts.get()
        {
            return rows.clone();
        }
        let rows = Rc::new(self.description_of(ctx, cols));
        self.description
            .replace(Some((cols, t.stamp(), self.texts.get(), rows.clone())));
        rows
    }

    fn description_of(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(page) = self.page.as_ref() else {
            return vec![
                Line::styled(" DESCRIPTION", t.faint),
                Line::styled(
                    super::form::waiting_part(&self.wait, "the description", ctx),
                    t.muted,
                ),
                Line::raw(""),
            ];
        };
        if page.doc.lines.is_empty() {
            return vec![
                Line::styled(" DESCRIPTION", t.faint),
                Line::styled(" No description.", t.muted),
                Line::raw(""),
            ];
        }
        let mut head = vec![Span::styled(" DESCRIPTION", t.faint)];
        if let Some(tasks) = page.doc.tasks {
            head.push(Span::raw(format!(
                " · {} of {} tasks done",
                tasks.done, tasks.total
            )));
        }
        let mut out = wrap_line(&Line::from(head), cols);
        let max = (!self.full).then_some(FOLD_ROWS);
        let shown = super::doc::rows(&page.doc, cols, self.full, max, t);
        out.extend(shown.rows);
        if shown.left > 0 || (!self.full && page.doc.has_folds()) {
            let more = match shown.left {
                0 => String::new(),
                1 => "+1 line · ".to_owned(),
                n => format!("+{n} lines · "),
            };
            out.push(Line::styled(
                format!(" {} {more}b shows all", t.icons.ellipsis),
                t.muted,
            ));
        }
        out.push(Line::raw(""));
        out
    }

    /// The conversation: each comment with its author's role, ` · new`
    /// since the last visit, hidden ones folded with their reason, runs
    /// of bot comments folded into one line, and the timeline's events as
    /// faint lines between them. `b` shows all.
    fn conversation_rows(
        &self,
        issue: &StoredIssue,
        ctx: &Ctx<'_>,
        cols: usize,
        out: &mut Parts,
        new_rows: &mut Vec<usize>,
    ) {
        let t = ctx.theme;
        let Some(d) = self.page.as_ref().and_then(|p| p.detail.as_ref()) else {
            let reads = self.reading || (self.page.is_none() && !self.missing);
            // Nothing is read now (#774): the key that tries again, once.
            let words = if let Some(blocked) = ctx.blocked.filter(|_| reads) {
                let keys = blocked
                    .keys()
                    .iter()
                    .map(|(k, does)| format!(" · {k} {does}"));
                format!("not read yet{}", keys.collect::<String>())
            } else if reads {
                self.wait
                    .label("the conversation", t.icons.ellipsis, ctx.now_ms)
                    .trim_start()
                    .to_owned()
            } else {
                "not read yet".to_owned()
            };
            out.extend(wrap_line(
                &Line::from(vec![
                    Span::styled(" CONVERSATION ", t.faint),
                    Span::styled(words, t.muted),
                ]),
                cols,
            ));
            return;
        };
        let page = self.page.as_ref().expect("a detail has a page");
        let news = d
            .comments
            .iter()
            .filter(|c| self.is_new(c.created_at_ms, c.author_login.as_deref()))
            .count();
        let mut head = vec![
            Span::styled(" CONVERSATION ", t.faint),
            Span::raw(super::status::count(
                d.comments_total,
                "comment",
                "comments",
            )),
        ];
        if news > 0 {
            head.push(Span::styled(
                format!(" · {news} new since you looked"),
                t.new,
            ));
            head.push(Span::styled(" · n next", t.muted));
        }
        out.extend(wrap_line(&Line::from(head), cols));
        if d.older || d.comments_total > d.comments.len() as u64 {
            out.extend(super::text::wrap_indented(
                &Line::styled(
                    format!(
                        "   the last {} of {} comments · o opens the issue on GitHub",
                        d.comments.len(),
                        d.comments_total
                    ),
                    t.warn,
                ),
                cols,
            ));
        }
        let reporter = issue.record.author_login.as_deref();
        let mut cache = self.comments.borrow_mut();
        cache.resize_with(d.comments.len(), || None);
        let events = &d.timeline.items;
        let (mut c, mut e) = (0, 0);
        while c < d.comments.len() || e < events.len() {
            let event_first = match (d.comments.get(c), events.get(e)) {
                (Some(cm), Some(ev)) => ev.at_ms < cm.created_at_ms,
                (None, Some(_)) => true,
                _ => false,
            };
            if event_first {
                out.extend(wrap_line(&event_line(&events[e], ctx), cols));
                e += 1;
                continue;
            }
            // A run of bot comments folds into one line.
            let bot = |i: usize| {
                d.comments
                    .get(i)
                    .is_some_and(|cm| cm.author_kind == AuthorKind::Bot)
            };
            if !self.full && bot(c) {
                let from = c;
                while bot(c)
                    && events
                        .get(e)
                        .is_none_or(|ev| ev.at_ms >= d.comments[c].created_at_ms)
                {
                    c += 1;
                }
                let mut names: Vec<String> = d.comments[from..c]
                    .iter()
                    .map(|cm| clean(cm.author_login.as_deref().unwrap_or("bot")))
                    .collect();
                names.dedup();
                // The header counts new bot comments: the fold says so,
                // and `n` stops on it (review of #611).
                let news = d.comments[from..c]
                    .iter()
                    .filter(|cm| self.is_new(cm.created_at_ms, cm.author_login.as_deref()))
                    .count();
                let mut line = vec![Span::styled(
                    format!(
                        " {} {} ({})",
                        t.icons.folded,
                        count(c - from, "bot comment"),
                        names.join(", ")
                    ),
                    t.muted,
                )];
                if news > 0 {
                    new_rows.push(out.len());
                    line.push(Span::styled(format!(" · {news} new"), t.new));
                }
                line.push(Span::styled(" · b shows them", t.muted));
                out.extend(wrap_line(&Line::from(line), cols));
                continue;
            }
            let cm = &d.comments[c];
            let new = self.is_new(cm.created_at_ms, cm.author_login.as_deref());
            if new {
                new_rows.push(out.len());
            }
            let slot = &mut cache[c];
            let fresh = slot.as_ref().is_some_and(|s| {
                s.cols == cols && s.stamp == t.stamp() && s.generation == self.texts.get()
            });
            if !fresh {
                // A hidden comment's text shows only with `b`.
                let rows = if !cm.is_minimized || self.full {
                    let doc = page.comment_docs.get(c);
                    comment_text(doc.map(|d| &**d), self.full, cols, t)
                } else {
                    Vec::new()
                };
                *slot = Some(CommentText {
                    cols,
                    stamp: t.stamp(),
                    generation: self.texts.get(),
                    rows: Rc::new(rows),
                    head: None,
                });
            }
            let Some(slot) = slot.as_mut() else {
                c += 1;
                continue;
            };
            let when = ago(ctx.now_ms, cm.created_at_ms);
            let head = match &slot.head {
                Some((w, n, rows)) if *w == when && *n == new => rows.clone(),
                _ => {
                    let rows = Rc::new(comment_head(cm, reporter, &when, new, cols, ctx));
                    slot.head = Some((when, new, rows.clone()));
                    rows
                }
            };
            out.share(&head);
            out.share(&slot.rows);
            c += 1;
        }
    }
}

/// A Journey stage as a wait names it: "+3h after opened".
fn stage_word(kind: Kind) -> &'static str {
    match kind {
        Kind::Opened => "opened",
        Kind::FirstReply => "first reply",
        Kind::Triaged => "triage",
        Kind::FixOpened => "PR",
        Kind::Merged => "merge",
        Kind::CiOnMain => "CI",
        Kind::Released => "release",
    }
}

/// A comment's head: its author and their role, its age (`when`), ` ·
/// new` since the last visit, and why GitHub hid it.
fn comment_head(
    cm: &ngt_core::issues::IssueComment,
    reporter: Option<&str>,
    when: &str,
    new: bool,
    cols: usize,
    ctx: &Ctx<'_>,
) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let role = if cm.author_login.is_some() && cm.author_login.as_deref() == reporter {
        Some("reporter")
    } else if is_member(&cm.author_association) {
        Some("member")
    } else {
        None
    };
    let mut head = vec![Span::raw(format!(
        " {}",
        who(cm.author_login.as_deref(), cm.author_kind, ctx.me)
    ))];
    if let Some(role) = role {
        head.push(Span::styled(format!(" {role}"), t.muted));
    }
    head.push(Span::styled(format!(" · {when}"), t.muted));
    head.extend(new_mark(new, t));
    if cm.is_minimized {
        head.push(Span::styled(
            format!(" · {}", hidden_words(cm.minimized_reason.as_deref())),
            t.muted,
        ));
    }
    wrap_line(&Line::from(head), cols)
}

/// Whether GitHub's `authorAssociation` makes the author a member of the
/// repo's team (the triage queue's rule).
fn is_member(association: &str) -> bool {
    matches!(association, "OWNER" | "MEMBER" | "COLLABORATOR")
}

/// `member` for the team's associations, else GitHub's word in lower
/// case.
fn role_word(association: &str) -> String {
    if is_member(association) {
        "member".to_owned()
    } else {
        clean(&association.to_lowercase())
    }
}

/// `#12` in the issue's own repo, else `owner/name#12`.
fn issue_ref(link: &ngt_core::issues::IssueLink, own: &ngt_core::issues::IssueRecord) -> String {
    if link.repo_db_id == own.repo.db_id {
        format!("#{}", link.number)
    } else {
        format!("{}#{}", clean(&link.full_name), link.number)
    }
}

/// One comment's text rows, three cells in: its first `COMMENT_ROWS`
/// rows with closed folds, or all with `full`.
fn comment_text(
    doc: Option<&ngt_core::markdown::Doc>,
    full: bool,
    cols: usize,
    t: &Theme,
) -> Vec<Line<'static>> {
    let Some(doc) = doc.filter(|d| !d.lines.is_empty()) else {
        return Vec::new();
    };
    let room = cols.saturating_sub(2).max(10);
    let max = (!full).then_some(COMMENT_ROWS);
    let shown = super::doc::rows(doc, room, full, max, t);
    let mut out: Vec<Line<'static>> = shown
        .rows
        .into_iter()
        .map(|mut l| {
            l.spans.insert(0, Span::raw("  "));
            l
        })
        .collect();
    if shown.left > 0 || (!full && doc.has_folds()) {
        let more = match shown.left {
            0 => String::new(),
            1 => "+1 line · ".to_owned(),
            n => format!("+{n} lines · "),
        };
        out.push(Line::styled(
            format!("   {} {more}b shows all", t.icons.ellipsis),
            t.muted,
        ));
    }
    out
}

/// A timeline event as a faint line between the comments.
fn event_line(e: &ngt_core::issues::TimelineItem, ctx: &Ctx<'_>) -> Line<'static> {
    let t = ctx.theme;
    let who = e
        .actor
        .as_ref()
        .map_or(ngt_core::text::UNKNOWN_AUTHOR.to_owned(), |a| {
            who(Some(&a.login), a.kind, ctx.me)
        });
    let what = e.subject.as_deref().map(clean);
    let what = what.as_deref();
    let words = match (e.kind.as_str(), what) {
        ("labeled", Some(l)) => format!("labelled {l}"),
        ("unlabeled", Some(l)) => format!("removed the label {l}"),
        ("assigned", Some(a)) if a == who => "self-assigned".to_owned(),
        ("assigned", Some(a)) => format!("assigned {a}"),
        ("unassigned", Some(a)) => format!("unassigned {a}"),
        ("closed", _) => "closed it".to_owned(),
        ("reopened", _) => "reopened it".to_owned(),
        ("transferred", Some(r)) => format!("moved it from {r}"),
        ("transferred", None) => "moved it here".to_owned(),
        ("duplicate", Some(r)) => format!("marked it a duplicate of {r}"),
        ("connected", Some(r)) => format!("linked {r}"),
        ("typed", Some(k)) => format!("set the type to {k}"),
        (kind, Some(s)) => format!("{} {s}", clean(kind)),
        (kind, None) => clean(kind),
    };
    Line::styled(
        format!(
            "   {} {who} {words} · {}",
            t.icons.not_yet,
            ago(ctx.now_ms, e.at_ms)
        ),
        t.faint,
    )
}

impl Component for IssueView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn subject(&self) -> Subject<'_> {
        let page = self.page.as_deref();
        Subject {
            landing: page.and_then(|p| p.landing.as_ref()),
            page,
            ..self
                .issue()
                .map_or_else(Subject::default, Subject::of_issue)
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        let issue = self.issue();
        match index {
            OPEN | DIFF | CHECKS | XRAY => !self.fix_order().is_empty(),
            NEW => !self.new_rows.borrow().is_empty(),
            SUBS => {
                issue
                    .and_then(|i| i.record.sub_issues)
                    .is_some_and(|s| s.total > 0)
                    && self
                        .page
                        .as_ref()
                        .and_then(|p| p.related.as_ref())
                        .is_some_and(|r| !r.sub_issues.issues.is_empty())
            }
            BROWSE => issue.is_some(),
            i if i >= TRIAGE_FROM => {
                self.in_triage()
                    && self
                        .triage
                        .as_ref()
                        .is_none_or(|t| t.available(TRIAGE[i - TRIAGE_FROM]))
            }
            _ => true,
        }
    }

    /// A triage key on an issue the Triage tab does not list says why.
    fn answers(&self, index: usize) -> bool {
        index >= TRIAGE_FROM && self.issue().is_some()
    }

    fn disarm(&self) {
        if let Some(t) = &self.triage {
            t.disarm();
        }
    }

    fn typing(&self) -> bool {
        self.triage.as_ref().is_some_and(|t| t.typing())
    }

    /// A triage dialog shows its keys on its border.
    fn typing_hints(&self) -> Option<&'static [Entry]> {
        self.typing().then_some(&[])
    }

    fn edited(&mut self, text: std::result::Result<String, String>) -> Action {
        self.triage
            .as_mut()
            .map_or(Action::None, |t| t.edited(text))
    }

    /// A decision staged on this issue opens its confirm at once; a sent
    /// one reads the issue again from the cache.
    fn take_action(&mut self) -> Option<Action> {
        if std::mem::take(&mut self.reread) {
            return Some(Action::Send(Command::OpenIssue {
                target: self.target.clone(),
                refresh: false,
            }));
        }
        self.triage.as_mut()?.take_confirm()
    }

    fn take_message(&mut self) -> Option<Message> {
        self.message
            .take()
            .or_else(|| self.triage.as_mut().and_then(|t| t.take_message()))
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.picker.is_some() {
            return self.picker_key(key);
        }
        if let Some(t) = self.triage.as_mut().filter(|t| t.dialog_open()) {
            return t.dialog_key(key);
        }
        crate::keys::dispatch(self, key)
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        let scroll = self.scroll.get();
        let max = self.max_scroll.get();
        match index {
            SCROLL if matches!(key.code, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll.set(scroll.saturating_sub(1));
            }
            SCROLL => self.scroll.set(scroll.saturating_add(1).min(max)),
            PAGE if key.code == KeyCode::PageUp => {
                self.scroll.set(scroll.saturating_sub(self.page_rows()));
            }
            PAGE => self
                .scroll
                .set(scroll.saturating_add(self.page_rows()).min(max)),
            ENDS if matches!(key.code, KeyCode::Char('g') | KeyCode::Home) => self.scroll.set(0),
            ENDS => self.scroll.set(max),
            SYNC => {
                return Action::Send(Command::OpenIssue {
                    target: self.target.clone(),
                    refresh: true,
                });
            }
            OPEN => return self.fix_key(Goal::Pr),
            DIFF => return self.fix_key(Goal::Diff),
            CHECKS => return self.fix_key(Goal::Checks),
            XRAY => return self.fix_key(Goal::Xray),
            NEW => {
                let rows = self.new_rows.borrow().clone();
                let back = key.code == KeyCode::Char('N');
                // The comment's first row near the top, one row above it.
                let at = |r: usize| r.saturating_sub(1);
                let next = if back {
                    rows.iter().rev().map(|r| at(*r)).find(|r| *r < scroll)
                } else {
                    rows.iter().map(|r| at(*r)).find(|r| *r > scroll)
                };
                match next.or_else(|| {
                    // Round the ends, as `n` does in the PR view.
                    if back { rows.last() } else { rows.first() }.map(|r| at(*r))
                }) {
                    Some(r) => self.scroll.set(r.min(max)),
                    None => return Action::Consumed,
                }
            }
            SUBS => {
                self.subs_open = !self.subs_open;
                self.changed();
            }
            FULL => {
                self.full = !self.full;
                self.texts_changed();
            }
            BROWSE => {
                return self.issue().map_or(Action::Consumed, |i| {
                    Action::Send(Command::Browse(page_of(i)))
                });
            }
            i if i >= TRIAGE_FROM => {
                if !self.in_triage() {
                    self.message = Some(Message::info(
                        // Short: the header shows it (review of #611: the
                        // longer words were cut at 120 columns).
                        "this issue is not in the Triage tab · o opens it on GitHub",
                    ));
                    return Action::Consumed;
                }
                return match self.triage_for() {
                    Some(t) => t.run(TRIAGE[i - TRIAGE_FROM], key),
                    None => Action::Consumed,
                };
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            Update::Account { label, .. } => {
                self.me = Some(super::text::login_of(label).to_owned());
            }
            Update::IssuePage { target, page } if *target == self.target => {
                // The texts are built again for a new read.
                if page.is_some()
                    && self.page.as_ref().map(Arc::as_ptr) != page.as_ref().map(Arc::as_ptr)
                {
                    self.comments.borrow_mut().clear();
                    self.texts_changed();
                }
                self.missing = page.is_none() && !self.reading && self.row.is_none();
                if page.is_some() {
                    self.page = page.clone();
                }
                self.changed();
            }
            Update::IssueRead {
                target,
                reading,
                failed,
            } if *target == self.target => {
                self.reading = *reading;
                if *reading {
                    self.missing = false;
                } else {
                    self.failed = failed.clone();
                    self.missing = self.page.is_none() && self.row.is_none();
                }
                self.changed();
            }
            Update::IssueOpened {
                target,
                opened,
                left,
            } if *target == self.target && *left >= self.left_before => {
                if self.opened.is_none() {
                    self.opened = Some(opened.clone());
                    self.changed();
                }
            }
            Update::TriageQueue(q) => {
                self.triage_queue = Some(q.clone());
                if let Some(t) = self.triage.as_mut() {
                    t.update(event);
                    t.focus();
                }
            }
            Update::TriageSent(sent) => {
                let ours = self
                    .issue()
                    .is_some_and(|i| sent.issues.iter().any(|s| s.id == i.id));
                if let Some(t) = self.triage.as_mut() {
                    t.update(event);
                }
                self.reread |= sent.done && ours;
            }
            // Only while a decision of this view is open: else the Triage
            // tab's failure is the tab's to say.
            Update::TriageFailed(_) if self.triage.as_ref().is_some_and(|t| t.dialog_open()) => {
                if let Some(t) = self.triage.as_mut() {
                    t.update(event);
                }
            }
            Update::TriageStaged(_)
            | Update::TriageReplies { .. }
            | Update::TriagePrepared(_)
            | Update::TriageRefused(_) => {
                if let Some(t) = self.triage.as_mut() {
                    t.update(event);
                }
            }
            _ => {}
        }
    }

    fn next_frame_ms(&self, now_ms: i64, _theme: &Theme) -> Option<i64> {
        let waits = self.page.is_none() && !self.missing;
        let label = waits.then(|| self.wait.next_frame_ms(now_ms)).flatten();
        let seen = self
            .dwell
            .get()
            .filter(|(data, _)| self.seen_data.get().is_none_or(|s| s < *data))
            .map(|(_, since)| since + super::diff::SEEN_AFTER_MS);
        label.into_iter().chain(seen).min()
    }

    fn came_back(&mut self) {
        self.dwell.set(None);
    }

    /// Back after a leave is a new visit: the leave saved this one.
    fn revived(&mut self, left: u64) {
        self.opened = None;
        self.left_before = left;
        self.changed();
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        Fresh {
            at_ms: self
                .data_ms()
                .or_else(|| self.issue().map(|i| i.fetched_at_ms)),
            reading: self.reading,
            connecting: false,
            failed: self.failed.as_ref().map(|_| super::status::SYNC_FAILED),
            stale_after_ms: 2 * ngt_core::session::schedule::FOCUSED.as_millis() as i64,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    /// The large header's facts: how it stands, its fix and ship, when it
    /// changed.
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        let Some(i) = self.issue() else {
            return Vec::new();
        };
        let mut fix = match ngt_core::issues::fix_of(i.record.fixes.as_ref()) {
            Fix::None => "no PR".to_owned(),
            Fix::Pr {
                state, sure: true, ..
            } => state.word().to_owned(),
            _ => NOT_KNOWN.to_owned(),
        };
        // The row's ship tag, in its words.
        if i.ship.tagged(i.standing()) {
            match &i.ship {
                Ship::In {
                    release,
                    prerelease,
                    reverted_by,
                    ..
                } => {
                    // A prerelease is a stop on the way (#927).
                    let pre = if *prerelease { " (pre)" } else { "" };
                    fix.push_str(&format!(", in {}{pre}", clean(release)));
                    if reverted_by.is_some() {
                        fix.push_str(", reverted");
                    }
                }
                Ship::NotReleased => fix.push_str(", not released"),
                Ship::Reverted => fix.push_str(", reverted"),
                _ => {}
            }
        }
        vec![
            Fact::new("state", i.standing().words()),
            Fact::new("fix", fix),
            Fact::new("updated", ago(ctx.now_ms, i.record.updated_at_ms)),
        ]
    }

    fn crumb(&self) -> Option<super::Crumb> {
        let number = match &self.target {
            IssueTarget::Id(id) => id.number,
            IssueTarget::Ref { number, .. } => *number,
        };
        Some(super::Crumb::new(format!("issue #{number}")))
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::OpenIssue {
            target: self.target.clone(),
            refresh: false,
        })
    }

    /// The visit (NEX-315 rules): the newest detail drawn. A view that
    /// drew none saves nothing.
    fn saves(&self) -> Option<Command> {
        let id = self.issue()?.id.clone();
        Some(Command::LeftIssue {
            id,
            data_ms: self.seen_data.get()?,
        })
    }

    /// Every leave stops the issue's reads, also one that saves no visit
    /// (review of #611: a quick Esc, or a ref the cache never held).
    fn on_leave(&self) -> Option<Command> {
        Some(Command::IssueLeft {
            target: self.target.clone(),
        })
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let c = Columns::of(cols);
        let built = self.rows(ctx, cols);
        // Across 160 columns the text keeps its place: in one column it
        // starts below the facts.
        if let Some(was) = self.drawn_cols.replace(Some(cols))
            && Columns::of(was).two() != c.two()
        {
            let scroll = self.scroll.get();
            self.scroll.set(if c.two() {
                let before = self.rows(ctx, was).lead;
                scroll.saturating_sub(before)
            } else if scroll > 0 {
                scroll + built.lead
            } else {
                0
            });
            // `rows` replaced the cache with the old layout's.
            self.built.replace(None);
        }
        let built = self.rows(ctx, cols);
        let pinned = built.over.len().min(usize::from(area.height));
        frame.render_widget(
            Paragraph::new(built.over.iter().take(pinned).cloned().collect::<Vec<_>>()),
            Rect {
                height: u16::try_from(pinned).unwrap_or(u16::MAX),
                ..area
            },
        );
        let body = Rect {
            y: area.y + u16::try_from(pinned).unwrap_or(0),
            height: area.height - u16::try_from(pinned).unwrap_or(0),
            ..area
        };
        let height = usize::from(body.height);
        self.height.set(height);
        let text_max = built.text.len().saturating_sub(height);
        let facts_max = built.facts.len().saturating_sub(height);
        let max = text_max.max(facts_max);
        self.max_scroll.set(max);
        self.scroll.set(self.scroll.get().min(max));
        let scroll = self.scroll.get();
        self.new_rows.replace(built.new_rows.clone());
        let text_area = if c.two() {
            let cells = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
            let facts: Vec<Line<'static>> = built
                .facts
                .iter()
                .skip(scroll.min(facts_max))
                .take(height)
                .cloned()
                .collect();
            frame.render_widget(
                Paragraph::new(facts),
                Rect {
                    width: cells(c.facts),
                    ..body
                },
            );
            let rule = Rect {
                x: body.x + cells(c.facts),
                width: 1,
                ..body
            };
            let line = Line::styled(ctx.theme.icons.border.vertical_left, ctx.theme.rule);
            frame.render_widget(Paragraph::new(vec![line; height]), rule);
            Rect {
                x: rule.x + 1,
                width: cells(c.text),
                ..body
            }
        } else {
            body
        };
        let visible = built.text.rows(scroll.min(text_max), height);
        frame.render_widget(Paragraph::new(visible), text_area);
        self.dwell_on(ctx.now_ms);
        // The issue's ref links to it (NEX-84).
        if let Some(i) = self.issue() {
            ctx.link(
                area,
                format!("{}#{}", clean(&i.record.repo.full_name), i.record.number),
                page_of(i),
            );
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(t) = &self.triage {
            t.set_now(ctx.now_ms);
            t.render_dialog(frame, ctx);
        }
        let Some(p) = &self.picker else {
            return;
        };
        let t = ctx.theme;
        let Some(fixes) = self.issue().and_then(|i| i.record.fixes.as_ref()) else {
            return;
        };
        let order = self.fix_order();
        let width = area.width.saturating_sub(4).min(72);
        let height = u16::try_from(order.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = super::popup::centred(area, width, height);
        let inner = usize::from(width.saturating_sub(2));
        let chosen = p.choice.of(order.len());
        if let Some(row) = chosen {
            ctx.select_row(inner_of(rect), row);
        }
        let lines: Vec<Line<'static>> = order
            .iter()
            .enumerate()
            .map(|(row, at)| {
                let pr = &fixes.prs[*at];
                let (g, style) = fix_glyph(FixState::of(pr), t);
                let title = pr.title.as_deref().map(clean).unwrap_or_default();
                let words = fit(
                    &format!(" #{} {title}", pr.number),
                    inner.saturating_sub(3),
                    t.icons.ellipsis,
                );
                let line = Line::from(vec![
                    Span::raw(" "),
                    Span::styled(g, style),
                    Span::raw(words),
                ]);
                if Some(row) == chosen {
                    super::popup::with_cursor(line, t).style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                "fix PRs",
                &[
                    ("j/k", "move"),
                    ("enter", "open"),
                    ("d", "diff"),
                    ("C", "checks"),
                    ("esc", "close"),
                ],
            )),
            rect,
        );
    }
}

/// A popup box's rows, inside its border.
fn inner_of(rect: Rect) -> Rect {
    Rect {
        x: rect.x + 1,
        y: rect.y + 1,
        width: rect.width.saturating_sub(2),
        height: rect.height.saturating_sub(2),
    }
}

/// One issue a PR closes, as `i` offers it (NEX-423: the PR view's
/// Fixes line, Landed's `closes` tag): what opens it, and its row's
/// words.
pub(crate) struct Closes {
    target: IssueTarget,
    row: Option<StoredIssue>,
    words: String,
}

impl Closes {
    /// An issue of `repo` number `number`, with its stored row when the
    /// cache holds it. `own`: the repo of the PR that closes it, where
    /// the ref is `#n` alone.
    pub(crate) fn new(repo: &str, number: u64, row: Option<StoredIssue>, own: &str) -> Self {
        let reference = if repo.eq_ignore_ascii_case(own) {
            format!("#{number}")
        } else {
            format!("{}#{number}", clean(repo))
        };
        let words = match &row {
            Some(r) => format!("{reference} {}", clean(&r.record.title)),
            None => reference,
        };
        let target = match &row {
            Some(r) => IssueTarget::Id(r.id.clone()),
            None => IssueTarget::Ref {
                host: None,
                full_name: repo.to_owned(),
                number,
            },
        };
        Self { target, row, words }
    }

    fn open(self) -> Action {
        Action::OpenIssue(Box::new(self.target), self.row.map(Box::new))
    }
}

/// The pick of one issue among those a PR closes (NEX-423).
pub(crate) struct IssuePicker {
    choice: super::popup::Choice,
    items: Vec<Closes>,
}

impl IssuePicker {
    /// `i`: the issue view of the one issue, or a picker of several.
    pub(crate) fn open(mut items: Vec<Closes>) -> Result<Action, Self> {
        match items.len() {
            0 => Ok(Action::Consumed),
            1 => Ok(items.remove(0).open()),
            _ => Err(Self {
                choice: super::popup::Choice::at(0),
                items,
            }),
        }
    }

    /// A key while it is open (it takes every key): `Some` when it closed,
    /// with what to do.
    pub(crate) fn key(&mut self, key: KeyEvent) -> Option<Action> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => Some(Action::Consumed),
            KeyCode::Enter => {
                let at = self.choice.of(self.items.len())?;
                Some(std::mem::take(&mut self.items).remove(at).open())
            }
            _ => {
                self.choice.key(&key, self.items.len());
                None
            }
        }
    }

    pub(crate) fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let width = area.width.saturating_sub(4).min(72);
        let height = u16::try_from(self.items.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = super::popup::centred(area, width, height);
        let inner = usize::from(width.saturating_sub(2));
        let chosen = self.choice.of(self.items.len());
        if let Some(row) = chosen {
            ctx.select_row(inner_of(rect), row);
        }
        let lines: Vec<Line<'static>> = self
            .items
            .iter()
            .enumerate()
            .map(|(row, c)| {
                let (g, style) = match &c.row {
                    Some(r) => standing_glyph(r.standing(), t),
                    None => (t.icons.unknown, t.muted),
                };
                let line = Line::from(vec![
                    Span::raw(" "),
                    Span::styled(g, style),
                    Span::raw(fit(
                        &format!(" {}", c.words),
                        inner.saturating_sub(3),
                        t.icons.ellipsis,
                    )),
                ]);
                if Some(row) == chosen {
                    super::popup::with_cursor(line, t).style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(
                "issues it closes",
                &[("j/k", "move"), ("enter", "open"), ("esc", "close")],
            )),
            rect,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each triage key of this view runs the Triage tab's entry with the
    /// same key and words.
    #[test]
    fn the_triage_keys_are_the_tabs() {
        assert_eq!(KEYS.len(), TRIAGE_FROM + TRIAGE.len());
        for (n, at) in TRIAGE.iter().enumerate() {
            let ours = &KEYS[TRIAGE_FROM + n];
            let tabs = &super::super::triage::KEYS[*at];
            assert_eq!((ours.keys, ours.label), (tabs.keys, tabs.label));
        }
    }
}
