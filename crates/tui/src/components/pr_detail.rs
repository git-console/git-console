//! One PR (NEX-11): what the list knows at once, the body when it loads.
//! Every value shows its age; unknown review or CI reads "unknown".

use crossterm::event::{KeyCode, KeyEvent};
use gic_core::cache::{
    ConversationComment, PrDetailView as Detail, PrSummary, ReviewRecord, ThreadRecord,
};
use gic_core::changes::{self, Change, PrRead};
use gic_core::checks::Outcome;
use gic_core::landed::{BranchUnreleased, PrLanding, Unreleased};
use gic_core::markdown::{BodiesCode, HiddenCode};
use gic_core::merge::{Blocker, Verdict};
use gic_core::review::{
    FileChangeKind, Opinions, Place, ReviewNow, SinceReview, WriteKind, WriteTarget,
};
use gic_core::seen::{News, Opened};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use gic_proto::{CiState, Mergeable, PrState, ReviewDecision};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::landed::{ci_label, placement_facts, release_words};
use super::popup::{Choice, Filter, Look, Memory, Step};
use super::status::{Fresh, NOT_KNOWN, ViewAge};
use super::text::{
    GLUE, clean, filled, fit, fit_middle, line_width, mark_lead, span_width, width, wrap_fact,
    wrap_line,
};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

/// The view's name; the app closes a PR's refresh when it leaves one.
pub const NAME: &str = "Pull request";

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
    // NEX-231: the diff's paging keys.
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
        label: "top/end",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
        group: Group::View,
        short: "sync",
    },
    // Review writes (NEX-37, gh-dash keys). Each asks before it sends.
    Entry {
        keys: &[Key::char('v')],
        hint: "v",
        label: "approve",
        priority: 2,
        group: Group::Act,
        short: "approve",
    },
    Entry {
        keys: &[Key::char('X')],
        hint: "X",
        label: "request changes",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "changes",
    },
    Entry {
        keys: &[Key::char('c')],
        hint: "c",
        label: "comment",
        priority: 4,
        group: Group::Act,
        short: "comment",
    },
    Entry {
        keys: &[Key::char('W')],
        hint: "W",
        label: "ready for review / draft",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "ready/draft",
    },
    Entry {
        keys: &[Key::char('R')],
        hint: "R",
        label: "request review",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "request review",
    },
    // NEX-161: `n`/`N` skip resolved threads, as GitLab's do;
    // Ctrl-n/Ctrl-p visit every thread.
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous open thread",
        priority: 5,
        group: Group::Navigate,
        short: "threads",
    },
    Entry {
        keys: &[Key::ctrl('n'), Key::ctrl('p')],
        hint: "ctrl-n/ctrl-p",
        label: "next/previous thread, resolved ones too",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "all threads",
    },
    Entry {
        keys: &[Key::char('t')],
        hint: "t",
        label: "thread outline",
        priority: 5,
        group: Group::View,
        short: "outline",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "diff, at the chosen thread's line",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "diff",
    },
    Entry {
        keys: &[Key::char('b')],
        hint: "b",
        label: "show all / folded",
        priority: 6,
        group: Group::View,
        short: "fold",
    },
    Entry {
        keys: &[Key::char('e')],
        hint: "e",
        label: "reply to the thread",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "reply",
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "resolve/unresolve the thread",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "resolve",
    },
    Entry {
        keys: &[Key::char('d')],
        hint: "d",
        label: "diff",
        priority: 2,
        group: Group::GoTo,
        short: "diff",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 6,
        group: Group::Act,
        short: "browser",
    },
    Entry {
        keys: &[Key::char('C')],
        hint: "C",
        // "log" in the palette finds it.
        label: "checks and logs",
        priority: 7,
        group: Group::GoTo,
        short: "checks",
    },
    // NEX-167: lowercase acts on the PR (NEX-158). Each asks first.
    Entry {
        keys: &[Key::char('m')],
        hint: "m",
        label: "merge, when ready",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "merge",
    },
    Entry {
        keys: &[Key::char('x')],
        hint: "x",
        label: "close / reopen",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "close / reopen",
    },
    crate::keys::XRAY,
    crate::keys::COPY,
    // NEX-387 (founder 2026-11-14): the PRs merged into the base since
    // the PR's merge base. The Base line names it.
    Entry {
        keys: &[Key::char('B')],
        hint: "B",
        label: "base moved: PRs merged since the merge base",
        priority: HELP_ONLY,
        group: Group::GoTo,
        short: "base moved",
    },
    // NEX-423: the issue the Fixes line names (a picker with several).
    // NEX-441: in go to (`.`) now; the key goes in the next release.
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "the issue it fixes (now .)",
        priority: HELP_ONLY,
        group: Group::GoTo,
        short: "issue",
    },
    // `d`, then `i` there, in one key. The head of SINCE YOUR REVIEW
    // names it, where a reader looks for it.
    Entry {
        keys: &[Key::char('D')],
        hint: "D",
        label: "diff since your review",
        priority: HELP_ONLY,
        group: Group::GoTo,
        short: "since review",
    },
];

/// The keys on my own PR once GitHub says it can merge: `m` takes the
/// place of `v`, which its author cannot use.
static MINE: [Entry; KEYS.len()] = {
    let mut keys = crate::keys::table(KEYS);
    keys[MERGE].label = "merge";
    keys[MERGE].priority = keys[APPROVE].priority;
    keys
};

const SCROLL: usize = 0;
const PAGE: usize = 1;
const ENDS: usize = 2;
const SYNC: usize = 3;
const APPROVE: usize = 4;
const CHANGES: usize = 5;
const COMMENT: usize = 6;
const DRAFT: usize = 7;
const REREQUEST: usize = 8;
const THREAD: usize = 9;
const ANY_THREAD: usize = 10;
const OUTLINE: usize = 11;
const GOTO: usize = 12;
const FULL: usize = 13;
const REPLY: usize = 14;
const RESOLVE: usize = 15;
const DIFF: usize = 16;
const BROWSE: usize = 17;
const CI: usize = 18;
const MERGE: usize = 19;
const CLOSE: usize = 20;
const TREE: usize = 21;
const BASE_MOVED: usize = 23;
const ISSUE: usize = 24;
const DIFF_SINCE: usize = 25;

/// Cells of a fact's label with its spaces (` Updated `, the longest):
/// every value starts in one column (NEX-294), as in the preview.
pub(super) const LABEL_W: usize = 9;

/// Cells of GitHub's reason for a queue removal at most (NEX-411).
const REASON_W: usize = 32;

/// A fact's label, faint, `LABEL_W` cells wide.
pub(super) fn label(name: &str, t: &crate::Theme) -> Span<'static> {
    Span::styled(format!(" {name:<w$} ", w = LABEL_W - 2), t.faint)
}

/// The Fixes line's words for one issue the PR closes (NEX-422): how it
/// stands, its ref, title, type, `+1` count and reporter, from the
/// stored issue; the ref alone, after `?`, when the cache does not hold
/// it.
fn fixed_issue(
    c: &gic_core::cache::ClosedIssue,
    pr_repo: &str,
    me: Option<&str>,
    t: &crate::Theme,
) -> Vec<Span<'static>> {
    use gic_core::issues::Standing;
    let reference = if c.repo.eq_ignore_ascii_case(pr_repo) {
        format!("#{}", c.number)
    } else {
        format!("{}#{}", clean(&c.repo), c.number)
    };
    let Some(issue) = &c.issue else {
        return vec![
            Span::styled(t.icons.unknown, t.muted),
            Span::raw(format!(" {reference} ")),
            Span::styled("(not in the cache)", t.muted),
        ];
    };
    let r = &issue.record;
    let (glyph, style) = match issue.standing() {
        Standing::Open => (t.icons.expected, t.body),
        Standing::Done => (t.icons.ok, t.good),
        Standing::NotPlanned => (t.icons.none, t.muted),
        Standing::Duplicate => (t.icons.duplicate, t.muted),
        Standing::Closed | Standing::NotKnown => (t.icons.unknown, t.muted),
    };
    let mut more = Vec::new();
    if let Some(Some(kind)) = &r.issue_type {
        more.push(clean(kind));
    }
    if let Some(n) = r.thumbs_up.filter(|n| *n > 0) {
        more.push(format!("{n} +1"));
    }
    let reporter = super::text::author(r.author_login.as_deref(), r.author_kind, me);
    more.push(format!("reported by {reporter}"));
    vec![
        Span::styled(glyph, style),
        Span::raw(format!(" {reference} {}", clean(&r.title))),
        Span::styled(format!(" · {}", more.join(" · ")), t.muted),
    ]
}

/// From this width the PR view has two columns (NEX-294, founder
/// 2026-11-03): facts, checks and reviews at the left; the description
/// and the threads at the right, at a reading width.
pub const TWO_COLUMNS_FROM: u16 = 160;
/// The text column's cells: 100 for the text and its lead space.
const TEXT_W: usize = 101;
/// The facts column's cells at most: on a wider screen the rest is a
/// right margin, so the text stays near the facts.
const FACTS_MAX: usize = 72;
/// Checks listed in two columns (founder, 2026-11-04); the rest are
/// counted.
const CHECK_ROWS: usize = 12;

/// The view's columns at a width: `facts` is 0 in one column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Columns {
    pub(super) facts: usize,
    pub(super) text: usize,
}

impl Columns {
    pub(super) fn of(cols: usize) -> Self {
        if cols < usize::from(TWO_COLUMNS_FROM) {
            return Self {
                facts: 0,
                text: cols,
            };
        }
        // One cell for the rule between them.
        Self {
            facts: FACTS_MAX.min(cols - 1 - TEXT_W),
            text: TEXT_W,
        }
    }

    /// The cells both columns take with the rule: what the title spans.
    pub(super) fn both(self) -> usize {
        self.facts + 1 + self.text
    }

    pub(super) fn two(self) -> bool {
        self.facts > 0
    }

    /// Where facts wrap: the facts column less a cell before the rule;
    /// in one column, the whole width.
    pub(super) fn fact_cols(self) -> usize {
        if self.two() {
            self.facts - 1
        } else {
            self.text
        }
    }
}

/// Areas the Areas line names; the rest are counted (NEX-173).
const AREAS_SHOWN: usize = 6;
/// Overlapping PRs the Shared line names (NEX-173).
const SHARED_SHOWN: usize = 4;

pub struct PrDetailView {
    pr: PrSummary,
    /// `None` until the body loads.
    body: Option<String>,
    /// Checks, reviews and threads as stored; `None` until fetched once.
    detail: Option<Detail>,
    /// The issues the PR closes, as stored (NEX-422): the Fixes line.
    /// `None`: not read yet.
    fixes: Option<std::sync::Arc<Vec<gic_core::cache::ClosedIssue>>>,
    /// The threads in the order the view lists them (open first), as
    /// indexes into `detail.threads`: sorted once per detail, not per frame
    /// (NEX-73).
    thread_order: Vec<usize>,
    /// Bumped whenever what the view shows changes, except the chosen
    /// thread and the time: the key of `head_cache`.
    generation: std::cell::Cell<u64>,
    head_cache: std::cell::RefCell<Option<HeadCache>>,
    /// Bumped when the threads change: the key of `thread_rows`.
    threads_generation: u64,
    /// Each thread's rows, in the order the view lists them: `n` builds
    /// only the old and the new chosen thread again (NEX-88). One slot per
    /// fold state (`b`), as the description has: else each `b` built every
    /// thread again, 6 ms at the limit.
    thread_rows: std::cell::RefCell<Vec<[Option<ThreadRows>; 2]>>,
    /// Each review's text under its row, hung at the facts' width
    /// (`review_text`). The texts do not change with the time: at the
    /// limit (100 texts of 64 KiB), finding their first lines and
    /// wrapping them each second took a third of a frame (NEX-151).
    review_texts: std::cell::RefCell<Option<(PartKey, Vec<Vec<Line<'static>>>)>>,
    /// Each conversation comment's wrapped rows, with the age they say:
    /// a new second builds again only a comment whose age text changed.
    /// Wrapping every comment whole (`b`) each second took half of a
    /// frame (NEX-151).
    comment_rows: std::cell::RefCell<Vec<Option<CommentRows>>>,
    /// The last detail fetch failed; the stored detail stays with its age.
    detail_error: Option<String>,
    /// The session found no such PR in the account's cache.
    missing: bool,
    scroll: std::cell::Cell<u16>,
    /// The width of the last draw: a change of layout keeps the place.
    drawn_cols: std::cell::Cell<Option<usize>>,
    /// Scroll to the chosen thread at the next draw.
    follow: std::cell::Cell<bool>,
    /// The chosen thread, in the order the view lists them.
    thread: usize,
    /// The user chose `thread` (`n`, `p`, the outline or a thread write):
    /// it then stays on its thread when the order changes (NEX-200).
    picked: bool,
    /// The host's node ID, once the PR is loaded: writes need it.
    node_id: Option<String>,
    /// The open PR's detail read runs now (NEX-157).
    reading: bool,
    /// The description and the detail on their way (NEX-255).
    wait: super::status::Wait,
    /// What changed since the viewer's latest review, when fetched.
    since_review: Option<SinceReview>,
    /// Where the PR landed, with CI and release (NEX-51).
    landing: Option<PrLanding>,
    /// The viewer's login: their own comments are not news to them.
    me: Option<String>,
    /// It is mine, and GitHub says it can merge: `m` is offered first.
    mergeable_mine: bool,
    /// The last scroll offset that still shows content, from the last draw.
    max_scroll: std::cell::Cell<u16>,
    /// Rows on screen at the last draw: a page.
    height: std::cell::Cell<u16>,
    /// The description wrapped for a width, folded (`[0]`) and whole
    /// (`[1]`): wrapping a long body on every frame costs more than the
    /// frame budget (NEX-55), and `b` goes back and forth. Cleared when
    /// the body changes.
    body_rows: std::cell::RefCell<[Option<(usize, u32, Rows)>; 2]>,
    /// The description as lines, parsed by the session (NEX-161).
    doc: Option<std::sync::Arc<gic_core::markdown::Doc>>,
    /// The comments' and reviews' code blocks with hidden characters,
    /// found by the session (NEX-243, `PrView::code`).
    code: std::sync::Arc<BodiesCode>,
    /// `b`: every fold open, the whole description, every comment whole.
    full: bool,
    /// `t`: the thread outline, a filter over the threads.
    outline: Option<Filter>,
    /// The thread the outline last had chosen, by node ID (NEX-246).
    outline_memory: Memory<String>,
    /// The open PRs on its base that change the same files (NEX-173).
    overlap: Option<gic_core::overlap::ForPr>,
    /// Why the last read of its file list failed (NEX-173).
    files_error: Option<String>,
    /// What landed on its base since its merge base (NEX-387).
    drift: Option<gic_core::drift::Drift>,
    /// Where it stands (NEX-438), of the same read as the rest.
    standing: Option<gic_core::standing::Standing>,
    /// What was checked on its head (#672), of the same read as the rest.
    checked: Option<gic_core::checked::Checked>,
    /// How long CI on main usually takes (#669), of the same read: filled
    /// only at the `main_ci` stage.
    main_ci_time: Option<gic_core::main_ci_time::Expected>,
    /// How long the repo's merged PRs waited for a first review (#891),
    /// as the PR's read filled it.
    review_wait: Option<gic_core::review_wait::Wait>,
    /// The local time zone (ADR 0020): a clock time is said in it.
    tz: jiff::tz::TimeZone,
    /// `B`: the list of PRs since the merge base, when open.
    drift_list: Option<super::drift::List>,
    /// `i` with several issues on the Fixes line (NEX-423).
    issue_picker: Option<super::issue::IssuePicker>,
    /// What a key says in the header: `i`'s move (NEX-441).
    note: Option<super::status::Message>,
    /// The PR the list last had chosen, by number (keep-position rule).
    drift_memory: Memory<u64>,
    /// The user's last visit before this one (NEX-315): `None` until the
    /// session says, `Some(None)` for a first visit. What came after it
    /// is marked new; the mark stays for the whole visit. A view that
    /// comes back after a leave waits for the visit again (NEX-354).
    opened: Option<Option<Opened>>,
    /// What is new since `opened`, counted when the detail or the visit
    /// comes, not per frame.
    news: News,
    /// The `LeftPr` commands the app had sent when this view opened
    /// (NEX-315): a `PrOpened` that counts fewer answers an older open.
    left_before: u64,
    /// What the detail shows is GitHub's as of this time
    /// (`seen::data_of`), worked out when it comes, not per frame.
    detail_data: Option<i64>,
    /// The detail and the head on screen, and since when (`Dwell`).
    dwell: std::cell::RefCell<Option<Dwell>>,
    /// The newest detail seen and the head seen with it (NEX-315): saved
    /// as the visit when the view leaves (`saves`).
    seen_data: std::cell::Cell<Option<i64>>,
    seen_head: std::cell::RefCell<Option<String>>,
    /// The facts a read changed while the view is open, and when each
    /// tint started (NEX-409): by the fact, never by its row. The first
    /// read of the view is no change (`loaded`).
    tints: std::collections::HashMap<changes::Fact, (Change, std::cell::Cell<Option<i64>>)>,
    /// The last known conflict answer for the PR's head (NEX-412).
    merges: changes::Merges,
    loaded: bool,
    /// The time of the last draw: what a read changed is judged then.
    now_ms: std::cell::Cell<i64>,
}

/// What the PR view draws and since when (NEX-315): it counts as seen
/// after `SEEN_AFTER_MS` on screen, as the diff's lines do, so a quick
/// Enter and Esc sees nothing.
struct Dwell {
    /// `seen::data_of` the detail drawn.
    data: i64,
    /// The head on the PR's line.
    head: Option<String>,
    since_ms: i64,
    /// Counted as seen.
    done: bool,
}

impl PrDetailView {
    /// What the view shows changed: the cached rows are old.
    fn changed(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }

    /// Tint the facts that changed from `old` to what the view shows now
    /// (NEX-409, `changes::pr`). A new change of a fact starts its tint
    /// again.
    fn note_changes(&mut self, old: PrRead<'_>) {
        let new = PrRead {
            pr: &self.pr,
            detail: self.detail.as_ref(),
            landing: self.landing.as_ref(),
        };
        let changed = changes::pr(old, new, self.now_ms.get(), &mut self.merges);
        for (fact, change) in changed {
            self.tints
                .insert(fact, (change, std::cell::Cell::new(None)));
        }
    }

    /// A read brought `fact` while the view is open (NEX-409): a review
    /// or a comment says `new` for the rest of the visit, as one since
    /// the last visit does.
    fn came(&self, fact: &changes::Fact) -> bool {
        self.tints.contains_key(fact)
    }

    /// Tints start at the first frame after their read (NEX-409).
    fn start_tints(&self, now_ms: i64) {
        for (_, since) in self.tints.values() {
            if since.get().is_none() {
                since.set(Some(now_ms));
            }
        }
    }

    /// The next step of any tint that runs: the cached rows hold the
    /// tints of one step.
    fn tint_step(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .min()
    }

    /// `rows` of `fact` with its change tint now (NEX-409), each filled
    /// to `cols` cells, so the tint covers the row as the list's does.
    /// Where the theme shows no colour, a mark in the first cell of the
    /// fact says so, for the rest of the visit (founder, 2026-12-10).
    fn tinted(
        &self,
        fact: &changes::Fact,
        rows: Vec<Line<'static>>,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some((change, since)) = self.tints.get(fact) else {
            return rows;
        };
        let mut rows = rows;
        if t.marks_changes()
            && let Some(first) = rows.first_mut()
        {
            mark_lead(first, Span::styled(t.icons.mark, t.new));
        }
        let colour = since
            .get()
            .and_then(|since| crate::fx::tint(*change, since, ctx.now_ms, None, t).colour);
        let Some(colour) = colour else {
            return rows;
        };
        rows.into_iter()
            .map(|row| {
                let row = filled(row, cols);
                let style = row.style.bg(colour);
                row.style(style)
            })
            .collect()
    }
}

type Rows = std::rc::Rc<Vec<Line<'static>>>;

/// What the cached rows above and below the threads were built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeadKey {
    cols: usize,
    /// `Theme::stamp` of the styles the rows took.
    stamp: u32,
    generation: u64,
    second: i64,
    /// The wait label's step: it can change within a second.
    wait: i64,
    /// Nothing can be read: the waits say so (#774).
    blocked: bool,
    /// The next step of a change tint (NEX-409): each step builds again.
    tint: Option<i64>,
}

/// The cached rows (`build_head`), wrapped at their column's width.
#[derive(Clone)]
struct Built {
    /// The title and the PR's line; in two columns, a blank row too.
    title: Rows,
    facts: Rows,
    /// After the facts: the rule in one column, a blank row in two.
    gap: Rows,
    /// The description's head.
    head: Rows,
    /// SINCE YOUR REVIEW.
    since: Rows,
    /// Checks, the landing and reviews.
    detail: Rows,
    /// The threads' head.
    threads: Rows,
    /// Below the threads.
    tail: Rows,
}

type HeadCache = (HeadKey, Built);

/// One thread's wrapped rows, and what they were built for.
struct ThreadRows {
    cols: usize,
    /// `Theme::stamp` of the styles the rows took.
    stamp: u32,
    chosen: bool,
    generation: u64,
    /// The rows say how old each comment is: true from `built_ms` until
    /// `until_ms`.
    built_ms: i64,
    until_ms: i64,
    rows: Rows,
}

/// What a cached review text or conversation comment was built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PartKey {
    cols: usize,
    /// `Theme::stamp` of the styles the rows took.
    stamp: u32,
    generation: u64,
}

/// One conversation comment's rows, wrapped.
struct CommentRows {
    key: PartKey,
    /// The comment's age, as `head` says it: "2m ago".
    when: String,
    /// `comment_head`: built again when the age text changes.
    head: Vec<Line<'static>>,
    /// `comment_rest`.
    rest: Vec<Line<'static>>,
}

/// Where a part of the view is drawn (NEX-294).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Col {
    /// Over both columns, not scrolled.
    Over,
    Facts,
    /// The text column; in one column, everything.
    Text,
}

/// What the view draws, in parts: cached parts are shared, never copied.
/// Both layouts hold the same parts in the same order, so a part's index
/// names one place in either (`same_place`).
struct Shown {
    parts: Vec<(Col, Rows)>,
    /// The chosen thread's first row in the text column.
    thread_row: Option<usize>,
}

impl Shown {
    fn in_col(&self, col: Col) -> impl Iterator<Item = &Rows> {
        self.parts
            .iter()
            .filter(move |(c, _)| *c == col)
            .map(|(_, rows)| rows)
    }

    fn len(&self, col: Col) -> usize {
        self.in_col(col).map(|p| p.len()).sum()
    }

    fn rows(&self, col: Col) -> impl Iterator<Item = &Line<'static>> {
        self.in_col(col).flat_map(|p| p.iter())
    }

    /// The part that holds row `row` of `col`, and the row in that part.
    fn place(&self, col: Col, row: usize) -> Option<(usize, usize)> {
        let mut at = 0;
        for (i, (c, rows)) in self.parts.iter().enumerate() {
            if *c != col {
                continue;
            }
            if row < at + rows.len() {
                return Some((i, row - at));
            }
            at += rows.len();
        }
        None
    }

    /// The first row of part `part` in its column.
    fn start(&self, part: usize) -> usize {
        let col = self.parts[part].0;
        self.parts[..part]
            .iter()
            .filter(|(c, _)| *c == col)
            .map(|(_, rows)| rows.len())
            .sum()
    }
}

/// Row `scroll` of `from` as a row of `to`, the same view in the other
/// layout (NEX-294), on `height` rows. The two have different rows above
/// the text, so the row's part and its place in that part carry over.
/// `to` can wrap the part to another row count: the place scales with it.
/// In two columns the text column leads, until it stops at its end.
fn same_place(from: &Shown, to: &Shown, scroll: usize, height: usize) -> usize {
    // The top stays the top: it shows the facts in both layouts.
    if scroll == 0 {
        return 0;
    }
    let body = |s: &Shown| height.saturating_sub(s.len(Col::Over));
    let ended = scroll > from.len(Col::Text).saturating_sub(body(from));
    let col = if ended && from.len(Col::Facts) > 0 {
        Col::Facts
    } else {
        Col::Text
    };
    let Some((part, offset)) = from.place(col, scroll) else {
        return 0;
    };
    let (was, now) = (from.parts[part].1.len(), to.parts[part].1.len());
    let offset = offset * now / was.max(1);
    match to.parts[part].0 {
        Col::Over => 0,
        // The facts column is all on screen: only the text can move, to
        // what comes after this part.
        Col::Facts if to.len(Col::Facts) <= body(to) => to.parts[part..]
            .iter()
            .position(|(c, _)| *c == Col::Text)
            .map_or(0, |next| to.start(part + next)),
        _ => to.start(part) + offset,
    }
}

pub(super) fn wrap_all(lines: &[Line<'_>], cols: usize) -> Vec<Line<'static>> {
    lines.iter().flat_map(|l| wrap_line(l, cols)).collect()
}

/// Open threads first, then resolved ones; the host's order otherwise.
fn thread_order(detail: Option<&Detail>) -> Vec<usize> {
    let Some(d) = detail else {
        return Vec::new();
    };
    let mut order: Vec<usize> = (0..d.threads.len()).collect();
    order.sort_by_key(|i| d.threads[*i].is_resolved);
    order
}

impl PrDetailView {
    pub fn new(pr: PrSummary) -> Self {
        Self {
            pr,
            body: None,
            detail: None,
            fixes: None,
            thread_order: Vec::new(),
            generation: std::cell::Cell::new(0),
            head_cache: std::cell::RefCell::new(None),
            threads_generation: 0,
            thread_rows: std::cell::RefCell::new(Vec::new()),
            review_texts: std::cell::RefCell::new(None),
            comment_rows: std::cell::RefCell::new(Vec::new()),
            detail_error: None,
            missing: false,
            scroll: std::cell::Cell::new(0),
            drawn_cols: std::cell::Cell::new(None),
            follow: std::cell::Cell::new(false),
            thread: 0,
            picked: false,
            node_id: None,
            reading: false,
            wait: super::status::Wait::default(),
            since_review: None,
            landing: None,
            me: None,
            mergeable_mine: false,
            max_scroll: std::cell::Cell::new(u16::MAX),
            height: std::cell::Cell::new(20),
            body_rows: std::cell::RefCell::new([None, None]),
            doc: None,
            code: std::sync::Arc::default(),
            full: false,
            outline: None,
            outline_memory: Memory::default(),
            overlap: None,
            drift: None,
            standing: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
            tz: jiff::tz::TimeZone::UTC,
            drift_list: None,
            issue_picker: None,
            note: None,
            drift_memory: Memory::default(),
            files_error: None,
            opened: None,
            news: News::default(),
            left_before: 0,
            detail_data: None,
            dwell: std::cell::RefCell::new(None),
            seen_data: std::cell::Cell::new(None),
            seen_head: std::cell::RefCell::new(None),
            tints: std::collections::HashMap::new(),
            merges: changes::Merges::default(),
            loaded: false,
            now_ms: std::cell::Cell::new(0),
        }
    }
}

/// The PR's state in words: `open, draft`.
fn state_words(p: &PrSummary) -> &'static str {
    match (p.state, p.is_draft) {
        (PrState::Open, true) => "open, draft",
        (PrState::Open, false) => "open",
        (PrState::Closed, _) => "closed",
        (PrState::Merged, _) => "merged",
    }
}

pub(crate) fn ci_word(ci: Option<CiState>) -> &'static str {
    match ci {
        None => "no checks",
        Some(CiState::Success) => "passing",
        Some(CiState::Failure) => "failing",
        // One set of CI words in every view (founder, 2026-11-02).
        Some(CiState::Error) => "failing",
        // GitHub's pending rollup holds checks that run and checks that
        // wait (#876): `row_ci_word` says which where a run's own status
        // does.
        Some(CiState::Pending) => "pending",
        Some(CiState::Expected) => "expected",
    }
}

/// A PR row's CI in words (#876): `ci_word`, but `running` or `waiting`
/// for a pending rollup where the head's stored checks say so
/// (`PrDetailsView::runs`).
pub(crate) fn row_ci_word(
    ci: Option<CiState>,
    runs: Option<gic_core::checks::Runs>,
) -> &'static str {
    match (ci, runs) {
        (Some(CiState::Pending), Some(r)) => r.word(),
        (ci, _) => ci_word(ci),
    }
}

/// Whether it can merge, in words. Core's words also feed JSON, which
/// is additive-only; here a value gic does not know says why in
/// brackets, as the other facts (NEX-285).
pub(crate) fn merge_words(verdict: &Verdict, blockers: &[gic_core::merge::Blocker]) -> String {
    match verdict {
        Verdict::Unknown => "not known (GitHub is still computing it)".into(),
        Verdict::NotRead => "not known (not read for this head yet)".into(),
        _ => gic_core::merge::words(verdict, blockers),
    }
}

pub(crate) fn review_word(r: ReviewDecision) -> &'static str {
    match r {
        ReviewDecision::Approved => "approved",
        ReviewDecision::ChangesRequested => "changes requested",
        ReviewDecision::ReviewRequired => "review required",
    }
}

/// A reviewer, as a line of text names them.
fn reviewer(r: &ReviewRecord, me: Option<&str>) -> String {
    super::text::author(r.author_login.as_deref(), r.author_kind, me)
}

/// Glyphs for one group of opinions at most; the rest as `+N`.
const SPLIT_GLYPHS: u64 = 8;

/// The opinions under the Review line (NEX-263, founder 2026-11-01):
/// each reviewer's latest approval (`✓`) or change request (`✗`),
/// people and bots apart, then the counts in words (`by_kind`) for
/// screen readers and no colour. `None` when no one gave one, or when
/// the kinds are not known: a guess would split them wrong.
fn split_line(o: Option<Opinions>, t: &crate::Theme) -> Option<Line<'static>> {
    let o = o?;
    let b = o.bots?;
    if o.approved + o.changes_requested == 0 {
        return None;
    }
    let group = |spans: &mut Vec<Span<'static>>, name: &str, approved: u64, changes: u64| {
        spans.push(Span::styled(format!("  {name} "), t.muted));
        let mut left = SPLIT_GLYPHS;
        for (n, glyph, style) in [
            (approved, t.icons.ok, t.good),
            (changes, t.icons.bad, t.alert),
        ] {
            let shown = n.min(left);
            left -= shown;
            if shown > 0 {
                let glyphs = vec![glyph; usize::try_from(shown).unwrap_or(0)].join(" ");
                spans.push(Span::styled(format!("{glyphs} "), style));
            }
        }
        let more = (approved + changes).saturating_sub(SPLIT_GLYPHS);
        if more > 0 {
            spans.push(Span::styled(format!("+{more} "), t.muted));
        }
    };
    let people = (
        o.approved.saturating_sub(b.approved),
        o.changes_requested.saturating_sub(b.changes_requested),
    );
    // Under the decision's glyph, after the Review label.
    let mut spans = vec![Span::raw(" ".repeat(LABEL_W - 2))];
    if people.0 + people.1 > 0 {
        group(&mut spans, "people", people.0, people.1);
    }
    if b.approved + b.changes_requested > 0 {
        group(&mut spans, "bots", b.approved, b.changes_requested);
    }
    let words = by_kind(Some(o));
    if !words.is_empty() {
        spans.push(Span::styled(words.trim_start().to_owned(), t.muted));
    }
    Some(Line::from(spans))
}

/// Approvals and change requests by people and by bots (NEX-237), when
/// a bot gave one: GitHub's decision can rest on a bot's approval alone
/// (kyverno/kyverno#18298). Empty when no bot did, or when the kinds are
/// not known.
pub(crate) fn by_kind(o: Option<Opinions>) -> String {
    let Some((o, b)) = o.and_then(|o| Some((o, o.bots?))) else {
        return String::new();
    };
    if b.approved == 0 && b.changes_requested == 0 {
        return String::new();
    }
    let people = |n: u64| match n {
        1 => "1 person".to_owned(),
        n => format!("{n} people"),
    };
    let mut out = String::new();
    for (what, all, bots) in [
        ("approvals", o.approved, b.approved),
        ("change requests", o.changes_requested, b.changes_requested),
    ] {
        if all > 0 {
            out.push_str(&format!(
                " · {what}: {}, {}",
                people(all.saturating_sub(bots)),
                count(bots as usize, "bot")
            ));
        }
    }
    out
}

/// What reviewers said when GitHub gives no decision (NEX-151): names
/// from the detail when it counts the same, else counts.
pub(crate) fn no_decision(
    pr: &PrSummary,
    detail: Option<&Detail>,
    o: Opinions,
    me: Option<&str>,
) -> String {
    let rules = detail
        .and_then(|d| d.merge.as_ref())
        .and_then(|m| m.rules.as_ref());
    let not_required = pr.state == PrState::Open
        && rules.is_some_and(|r| r.complete && r.required_approvals.is_none());
    // Names from the detail when it counts the same; else the count.
    let by = |state: &str, n: u64| {
        let names: Vec<String> = detail
            .and_then(|d| d.opinions.as_ref())
            .map(|o| {
                o.reviews
                    .iter()
                    .filter(|r| r.state == state)
                    .map(|r| reviewer(r, me))
                    .collect()
            })
            .unwrap_or_default();
        if names.len() as u64 == n {
            names.join(", ")
        } else {
            count(n as usize, "reviewer")
        }
    };
    let mut said = Vec::new();
    if o.changes_requested > 0 {
        said.push(format!(
            "changes requested by {}",
            by("CHANGES_REQUESTED", o.changes_requested)
        ));
    }
    if o.approved > 0 {
        said.push(format!("approved by {}", by("APPROVED", o.approved)));
    }
    match (said.is_empty(), not_required) {
        (true, true) => "no review required".into(),
        (true, false) => "no decision from GitHub".into(),
        (false, true) => format!("{} (not required)", said.join(", ")),
        (false, false) => format!("{}; GitHub gives no decision", said.join(", ")),
    }
}

impl PrDetailView {
    /// The viewer's login, from the account label `login@host`.
    pub fn with_viewer(mut self, account: Option<&str>) -> Self {
        self.me = account.and_then(|a| a.split('@').next()).map(str::to_owned);
        self.changed();
        self
    }

    /// The local time zone, for the clock time of main CI (#669). The app
    /// loads it before the first frame (ADR 0020).
    pub fn with_zone(mut self, tz: jiff::tz::TimeZone) -> Self {
        self.tz = tz;
        self.changed();
        self
    }

    /// The `LeftPr` commands the app sent before this view opened
    /// (NEX-315, `App::left_sent`).
    pub fn after_left(mut self, sent: u64) -> Self {
        self.left_before = sent;
        self
    }

    /// The last visit before this one (NEX-315), once the session said.
    fn visit(&self) -> Option<&Opened> {
        self.opened.as_ref().and_then(Option::as_ref)
    }

    /// Something GitHub dates `at_ms`, by `by`, is new since the last
    /// visit (NEX-315, `Opened::is_new`). A first visit marks nothing.
    fn is_new(&self, at_ms: Option<i64>, by: Option<&str>) -> bool {
        self.visit()
            .is_some_and(|v| v.is_new(at_ms, by, self.me.as_deref()))
    }

    /// The detail and the head on screen now, at `now_ms` (NEX-315):
    /// once they stayed `SEEN_AFTER_MS`, the user saw what GitHub had
    /// then (`seen::data_of`), and the head on the PR's line.
    fn dwell_on(&self, now_ms: i64) {
        let Some(data) = self.detail_data else {
            return;
        };
        let head = self.pr.details.as_ref().and_then(|d| d.head_sha.as_deref());
        let mut dwell = self.dwell.borrow_mut();
        if !dwell
            .as_ref()
            .is_some_and(|d| d.data == data && d.head.as_deref() == head)
        {
            *dwell = Some(Dwell {
                data,
                head: head.map(str::to_owned),
                since_ms: now_ms,
                done: false,
            });
        }
        if let Some(d) = dwell.as_mut()
            && !d.done
            && now_ms - d.since_ms >= super::diff::SEEN_AFTER_MS
        {
            d.done = true;
            if self.seen_data.get().is_none_or(|at| at < d.data) {
                self.seen_data.set(Some(d.data));
            }
            if d.head.is_some() {
                self.seen_head.replace(d.head.clone());
            }
        }
    }

    /// Count what is new again: the detail or the visit changed.
    fn count_news(&mut self) {
        self.news = match (self.visit(), &self.detail) {
            (Some(v), Some(d)) => gic_core::seen::news(v, d, self.me.as_deref()),
            _ => News::default(),
        };
    }

    /// The `Looked` fact (NEX-315): what is new since the last visit, in
    /// Activity's words. Nothing on a first visit.
    fn looked_line(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let v = self.visit()?;
        let when = ago(ctx.now_ms, v.at_ms);
        let head = v.head_changed(self.pr.details.as_ref().and_then(|d| d.head_sha.as_deref()));
        let n = self.news.count;
        let (words, style) = match (self.detail.is_some(), n, head) {
            (false, ..) => (
                format!("you looked {when} · what is new is not known yet"),
                t.muted,
            ),
            // Review of #468: a cut list may hide new replies: never
            // "nothing new" then.
            (true, 0, false) if self.news.more => (
                format!("none shown new since you looked {when} · a cut list may hide new ones"),
                t.warn,
            ),
            (true, 0, false) => (format!("nothing new since you looked {when}"), t.muted),
            (true, 0, true) => (
                format!(
                    "the head changed since you looked {when}{}",
                    if self.news.more {
                        " · a cut list may hide more"
                    } else {
                        ""
                    }
                ),
                t.new,
            ),
            (true, n, head) => (
                format!(
                    "{n}{} new since you looked {when}{}",
                    if self.news.more { "+" } else { "" },
                    if head { " · the head changed" } else { "" }
                ),
                t.new,
            ),
        };
        Some(Line::from(vec![
            label("Looked", t),
            Span::styled(words, style),
        ]))
    }

    /// The description as rows at `cols` (NEX-161): folded, its first
    /// `FOLD_ROWS` rows with closed folds, then how much more there is;
    /// with `b`, all of it. Cached per width and fold state.
    fn body_rows(&self, ctx: &Ctx<'_>, cols: usize) -> Rows {
        let t = ctx.theme;
        let Some(doc) = self.doc.as_deref().filter(|d| !d.lines.is_empty()) else {
            return std::rc::Rc::new(Vec::new());
        };
        let slot = usize::from(self.full);
        if let Some((w, stamp, rows)) = &self.body_rows.borrow()[slot]
            && *w == cols
            && *stamp == t.stamp()
        {
            return rows.clone();
        }
        let max = (!self.full).then_some(FOLD_ROWS);
        let shown = super::doc::rows(doc, cols, self.full, max, t);
        let mut rows = shown.rows;
        let hidden = doc.has_folds();
        if shown.left > 0 || (!self.full && hidden) {
            let more = match shown.left {
                0 => String::new(),
                1 => "+1 line · ".to_owned(),
                n => format!("+{n} lines · "),
            };
            rows.push(Line::styled(
                format!(" {} {more}b shows all", t.icons.ellipsis),
                t.muted,
            ));
        }
        rows.push(Line::raw(""));
        let rows = std::rc::Rc::new(rows);
        self.body_rows.borrow_mut()[slot] = Some((cols, t.stamp(), rows.clone()));
        rows
    }

    /// The head moved since my review, and the commit I reviewed can be
    /// compared with it.
    fn diff_since(&self) -> bool {
        (self.pr.details.as_ref()).is_some_and(|d| d.changed_since_my_review())
            && (self.since_review.as_ref()).is_none_or(|s| s.reviewed_found)
    }

    /// Since the viewer's latest review (NEX-38): new commits or force
    /// pushes, the files that differ, and what others wrote. Nothing when
    /// the viewer never reviewed or gic does not know.
    fn since_lines(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(Some(mine)) = self.pr.details.as_ref().map(|d| &d.my_review) else {
            return Vec::new();
        };
        let Some(mine) = mine.as_ref() else {
            return Vec::new();
        };
        let short: String = mine.commit_oid.chars().take(7).collect();
        // A section head in muted capitals, as the others (NEX-259).
        let mut out = vec![Line::from(vec![
            Span::styled(" SINCE YOUR REVIEW ", t.head()),
            Span::styled(
                format!("({}, on {short})", ago(ctx.now_ms, mine.submitted_at_ms)),
                t.muted,
            ),
        ])];
        if self.diff_since() {
            out[0].spans.extend([
                Span::styled(" · ", t.faint),
                Span::styled("D", t.key),
                Span::styled(" its diff", t.muted),
            ]);
        }
        let changed = self
            .pr
            .details
            .as_ref()
            .is_some_and(|d| d.changed_since_my_review());
        match (&self.since_review, changed) {
            (_, false) => out.push(Line::raw("   no new commits")),
            (None, true) => out.push(Line::styled(
                format!("   new commits · loading what changed{}", t.icons.ellipsis),
                t.muted,
            )),
            (Some(s), true) => {
                match &s.new_commits {
                    Some(commits) => {
                        out.push(Line::raw(format!(
                            "   {}",
                            count(commits.len(), "new commit")
                        )));
                        // NEX-315: the commits after the head seen at the
                        // last visit, when gic can place it among them.
                        let oids: Vec<&str> = commits.iter().map(|c| c.oid.as_str()).collect();
                        let first_new = self
                            .visit()
                            .and_then(|v| v.first_new_commit(&mine.commit_oid, &oids))
                            .unwrap_or(commits.len());
                        for (i, c) in commits.iter().enumerate().rev().take(COMMIT_LINES) {
                            let oid: String = c.oid.chars().take(7).collect();
                            let mut line = Line::raw(format!("     {oid} {}", clean(&c.headline)));
                            line.spans.extend(new_mark(i >= first_new, t));
                            out.push(line);
                        }
                        if commits.len() > COMMIT_LINES {
                            out.push(Line::styled(
                                format!("     and {} older", commits.len() - COMMIT_LINES),
                                t.muted,
                            ));
                        }
                    }
                    None if s.force_pushes > 0 => {}
                    None => out.push(Line::raw(
                        "   the reviewed commit is not among the PR's last 100 commits",
                    )),
                }
                if s.force_pushes > 0 {
                    out.push(Line::styled(
                        format!(
                            "   force-pushed {} since{}",
                            count(s.force_pushes as usize, "time"),
                            if s.new_commits.is_none() {
                                " · new commits not counted"
                            } else {
                                ""
                            }
                        ),
                        // A force push is a fact worth a look (NEX-231).
                        t.notable,
                    ));
                }
                if !s.reviewed_found {
                    out.push(Line::styled(
                        "   GitHub no longer has the reviewed commit: files cannot be compared",
                        t.warn,
                    ));
                } else {
                    let more = if s.files_complete { "" } else { " (list cut)" };
                    let differ = |n: usize| if n == 1 { "differs" } else { "differ" };
                    let all = s.files.len();
                    // The diff shows the PR's own files: the count of all
                    // alone read as another answer.
                    let others = s.files.iter().filter(|f| f.in_pr == Some(false)).count();
                    let words = match all - others {
                        _ if others == 0 => format!("{} {}", count(all, "file"), differ(all)),
                        0 => format!(
                            "{} {}, none in the PR's diff",
                            count(all, "file"),
                            differ(all)
                        ),
                        own => format!(
                            "{} {} · {others} more not in the PR's diff",
                            count(own, "file"),
                            differ(own)
                        ),
                    };
                    out.push(Line::raw(format!("   {words}{more}")));
                    for f in s.files.iter().take(FILE_LINES) {
                        let kind = match f.kind {
                            FileChangeKind::Added => "A",
                            FileChangeKind::Modified => "M",
                            FileChangeKind::Removed => "D",
                        };
                        let slash = if f.dir { "/" } else { "" };
                        let mut line = Line::raw(format!("     {kind} {}{slash}", clean(&f.path)));
                        // The base branch brought it in, or the PR reverted it.
                        if f.in_pr == Some(false) {
                            line.push_span(Span::styled("  not in the PR's diff", t.muted));
                        }
                        out.push(line);
                    }
                    if s.files.len() > FILE_LINES {
                        out.push(Line::styled(
                            format!("     and {} more", s.files.len() - FILE_LINES),
                            t.muted,
                        ));
                    }
                }
            }
        }
        if let Some(d) = &self.detail {
            let (threads, replies) = gic_core::review::activity_since(
                &d.threads,
                mine.submitted_at_ms,
                self.me.as_deref(),
            );
            out.push(Line::raw(if threads + replies == 0 {
                "   no new threads or replies".to_owned()
            } else {
                format!(
                    "   {} · {}",
                    count(threads, "new thread"),
                    count(replies, "new reply")
                )
            }));
        }
        out
    }

    /// Threads in the order the view lists them: open ones first.
    /// One page: the rows on screen less one, so a row of the last page
    /// stays in sight (NEX-231).
    fn page(&self) -> u16 {
        self.height.get().saturating_sub(1).max(1)
    }

    fn threads(&self) -> Vec<&ThreadRecord> {
        let Some(d) = &self.detail else {
            return Vec::new();
        };
        self.thread_order.iter().map(|i| &d.threads[*i]).collect()
    }

    fn prepare(&mut self, kind: WriteKind) -> Action {
        let thread = if kind.on_thread() {
            match self.threads().get(self.thread) {
                Some(th) => {
                    // The write is on this thread: it stays chosen.
                    let id = th.node_id.clone();
                    self.picked = true;
                    Some(id)
                }
                None => return Action::None,
            }
        } else {
            None
        };
        let seen = self.pr.details.as_ref().and_then(|d| d.head_sha.clone());
        prepare(&self.pr, self.node_id.as_deref(), kind, thread, None, seen)
    }

    /// Where a merged PR went (NEX-51): the branch, when, as which
    /// commit, the CI on that commit and the first release that holds it,
    /// as GitHub words a merge ("merged commit … into trunk"). Without a
    /// landing in the store, it says why.
    fn landed_line(&self, l: &PrLanding, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let mut spans = vec![label("Landed", t)];
        let Some(tip) = l.commits.first() else {
            let merge = self.detail.as_ref().and_then(|d| d.merge_oid.clone());
            let base = self.pr.details.as_ref().and_then(|d| d.base_ref.clone());
            let merged = match merge {
                Some(Some(oid)) => format!("merged as {} · ", short(&oid)),
                Some(None) => "GitHub gives no merge commit · ".into(),
                None => String::new(),
            };
            let why = match (&base, &l.branch) {
                (Some(b), Some(main)) if b != main => {
                    format!("merged into {}, not {}", clean(b), clean(main))
                }
                _ if !l.synced => "not read yet: its repo's default branch is not synced".into(),
                _ => "not in :landed, which holds 30 days of your repos".into(),
            };
            spans.push(Span::styled(format!("{merged}{why}"), t.muted));
            return Line::from(spans);
        };
        let more = match l.commits.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        let branch = l
            .branch
            .as_deref()
            .map_or("the default branch".into(), clean);
        spans.push(Span::raw(format!(
            "into {branch} {} as {}{more} · CI ",
            ago(ctx.now_ms, tip.landed_at_ms),
            short(&tip.oid)
        )));
        let (ci, ci_style) = ci_label(tip.ci_at(ctx.now_ms), t);
        spans.push(Span::styled(ci, ci_style));
        if !tip.failed.is_empty() {
            let names: Vec<String> = tip.failed.iter().map(|n| clean(n)).collect();
            spans.push(Span::styled(format!(" ({})", names.join(", ")), t.alert));
        }
        // A rebase merge lands several commits; a revert can undo any.
        let reverted = l
            .commits
            .iter()
            .find_map(|c| super::landed::revert_words("reverted by", &c.reverted_by));
        // Its place, and the revert: a fact worth a look, not a doubt
        // (NEX-231), in its own tone (#662).
        let placement = tip.placement();
        let (_, style) = release_words(&placement, t);
        let by = reverted.clone();
        for fact in placement_facts(&placement, reverted, &t.icons, |p| release_words(p, t).0) {
            let style = match &by {
                Some(by) if fact.ends_with(by.as_str()) => t.notable,
                _ => style,
            };
            spans.push(Span::raw(" · "));
            spans.push(Span::styled(fact, style));
        }
        Line::from(spans)
    }

    /// The rows above the description, wrapped, and the chosen thread's
    /// first row. At the limit (then 100 threads of 50 comments) building them
    /// each frame cost most of the frame (NEX-73), so each part is built
    /// again only when what it shows changes. Above and below the
    /// threads: the width, an update, or the second (for "2m ago"). Each
    /// thread: the width, new threads, whether it is the chosen one, or
    /// one of its ages (NEX-88).
    fn head_rows(&self, ctx: &Ctx<'_>, cols: usize) -> Shown {
        let c = Columns::of(cols);
        let key = HeadKey {
            cols,
            stamp: ctx.theme.stamp(),
            generation: self.generation.get(),
            second: ctx.now_ms.div_euclid(1000),
            wait: self.wait.step(ctx.now_ms),
            blocked: ctx.blocked.is_some(),
            tint: self.tint_step(ctx.now_ms, ctx.theme),
        };
        let cached = self
            .head_cache
            .borrow()
            .as_ref()
            .filter(|(k, _)| *k == key)
            .map(|(_, built)| built.clone());
        let built = cached.unwrap_or_else(|| {
            let built = self.build_head(ctx, cols);
            self.head_cache.replace(Some((key, built.clone())));
            built
        });
        // The text column's width; in one column, the whole width.
        let cols = c.text;
        // In two columns, the facts and the detail have their own column.
        let (over, side) = if c.two() {
            (Col::Over, Col::Facts)
        } else {
            (Col::Text, Col::Text)
        };
        // The description goes above the threads (founder, NEX-161).
        let body = self.body_rows(ctx, cols);
        let mut parts = vec![
            (over, built.title),
            (side, built.facts),
            (side, built.gap),
            (Col::Text, built.head),
            (Col::Text, body),
            (Col::Text, built.since),
            (side, built.detail),
            (Col::Text, built.threads),
        ];
        let threads = self.threads();
        let mut cache = self.thread_rows.borrow_mut();
        cache.resize_with(threads.len(), || [None, None]);
        let full = usize::from(self.full);
        let mut at: usize = parts
            .iter()
            .filter(|(col, _)| *col == Col::Text)
            .map(|(_, rows)| rows.len())
            .sum();
        let mut thread_row = None;
        let now = ctx.now_ms;
        for (n, (th, slots)) in threads.iter().zip(cache.iter_mut()).enumerate() {
            let slot = &mut slots[full];
            let chosen = n == self.thread;
            let rows = match slot {
                Some(r)
                    if r.cols == cols
                        && r.stamp == ctx.theme.stamp()
                        && r.chosen == chosen
                        && r.generation == self.threads_generation
                        && (r.built_ms..r.until_ms).contains(&now) =>
                {
                    r.rows.clone()
                }
                _ => {
                    let (lines, until_ms) = self.thread_lines(th, chosen, ctx, cols);
                    let rows = std::rc::Rc::new(wrap_all(&lines, cols));
                    *slot = Some(ThreadRows {
                        cols,
                        stamp: ctx.theme.stamp(),
                        chosen,
                        generation: self.threads_generation,
                        built_ms: now,
                        until_ms,
                        rows: rows.clone(),
                    });
                    rows
                }
            };
            if chosen {
                thread_row = Some(at);
            }
            at += rows.len();
            parts.push((Col::Text, rows));
        }
        parts.push((Col::Text, built.tail));
        Shown { parts, thread_row }
    }

    /// How fresh the checks and reviews are (`status`).
    fn fresh(&self) -> Fresh<'static> {
        Fresh {
            at_ms: Some(self.read_at_ms()),
            reading: self.reading,
            connecting: false,
            failed: self
                .detail_error
                .as_ref()
                .map(|_| super::status::SYNC_FAILED),
            stale_after_ms: 2 * gic_core::session::schedule::DETAIL_FOCUSED.as_millis() as i64,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
    }

    /// When the view's data was read. Before the detail comes, the list's
    /// summary is on screen with its age, so "no data yet" was not true
    /// (NEX-194). A detail read stores the summary too, so then the
    /// detail's age is the oldest.
    fn read_at_ms(&self) -> i64 {
        (self.detail.as_ref()).map_or(self.pr.fetched_at_ms, |d| d.fetched_at_ms)
    }

    /// The viewer's unsent review (#676), under the Review line: GitHub
    /// shows a pending review to its writer alone, and people forget
    /// it. No line when there is none, or when gic does not know (a
    /// detail read before gic asked; the read on open asks). gic never
    /// sends it: no key here offers to.
    fn pending_line(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let p = self.detail.as_ref()?.pending_review.as_ref()?.as_ref()?;
        let comments = match p.comments {
            0 => "no comments".to_owned(),
            n => super::status::count(n, "comment", "comments"),
        };
        Some(Line::from(vec![
            Span::raw(" ".repeat(LABEL_W)),
            Span::styled("your unsent review", t.notable),
            Span::raw(format!(
                " · {comments} · started {}",
                ago(ctx.now_ms, p.created_at_ms)
            )),
        ]))
    }

    /// The rows that do not change while the user reads, by part, each
    /// wrapped at its column's width (NEX-294).
    fn build_head(&self, ctx: &Ctx<'_>, width: usize) -> Built {
        let c = Columns::of(width);
        // Facts wrap in their column; in one column, at the whole width.
        let cols = c.fact_cols();
        let t = ctx.theme;
        let now = ctx.now_ms;
        let p = &self.pr;
        let known = self.known(ctx);
        let age = known.age;
        let state = state_words(p);
        let author =
            super::text::author(p.author_login.as_deref(), p.author_kind, self.me.as_deref());
        // Messages and how fresh the detail is are in the app's header
        // (NEX-157): nothing above the title comes and goes.
        let title_cols = if c.two() { c.both() } else { width };
        let mut title = super::text::title_rows(&p.title, title_cols, t.title);
        // Muted, as the preview's (NEX-286). The head is in the fold
        // (`head_line`); the write confirmation names it (ADR 0019).
        let mut pr_line = Line::styled(
            format!(
                " {} · {state}{} · by {author} · opened {}, updated {}",
                p.pr_ref,
                self.other_base(),
                ago(now, p.created_at_ms).replace(' ', GLUE),
                ago(now, p.updated_at_ms).replace(' ', GLUE),
            ),
            t.muted,
        );
        pr_line.spans.extend(age.of(p.fetched_at_ms).map(|own| {
            let own = own.replace(' ', GLUE);
            Span::styled(format!(" ({own})"), t.muted)
        }));
        // The mark of a push while the view is open names the new head.
        if self.came(&changes::Fact::Head) {
            let head = format!(" · head {}", self.short_head());
            pr_line.spans.push(Span::styled(head, t.muted));
        }
        // NEX-438 (doc 69 mockup): followed, as the set says; a muted PR
        // of yours, or one not followed, says nothing.
        if let Some(f) = ctx.follows.and_then(|f| f.pr(&p.id)) {
            // One word for the wrap, the dot with it (review of #863): no
            // row ends in a dot or a star alone.
            pr_line.spans.push(Span::styled(" ·\u{a0}", t.muted));
            let mark = format!("{}\u{a0}following", t.icons.star);
            pr_line.spans.push(Span::styled(mark, t.accent));
            if f.follow == gic_core::standing::Follow::Auto {
                pr_line.spans.push(Span::styled(" (yours)", t.faint));
            }
        }
        title.extend(self.tinted(
            &changes::Fact::Head,
            // The rows after the first keep its margin (review of #863).
            super::text::plain_spaces(super::text::wrap_indented(&pr_line, title_cols)),
            title_cols,
            ctx,
        ));
        let lines = self.fact_rows(&known, ctx, cols);
        let rule = Line::styled(
            format!(" {}", t.icons.rule.repeat(c.text.saturating_sub(2))),
            t.rule,
        );
        // The description's rows (`body_rows`) go after `head`.
        let mut head = Vec::new();
        let empty = self.doc.as_ref().is_some_and(|d| d.lines.is_empty());
        match &self.body {
            None if self.missing => head.extend(super::form::missing(
                "Not in this account's cache",
                ("esc", "goes back, where r syncs"),
                cols,
                t,
            )),
            None => head.push(Line::styled(
                super::form::waiting_part(&self.wait, "the description", ctx),
                t.muted,
            )),
            Some(_) if empty => {
                head.push(Line::styled(" No description.", t.muted));
                head.push(Line::raw(""));
            }
            Some(_) => {
                // Section heads in muted capitals (NEX-259, founder 2026-11-02).
                let mut title = vec![Span::styled(" DESCRIPTION", t.head())];
                if let Some(tasks) = self.doc.as_ref().and_then(|d| d.tasks) {
                    title.push(Span::raw(format!(
                        " · {} of {} tasks done",
                        tasks.done, tasks.total
                    )));
                }
                head.push(Line::from(title));
            }
        }
        let mut middle = Vec::new();
        let since = self.since_lines(ctx);
        if !since.is_empty() {
            middle.extend(since);
            middle.push(Line::raw(""));
        }
        let (detail, threads) = self.detail_lines(&known, ctx, c);
        // The threads go between `middle` and `tail`.
        let mut tail: Vec<Line<'static>> = self
            .detail
            .as_ref()
            .and_then(|d| cut(d.threads.len(), d.threads_total, "threads", t))
            .into_iter()
            .collect();
        let gap = if c.two() { Line::raw("") } else { rule.clone() };
        if self.detail.is_some() {
            tail.push(rule);
        }
        let mut tail = wrap_all(&tail, c.text);
        // The conversation comes wrapped: most of its rows are cached.
        if let Some(d) = &self.detail {
            tail.extend(self.conversation_rows(d, ctx, c.text));
        }
        // Wrap once, here: the rows drawn are the rows counted, so `j`
        // stops where the content ends (NEX-55). The facts and the detail
        // are wrapped already (`hang`): they are moved, not wrapped again.
        let wrapped = |lines: &[Line<'_>], cols| std::rc::Rc::new(wrap_all(lines, cols));
        let mut head_of_threads = Vec::new();
        title.push(Line::raw(""));
        if !c.two() && threads.is_some() {
            head_of_threads.push(Line::raw(""));
        }
        head_of_threads.extend(threads.into_iter().flat_map(|l| {
            self.tinted(&changes::Fact::Threads, wrap_line(&l, c.text), c.text, ctx)
        }));
        Built {
            title: wrapped(&title, title_cols),
            facts: std::rc::Rc::new(lines),
            gap: wrapped(&[gap], c.text),
            head: wrapped(&head, c.text),
            since: wrapped(&middle, c.text),
            detail: std::rc::Rc::new(detail),
            threads: wrapped(&head_of_threads, c.text),
            tail: std::rc::Rc::new(tail),
        }
    }

    /// The PR's facts, each said once, in the order to act on them
    /// (NEX-449): what blocks the merge, then CI, review and the path; an
    /// ended PR's path first. What a reader seldom needs is in the fold
    /// (`b`), which says every fact whole. Each fact wraps under its text,
    /// not under its label.
    fn fact_rows(&self, known: &Known<'_>, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let age = &known.age;
        let p = &self.pr;
        let open = p.state == PrState::Open;
        // NEX-385: the PR's journey; NEX-438: its Path.
        let journey = || {
            let rows = self.journey_lines(known, ctx, cols);
            let rows = rows.into_iter().flat_map(|l| hang(l, cols)).collect();
            self.tinted(&changes::Fact::Journey, rows, cols, ctx)
        };
        let mut lines = Vec::new();
        let base_shows = open && (self.full || self.base_matters(known));
        // Why it waits (NEX-79): open PRs only.
        if open {
            let merge = self.merge_line(known, ctx, cols);
            lines.extend(self.tinted(&changes::Fact::Merge, merge, cols, ctx));
            if base_shows {
                let base = self.base_rows(age, ctx, cols);
                lines.extend(self.tinted(&changes::Fact::Base, base, cols, ctx));
            }
        } else {
            lines.extend(journey());
        }
        let ci = hang(self.ci_line(known, ctx), cols);
        lines.extend(self.tinted(&changes::Fact::Ci, ci, cols, ctx));
        let review = self.review_rows(age, ctx, cols);
        lines.extend(self.tinted(&changes::Fact::Review, review, cols, ctx));
        lines.extend(self.pending_line(ctx));
        lines.extend((p.details.as_ref()).and_then(|d| self.stack_line(d, age, ctx)));
        if open {
            lines.extend(journey());
        }
        // NEX-422: the issues it closes.
        lines.extend(self.fixes_lines(ctx));
        if self.full {
            lines.extend([self.size_line(ctx), self.areas_line(ctx)]);
            if open {
                lines.extend(self.shared_line(ctx, cols));
            }
        } else {
            lines.extend(self.size_rows(ctx, cols));
        }
        if !p.labels.is_empty() {
            let names: Vec<String> = p.labels.iter().map(|l| clean(&l.name)).collect();
            lines.push(Line::from(vec![
                label("Labels", t),
                Span::raw(names.join(", ")),
            ]));
        }
        if self.full {
            lines.push(self.head_line(ctx));
        }
        // NEX-315: what is new since the last visit.
        lines.extend(self.looked_line(ctx));
        // #672: what was checked on the head, under where it stands: the
        // whole block in the fold, else what it adds to the facts above.
        let head = p.details.as_ref().and_then(|d| d.head_sha.as_deref());
        let (checked, me) = (self.checked.as_ref(), self.me.as_deref());
        lines.extend(if self.full {
            super::checked::block(checked, head, me, age, t)
        } else {
            let said = super::checked::Said {
                // Only an open PR has the Merge line that says it.
                missing: open
                    && (known.blockers.iter())
                        .any(|b| matches!(b, Blocker::RequiredChecksMissing(_))),
                base: base_shows,
            };
            super::checked::adds(checked, head, me, said, age, t)
        });
        lines.into_iter().flat_map(|l| hang(l, cols)).collect()
    }

    /// What several facts rest on, computed once for one build.
    fn known(&self, ctx: &Ctx<'_>) -> Known<'_> {
        let (verdict, blockers) = gic_core::merge::of(&self.pr, self.detail.as_ref());
        Known {
            age: self.view_age(ctx),
            verdict,
            blockers,
            checks: self.detail.as_ref().map(checks::newest_sorted),
        }
    }

    /// ` · into release/2`: the branch the PR merges into, when it is not
    /// the repo's default branch, or when gic does not know the default.
    /// Nothing for the default, or while the base is not known.
    fn other_base(&self) -> String {
        use gic_core::drift::Drift;
        let base = (self.pr.details.as_ref()).and_then(|d| d.base_ref.as_deref());
        let Some(base) = base else {
            return String::new();
        };
        let landed = self.landing.as_ref().and_then(|l| l.branch.as_deref());
        let default = match (landed, &self.drift) {
            (Some(branch), _) => branch == base,
            (None, Some(Drift::Read(m))) => m.base == base && m.base_is_default,
            _ => false,
        };
        if default {
            return String::new();
        }
        format!(" · into{GLUE}{}", clean(base))
    }

    /// The view's age, which its header says, for the facts under it.
    /// Each fact says its own when the data is past due, also while a read
    /// runs: the header then says "updating", and the facts are as old as
    /// before. So it does when the last read failed.
    fn view_age(&self, ctx: &Ctx<'_>) -> ViewAge {
        let fresh = self.fresh();
        let old = fresh.past_due(ctx.now_ms) || fresh.failed.is_some() || ctx.blocked.is_some();
        ViewAge::new(ctx.now_ms, self.read_at_ms()).each(old)
    }

    /// The Base line shows (NEX-449): GitHub says it conflicts, or has not
    /// said, the merge waits for an update from the base, or what landed
    /// since touches the PR's files, may touch them, or was not read
    /// (`drift::matters`). Else it is in the fold.
    fn base_matters(&self, known: &Known<'_>) -> bool {
        let mergeable = gic_core::merge::mergeable(&self.pr, self.detail.as_ref());
        !matches!(mergeable, Some((Mergeable::Mergeable, _)))
            || known.blockers.contains(&Blocker::BehindBase)
            || self.drift.as_ref().is_some_and(super::drift::matters)
    }

    /// The Review line: GitHub's decision, then who said what, people and
    /// bots apart (NEX-263), in its row when it fits.
    fn review_rows(&self, age: &ViewAge, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let details = self.pr.details.as_ref();
        let review = details.map_or(ReviewNow::Unknown, |d| d.review_now());
        let (words, opinions) = match review {
            ReviewNow::Decision(decision) => (
                review_word(decision).to_owned(),
                details.and_then(|d| d.opinions),
            ),
            ReviewNow::NoDecision(o) => (self.no_decision(o), Some(o)),
            // NEX-90: a decision gic could not read. NEX-151: with no
            // decision, what reviewers said is not read yet.
            ReviewNow::Unknown => (
                match details {
                    Some(_) => format!("not known ({})", gic_core::ci::Why::NotRead.words()),
                    None => "not known".to_owned(),
                },
                None,
            ),
        };
        let (glyph, style) = t.review(review);
        let mut line = Line::from(vec![
            label("Review", t),
            Span::styled(glyph, style),
            Span::raw(format!(" {words}")),
        ]);
        let asked = review == ReviewNow::Decision(ReviewDecision::ChangesRequested);
        let after = gic_core::checked::after_request(&self.pr, self.detail.as_ref());
        if let Some(after) = after.filter(|_| self.pr.state == PrState::Open && asked) {
            line.push_span(Span::styled(format!(" · {}", after.words()), t.muted));
        }
        if let (true, Some(d)) = (review != ReviewNow::Unknown, details) {
            line.spans.extend(age.after(d.fetched_at_ms, t));
        }
        let Some(mut split) = split_line(opinions, t) else {
            return hang(line, cols);
        };
        let lead = split.spans.remove(0);
        if line_width(&line) + line_width(&split) <= cols {
            line.spans.extend(split.spans);
            return vec![line];
        }
        split.spans.insert(0, lead);
        let mut rows = hang(line, cols);
        rows.extend(hang(split, cols));
        rows
    }

    /// The CI line: the state and how many checks are in each, or why it
    /// is not known.
    fn ci_line(&self, known: &Known<'_>, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let mut spans = vec![label("CI", t)];
        let unknown = |mut spans: Vec<Span<'static>>, why: String| {
            let (glyph, style) = t.ci(None);
            spans.extend([Span::styled(glyph, style), Span::raw(why)]);
            Line::from(spans)
        };
        let Some(d) = &self.pr.details else {
            return unknown(spans, " not known".into());
        };
        match d.ci(ctx.now_ms) {
            gic_core::ci::CiNow::Known(state) => {
                let detail = super::preview::current(&self.pr, self.detail.as_ref());
                let sorted = known.checks.as_ref().filter(|_| detail.is_some());
                let outcomes: Vec<Outcome> = sorted.map_or_else(Vec::new, |(checks, _)| {
                    checks.iter().map(|(o, _)| *o).collect()
                });
                let (ci, at_ms) = checks::ci_spans(state, d, detail, &outcomes, t);
                spans.extend(ci);
                // Where waiting workflows make it differ from GitHub's
                // rollup, say what GitHub says (NEX-89).
                spans.extend(
                    d.host_differs()
                        .map(|h| Span::raw(format!(" · GitHub's rollup says {}", ci_word(h)))),
                );
                // A kept state shows when it was seen (NEX-75).
                spans.extend(known.age.after(at_ms, t));
                Line::from(spans)
            }
            // NEX-231: "checking" only while a read runs. A walk or a
            // read that failed left them unread.
            gic_core::ci::CiNow::Unknown(gic_core::ci::Why::NotChecked)
                if self.detail_error.is_some() =>
            {
                let why = " not known (workflows that wait for approval not read: \
                           the last sync failed)";
                unknown(spans, why.into())
            }
            gic_core::ci::CiNow::Unknown(gic_core::ci::Why::NotChecked) if self.reading => {
                let why = " not known (checking for workflows that wait for approval)";
                unknown(spans, why.into())
            }
            gic_core::ci::CiNow::Unknown(why) => {
                unknown(spans, format!(" not known ({})", why.words()))
            }
        }
    }

    fn short_head(&self) -> String {
        (self.pr.details.as_ref())
            .and_then(|d| d.head_sha.as_deref())
            .map_or("not known".to_owned(), |h| h.chars().take(12).collect())
    }

    /// In the fold: the head commit, the comments, and when the PR's row
    /// was read.
    fn head_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let p = &self.pr;
        Line::from(vec![
            label("Head", t),
            Span::raw(self.short_head()),
            Span::styled(
                format!(
                    " · {} · data from {}",
                    super::status::count(p.comments_count, "comment", "comments"),
                    ago(ctx.now_ms, p.fetched_at_ms)
                ),
                t.muted,
            ),
        ])
    }

    /// Size, areas and shared files in one fact (NEX-449). It names no
    /// file in common only by its absence, so what was not read or
    /// compared always says so; the fold has the sentences.
    fn size_rows(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let details = self.pr.details.as_ref();
        let areas = details.and_then(|d| d.areas.as_ref());
        let overlap = (self.overlap.as_ref()).filter(|_| self.pr.state == PrState::Open);
        let mut parts: Vec<Vec<Span<'static>>> = Vec::new();
        let mut unknown = Vec::new();
        match details.and_then(|d| d.size) {
            Some(s) => parts.push(size_spans(s, t)),
            None => unknown.push("lines"),
        }
        if let Some(e) = &self.files_error {
            let words = format!("{} files not read: {}", t.icons.bad, clean(e));
            parts.push(vec![Span::styled(words, t.alert)]);
        } else if let Some(a) = areas {
            let shown = a.areas.iter().take(AREAS_SHOWN);
            parts.extend(
                shown.map(|(area, n)| vec![Span::raw(clean(&format!("{} {n}", area.label())))]),
            );
            let more = a.areas.len().saturating_sub(AREAS_SHOWN);
            if more > 0 {
                parts.push(vec![Span::raw(format!("+{more} more"))]);
            }
            if !a.complete() {
                let words = format!("only the first {} of {} files read", a.listed, a.total);
                parts.push(vec![Span::styled(words, t.warn)]);
            }
        } else {
            unknown.push("areas");
        }
        match overlap {
            Some(o) => parts.extend(shared_parts(o, areas.is_some_and(|a| !a.complete()), t)),
            None if self.pr.state == PrState::Open && self.files_error.is_none() => {
                unknown.push("shared files");
            }
            None => {}
        }
        if !unknown.is_empty() {
            parts.push(vec![Span::styled(
                format!(
                    "{} {} not known (not read for this head yet)",
                    t.icons.unknown,
                    unknown.join(", ")
                ),
                t.muted,
            )]);
        }
        labelled_rows(label("Size", t), parts, cols)
    }

    /// The Fixes line (NEX-422): each issue the PR closes, as stored,
    /// one per row. Nothing while none is stored: no stored link is not
    /// "it closes none".
    fn fixes_lines(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(fixes) = self.fixes.as_ref().filter(|f| !f.is_empty()) else {
            return Vec::new();
        };
        let me = self.me.as_deref();
        fixes
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let mut spans = vec![label(if i == 0 { "Fixes" } else { "" }, t)];
                spans.extend(fixed_issue(c, &self.pr.pr_ref.full_name, me, t));
                Line::from(spans)
            })
            .collect()
    }

    /// The conversation (NEX-161), wrapped at `cols`: each comment's
    /// first line, or all of it with `b`. A comment GitHub hid shows why,
    /// and its text only with `b`; it is never left out. Each comment's
    /// rows are built again only when its age text changes, or when the
    /// width, the theme or what the view shows changes (NEX-151).
    fn conversation_rows(&self, d: &Detail, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(c) = &d.conversation else {
            let line = Line::from(vec![
                Span::styled(" CONVERSATION ", t.head()),
                Span::styled("not read yet", t.muted),
            ]);
            return wrap_line(&line, cols);
        };
        let head = Line::from(vec![
            Span::styled(" CONVERSATION ", t.head()),
            Span::raw(count(c.total as usize, "comment")),
        ]);
        let mut out = wrap_line(&head, cols);
        // NEX-332 (founder 2026-11-13): gic keeps the last 50; the key
        // that opens the PR on GitHub shows the rest.
        if c.total > c.comments.len() as u64 {
            let cut = Line::styled(
                format!(
                    "   the last {} of {} comments · {} opens the PR on GitHub",
                    c.comments.len(),
                    c.total,
                    KEYS[BROWSE].hint
                ),
                t.warn,
            );
            out.extend(super::text::wrap_indented(&cut, cols));
        }
        let key = PartKey {
            cols,
            stamp: t.stamp(),
            generation: self.generation.get(),
        };
        let mut cache = self.comment_rows.borrow_mut();
        cache.resize_with(c.comments.len(), || None);
        for (comment, slot) in c.comments.iter().zip(cache.iter_mut()) {
            let when = ago(ctx.now_ms, comment.created_at_ms);
            let code = self.code.comments.get(&comment.db_id);
            let code = code.map_or(&[][..], Vec::as_slice);
            // New since the last visit, or come while the view is open
            // (NEX-409): the word says so also without colour.
            let new = self.is_new(Some(comment.created_at_ms), comment.author_login.as_deref())
                || self.came(&changes::Fact::Comment(comment.db_id));
            let head = |when: &str| {
                wrap_all(
                    &comment_head(comment, code, self.full, when, new, ctx.me, t),
                    cols,
                )
            };
            let built = match slot.take().filter(|s| s.key == key) {
                Some(s) if s.when == when => s,
                Some(s) => CommentRows {
                    head: head(&when),
                    when,
                    ..s
                },
                None => CommentRows {
                    key,
                    head: head(&when),
                    rest: wrap_all(&comment_rest(comment, code, self.full, t), cols),
                    when,
                },
            };
            let built = slot.insert(built);
            // NEX-409: a comment new to the view.
            let fact = changes::Fact::Comment(comment.db_id);
            out.extend(self.tinted(&fact, built.head.clone(), cols, ctx));
            out.extend(built.rest.iter().cloned());
        }
        out
    }

    /// GitHub gives no review decision (NEX-151): who approved or asked
    /// for changes. "Not required" and "no review required" only when the
    /// base's rules were read whole and ask for no approval: `null` was
    /// also seen on a PR whose ruleset asks for one. Only for an open PR:
    /// a closed PR's base may have changed since.
    fn no_decision(&self, o: Opinions) -> String {
        no_decision(&self.pr, self.detail.as_ref(), o, self.me.as_deref())
    }

    /// Its layer in a native stack (NEX-39); nothing when it is in none.
    /// The layers below are counted by state: merged and closed layers
    /// stay in a stack and count in its size.
    fn stack_line(
        &self,
        d: &gic_core::cache::PrDetailsView,
        age: &ViewAge,
        ctx: &Ctx<'_>,
    ) -> Option<Line<'static>> {
        let t = ctx.theme;
        let words = match &d.stack {
            // Not "not read yet": GitHub Enterprise Server has no stacks, so
            // there it stays unknown for good (NEX-193).
            None => "not known".to_owned(),
            Some(None) => return None,
            Some(Some(place)) => {
                // The layers come from the last detail read: say how old.
                let below = self
                    .detail
                    .as_ref()
                    .and_then(|x| {
                        let b = x
                            .stack_layers
                            .as_ref()?
                            .below(place, self.pr.pr_ref.number)?;
                        let own = age.of(x.fetched_at_ms);
                        let own = own.map_or(String::new(), |own| format!(" ({own})"));
                        Some(format!("{}{own}", b.words()))
                    })
                    .unwrap_or_else(|| "layers below not known".to_owned());
                format!(
                    "layer {} of {} in stack #{} onto {} · {below}",
                    place.position,
                    place.size,
                    place.number,
                    clean(&place.base_ref)
                )
            }
        };
        let words = match d.stack {
            None => Span::styled(words, t.muted),
            Some(_) => Span::raw(words),
        };
        Some(Line::from(vec![label("Stack", t), words]))
    }

    /// The PR's journey (NEX-385, founder 2026-11-14: layout A of doc
    /// 59's mockup): a track from when the PR opened to its end or now,
    /// a mark per stage at its place in time, and under it the stages in
    /// words, each with its wait since the stage before (`journey::Wait`):
    /// `ready +5h · first review +2d (bot +9h) · approved +1d`. The stages
    /// and waits are core's (`journey::of`, as `pr status` prints them).
    /// A stage gic does not know says so; one that did not happen says
    /// what an open PR waits for. Not read yet: says so.
    ///
    /// Where the PR stands is known: its Path in the place of the track
    /// (NEX-438), and the stages under it.
    fn journey_lines(&self, known: &Known<'_>, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        use gic_core::journey::{self, Kind, State, Why};
        use gic_core::landed::{Ci, Release};
        use gic_core::standing::{Stage, Track};
        let t = ctx.theme;
        let label = label("Journey", t);
        let Some(life) = self.detail.as_ref().and_then(|d| d.life.as_ref()) else {
            let unread = Span::styled(t.icons.unknown, t.muted);
            return match &self.standing {
                Some(s) => {
                    let words = Span::styled(" stage times not read yet", t.muted);
                    self.path_lines(s, vec![vec![unread, words]], known, ctx, cols)
                }
                None => {
                    let words = Span::styled(" not read yet", t.muted);
                    vec![Line::from(vec![label, unread, words])]
                }
            };
        };
        let p = &self.pr;
        let base = p.details.as_ref().and_then(|d| d.base_ref.as_deref());
        let j = journey::of(&journey::Input {
            created_at_ms: p.created_at_ms,
            state: p.state,
            author: p.author_login.as_deref(),
            life: Some(life),
            merged_at_ms: None,
            landing: self.landing.as_ref(),
            base,
            now_ms: ctx.now_ms,
        });
        let open = p.state == PrState::Open;
        let merged_pr = p.state == PrState::Merged;
        // A push can land a closed PR too.
        let landed = journey::landed(p.state, self.landing.as_ref());
        let closed_at = match p.state {
            PrState::Closed => life.closed_at_ms,
            _ => None,
        };
        let release = j.stage(Kind::Release);
        // Landed, and its release waits: the track runs on to now.
        let waits = landed && release.state == State::None;

        // An open PR that entered the queue and is not in it now: the
        // last removal took it out (NEX-411).
        let left = j.left_queue(open);

        // The track: a mark per stage that happened at a known time; not
        // the queue's for a PR that left it.
        let ci_mark = match j.ci {
            Some(Ci::Fail) => (t.icons.bad, t.alert),
            Some(Ci::Cancelled) => (t.icons.none, t.muted),
            _ => (t.icons.ok, t.good),
        };
        let mark = |k: Kind| match k {
            Kind::Opened | Kind::Ready => (t.icons.expected, t.muted),
            Kind::FirstReview | Kind::Queued => (t.icons.pending, t.accent),
            Kind::Approved => (t.icons.approved, t.good),
            Kind::Merged | Kind::Release => (t.icons.ok, t.good),
            Kind::CiOnBase => ci_mark,
        };
        let start = p.created_at_ms;
        let mut marks: Vec<(i64, (&'static str, ratatui::style::Style))> = j
            .stages
            .iter()
            .filter(|s| s.state == State::Done)
            .filter(|s| !(s.kind == Kind::Queued && left.is_some()))
            .filter_map(|s| Some((s.at_ms?.max(start), mark(s.kind))))
            .collect();
        if let Some(at) = closed_at {
            marks.push((at.max(start), (t.icons.bad, t.muted)));
        }
        // Stable: a stage keeps its place before a later one at one time.
        marks.sort_by_key(|(at, _)| *at);
        let last = marks.last().map_or(start, |(at, _)| *at);
        if waits {
            marks.push((ctx.now_ms.max(last), (t.icons.expected, t.pending)));
        }
        let until = match p.state {
            PrState::Open => ctx.now_ms.max(last),
            _ => marks.last().map_or(start, |(at, _)| *at),
        };
        // An open PR's track runs on to now.
        let track = journey_track(label, &marks, (start, until), (waits, open), cols, t);

        // The words. A wait in its largest unit, as ages are; under a
        // minute in seconds.
        let span = wait_span;
        let plus =
            |w: Option<journey::Wait>| w.map_or(String::new(), |w| format!(" +{}", span(w.ms)));
        // A bot's review or approval before the person's is a note, its
        // wait by the stage's own rule (NEX-383).
        let note = |kind: Kind, at: Option<i64>| {
            at.map_or(String::new(), |at| {
                let wait = j.wait_before(kind, at);
                format!(" (bot{})", plus(wait))
            })
        };
        enum Part {
            Said(Vec<Span<'static>>),
            /// Stages gic does not know, for one reason: said once.
            NotKnown(Vec<String>, Why, String),
        }
        let mut parts: Vec<Part> = Vec::new();
        let not_known = |parts: &mut Vec<Part>, name: &str, why: Why, note: String| {
            // One reason is said once: a detail from before the journey's
            // facts lacks ready, approved and queued. It sits where its
            // last stage is, so the words keep the track's order (review
            // of #577).
            let same = parts.iter().position(|p| {
                matches!(p, Part::NotKnown(_, w, n) if *w == why && n.is_empty() && note.is_empty())
            });
            if let Some(at) = same {
                let mut part = parts.remove(at);
                if let Part::NotKnown(names, ..) = &mut part {
                    names.push(name.to_owned());
                }
                parts.push(part);
            } else {
                parts.push(Part::NotKnown(vec![name.to_owned()], why, note));
            }
        };
        let stage = |name: &str, wait: Option<journey::Wait>| {
            vec![
                Span::styled(name.to_owned(), t.muted),
                Span::raw(plus(wait)),
            ]
        };

        // Ready, or a draft now.
        let ready = j.stage(Kind::Ready);
        match ready.state {
            _ if open && p.is_draft => parts.push(Part::Said(vec![Span::styled("draft", t.muted)])),
            State::Done => parts.push(Part::Said(stage("ready", ready.wait))),
            State::Unknown(why) => not_known(&mut parts, "ready", why, String::new()),
            _ => {}
        }

        // The first review by a person (NEX-383). None on an ended PR: its
        // merge or close says so, without "yet" (NEX-393).
        let review = j.stage(Kind::FirstReview);
        let bot_review = note(Kind::FirstReview, j.bot_review_at_ms);
        let no_person = (review.state == State::None).then(|| {
            if j.bot_review_at_ms.is_some() {
                "no review by a person"
            } else {
                "no review"
            }
        });
        match review.state {
            State::Done => {
                let mut s = stage("first review", review.wait);
                s.push(Span::styled(bot_review.clone(), t.muted));
                parts.push(Part::Said(s));
            }
            State::None if open => parts.push(Part::Said(vec![Span::styled(
                format!("{} yet{bot_review}", no_person.unwrap_or("no review")),
                t.muted,
            )])),
            State::Unknown(Why::Cut) => parts.push(Part::Said(vec![
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(
                    format!(
                        " first review not known (more than {} reviews){bot_review}",
                        life.reviews.len()
                    ),
                    t.muted,
                ),
            ])),
            State::Unknown(why) => not_known(&mut parts, "first review", why, bot_review.clone()),
            _ => {}
        }

        // The first approval by a person. None is no GitHub approval, not
        // "not approved": some repos approve by labels (doc 59).
        let approved = j.stage(Kind::Approved);
        let bot_approval = note(Kind::Approved, j.bot_approval_at_ms);
        match approved.state {
            State::Done => {
                let mut s = stage("approved", approved.wait);
                s.push(Span::styled(bot_approval, t.muted));
                parts.push(Part::Said(s));
            }
            State::None if p.state != PrState::Closed => {
                let words = match j.bot_approval_at_ms {
                    Some(_) => format!("no approval by a person{bot_approval}"),
                    None => "no GitHub approval".to_owned(),
                };
                // Founder 2026-11-14: an open PR waits for approval, which
                // is normal; a merge without one is a signal.
                let style = if merged_pr { t.warn } else { t.muted };
                parts.push(Part::Said(vec![Span::styled(words, style)]));
            }
            State::Unknown(why) => not_known(&mut parts, "approved", why, bot_approval),
            _ => {}
        }

        // The merge queue: an open PR says it is not in one, or when it
        // left it and why (NEX-411; GitHub's reason is host text).
        let queued = j.stage(Kind::Queued);
        match (queued.state, left) {
            (State::Done, Some(r)) => {
                let why = r.reason.as_deref().map_or(String::new(), |w| {
                    format!(" ({})", fit(w, REASON_W, t.icons.ellipsis).trim_end())
                });
                parts.push(Part::Said(vec![Span::styled(
                    format!("left the queue {}{why}", ago(ctx.now_ms, r.at_ms)),
                    t.warn,
                )]));
            }
            (State::Done, None) => parts.push(Part::Said(stage("queued", queued.wait))),
            (State::None, _) if open => {
                parts.push(Part::Said(vec![Span::styled("not queued", t.muted)]))
            }
            (State::Unknown(why), _) => not_known(&mut parts, "queued", why, String::new()),
            _ => {}
        }

        // The end: merged and by whom, or closed.
        let unreviewed = |s: &mut Vec<Span<'static>>| {
            if let Some(none) = no_person {
                s.push(Span::styled(format!(" with {none}{bot_review}"), t.muted));
            }
        };
        let merged = j.stage(Kind::Merged);
        match (p.state, closed_at) {
            (PrState::Merged, _) => {
                let mut s = stage("merged", merged.wait);
                if let Some(by) = &j.merged_by {
                    let who = super::text::author(Some(&by.login), by.kind, ctx.me);
                    s.push(Span::styled(format!(" by {who}"), t.muted));
                }
                unreviewed(&mut s);
                parts.push(Part::Said(s));
            }
            (PrState::Closed, at) => {
                let wait = at.and_then(|at| j.wait_before(Kind::Merged, at));
                let mut s = stage("closed", wait);
                unreviewed(&mut s);
                parts.push(Part::Said(s));
            }
            _ => {}
        }

        // CI on the default branch and the first release (NEX-51): only
        // of a PR that landed.
        // Only a Landed sync knows the default branch; the base branch is
        // not it (review of #577).
        let branch = self
            .landing
            .as_ref()
            .and_then(|l| l.branch.as_deref())
            .map_or("the default branch".to_owned(), clean);
        // The ascii pass mark `+` reads as a wait (`+ +18m`): there CI
        // says it in words (review of #577).
        let words = t.icons.ascii;
        let ci_name = format!("CI on {branch}");
        let ci = j.stage(Kind::CiOnBase);
        // Actions' time, never the end of all CI (#663).
        let took = match (ci.wait, j.ci_no_time.and_then(|n| n.text())) {
            (Some(w), _) => format!(" · Actions +{}", span(w.ms)),
            (None, why) => why.map_or(String::new(), |why| format!(" · {why}")),
        };
        match (ci.state, j.ci) {
            _ if !landed => {}
            (State::Done, Some(Ci::Fail)) => parts.push(Part::Said(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(if words { "failed" } else { t.icons.bad }, t.alert),
                Span::styled(took.clone(), t.alert),
            ])),
            (State::Done, Some(Ci::Cancelled)) => parts.push(Part::Said(vec![
                Span::styled(format!("{ci_name} cancelled"), t.muted),
                Span::raw(took.clone()),
            ])),
            (State::Done, _) => parts.push(Part::Said(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(if words { "passed" } else { t.icons.ok }, t.good),
                Span::raw(took.clone()),
            ])),
            // Runs, waits, or one of the two (#870), as Landed says it.
            (State::None, Some(now)) if now.not_finished() => parts.push(Part::Said(vec![
                Span::styled(format!("{ci_name} "), t.muted),
                Span::styled(
                    if words {
                        now.as_str().to_owned()
                    } else {
                        format!("{} {}", t.icons.pending, now.as_str())
                    },
                    t.pending,
                ),
            ])),
            (State::None, _) => parts.push(Part::Said(vec![Span::styled(
                format!("no {ci_name}"),
                t.muted,
            )])),
            (State::NotOnDefaultBranch, _) => parts.push(Part::Said(vec![Span::styled(
                format!(
                    "merged into {}, not {branch}",
                    base.map_or("another branch".to_owned(), clean)
                ),
                t.muted,
            )])),
            (State::Unknown(why), _) => not_known(&mut parts, &ci_name, why, String::new()),
            _ => {}
        }
        let waiting = self.waiting();
        let releases_read = self.releases_read(ctx);
        match release.state {
            _ if !landed => {}
            State::Done => {
                let r = j
                    .release
                    .as_ref()
                    .map_or(Release::Unknown, |(name, pre)| Release::Tag {
                        name: name.clone(),
                        prerelease: *pre,
                    });
                let (name, style) = super::landed::release_label(&r, 40, t);
                parts.push(Part::Said(vec![
                    Span::styled(name, style),
                    Span::raw(plus(release.wait)),
                ]));
            }
            // The Path's words say it.
            State::None
                if (self.standing.as_ref()).is_some_and(|s| {
                    matches!(s.stage, Stage::Unreleased | Stage::Prereleased)
                        && s.track == Track::On
                }) => {}
            // In a prerelease only: a stop on the way, in the standing's
            // words (#904, #945).
            State::None => {
                let words = match (&j.prerelease, &waiting) {
                    (Some(p), _) => format!("in {} (pre) · no stable yet", clean(&p.name)),
                    (None, Some(since)) => format!("{} {since}", super::follow::NOT_RELEASED),
                    (None, None) => "not released yet".to_owned(),
                };
                parts.push(Part::Said(vec![Span::styled(words, t.pending)]));
                parts.extend(releases_read.clone().map(|r| Part::Said(vec![r])));
            }
            State::NoReleases => parts.push(Part::Said(vec![Span::styled("no releases", t.muted)])),
            State::Reverted => parts.push(Part::Said(vec![Span::styled("reverted", t.notable)])),
            State::Unknown(why) => not_known(&mut parts, "release", why, String::new()),
            State::NotOnDefaultBranch => {}
        }

        // An open PR: how long its current entry is in the queue (not the
        // sum, which `pr status` gives), then its last commit (founder
        // 2026-11-14). The PR's own line says when it opened. The stored
        // head time is the commit's date, not a push: the words say so
        // (review of #577). None stored: none said.
        if open {
            if let Some(Some(since)) = j.in_queue_since_ms {
                parts.push(Part::Said(vec![Span::styled(
                    format!("in queue {}", span(ctx.now_ms - since)),
                    t.pending,
                )]));
            }
            if let Some(at) = p.details.as_ref().and_then(|d| d.head_at_ms) {
                parts.push(Part::Said(vec![
                    Span::styled("last commit ", t.muted),
                    Span::raw(ago(ctx.now_ms, at)),
                ]));
            }
        }

        let parts = parts
            .into_iter()
            .map(|part| match part {
                Part::Said(spans) => spans,
                Part::NotKnown(names, why, note) => vec![
                    Span::styled(t.icons.unknown, t.muted),
                    Span::styled(
                        format!(" {} not known ({}){note}", names.join(", "), why.words()),
                        t.muted,
                    ),
                ],
            })
            .collect();
        if let Some(s) = &self.standing {
            return self.path_lines(s, parts, known, ctx, cols);
        }
        let mut out = vec![track];
        out.extend(labelled_rows(Span::raw(" ".repeat(LABEL_W)), parts, cols));
        out
    }

    /// The Path block (NEX-438): the path, where the PR stands with what
    /// the host stored of its landing, and the `stages` in words.
    fn path_lines(
        &self,
        standing: &gic_core::standing::Standing,
        stages: Vec<Vec<Span<'static>>>,
        known: &Known<'_>,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let room = cols.saturating_sub(LABEL_W).max(10);
        let approval = super::follow::approval(&self.pr, Some(&known.verdict));
        let [track, words] = super::follow::block(Some(standing), approval, ctx.now_ms, room, t);
        let said: String = words.spans.iter().map(|s| s.content.as_ref()).collect();
        let mut first = vec![label("Path", t)];
        first.extend(track.spans);
        let pad = || Span::raw(" ".repeat(LABEL_W));
        // An open PR waits on Merge, CI and Review, which say it. The
        // words show when they add to that; the fold has them all.
        if self.pr.state == PrState::Open && !self.full {
            let mut out = vec![Line::from(first)];
            if self.path_adds(standing, &known.verdict, ctx.now_ms) {
                out.extend(labelled_rows(pad(), vec![words.spans], cols));
            }
            return out;
        }
        let mut words = words.spans;
        // How many commits wait, beside "not released" (NEX-407).
        let waiting = (self.waiting())
            .filter(|_| (words.first()).is_some_and(|s| s.content == super::follow::NOT_RELEASED));
        let releases_read = match &waiting {
            Some(since) => {
                let tone = words[0].style;
                words.insert(1, Span::styled(format!(" {since}"), tone));
                self.releases_read(ctx)
            }
            None => None,
        };
        let mut facts = vec![words];
        facts.extend(releases_read.map(|r| vec![r]));
        facts.extend(self.landing_facts(&said, t));
        let mut out = vec![Line::from(first)];
        out.extend(labelled_rows(pad(), facts, cols));
        // When the thing that waits usually comes (#669): with the PR's
        // read; nothing is read here.
        let usual = super::waits::Usual {
            main_ci: self.main_ci_time.as_ref(),
            branch: self.landing.as_ref().and_then(|l| l.branch.as_deref()),
            rhythm: self.landing.as_ref().and_then(|l| l.rhythm.as_ref()),
            review: self.review_wait.as_ref(),
        };
        let waits = super::waits::line(standing.stage, usual, room, ctx.now_ms, &self.tz, t);
        if let Some(waits) = waits {
            out.extend(labelled_rows(pad(), waits, cols));
        }
        out.extend(labelled_rows(pad(), stages, cols));
        out
    }

    /// Whether an open PR's Path words say what no other line does
    /// (NEX-449): auto-merge (on its path or off it: an approval can merge
    /// the PR), that it left the queue, a track that is not known, the age
    /// of old facts, or a block the Merge line does not know.
    fn path_adds(&self, s: &gic_core::standing::Standing, verdict: &Verdict, now_ms: i64) -> bool {
        use gic_core::standing::{Off, Stage, Track, Via};
        if s.via == Some(Via::AutoMerge) {
            return true;
        }
        let said = match (&s.track, s.stage) {
            // CI and Review say them.
            (Track::Off(Off::ChecksFail(_) | Off::ChangesRequested), _) => true,
            (Track::Off(Off::Conflict | Off::Blocked(_)), _) => *verdict == Verdict::Blocked,
            (Track::On, Stage::Draft | Stage::Review) => true,
            (Track::On, Stage::Queue) => matches!(verdict, Verdict::InQueue(_)),
            _ => false,
        };
        !said || s.old_at(now_ms).is_some()
    }

    /// What waits to ship beside the PR while no release holds it
    /// (NEX-407), by the count Landed shows (`landed::unreleased`).
    /// `None`: the PR does not wait, or the count is not known.
    fn unreleased(&self) -> Option<(&gic_core::landed::Waiting, bool)> {
        let l = (self.landing.as_ref()).filter(|l| l.waits_for_release())?;
        match l.unreleased.as_ref()? {
            BranchUnreleased {
                unreleased: Unreleased::Known(w),
                read_failed,
                // Since a prerelease it is no count since the last release:
                // only a stable one ends the path (#904).
            } if w.commits > 0 && !w.prerelease => Some((w, *read_failed)),
            _ => None,
        }
    }

    /// `(3 commits since v2.101.4)` (NEX-407, doc 59 mockup A): how many
    /// commits wait on the default branch since the last release.
    fn waiting(&self) -> Option<String> {
        let (w, _) = self.unreleased()?;
        let commits = if w.commits == 1 { "commit" } else { "commits" };
        Some(format!("({} {commits} since {})", w.commits, clean(&w.tag)))
    }

    /// `releases read 2h ago`, in warn, as Landed says it: the last read of
    /// releases failed, so the count can miss a release since then.
    fn releases_read(&self, ctx: &Ctx<'_>) -> Option<Span<'static>> {
        let (w, _) = self.unreleased().filter(|(_, failed)| *failed)?;
        let words = format!("releases read {}", ago(ctx.now_ms, w.read_ms));
        Some(Span::styled(words, ctx.theme.warn))
    }

    /// What the Path's words (`said`) do not say of the landing: its
    /// commit, the checks that fail on it, and what reverted it.
    fn landing_facts(&self, said: &str, t: &crate::Theme) -> Vec<Vec<Span<'static>>> {
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let muted = |s: String| vec![Span::styled(s, t.muted)];
        let Some(l) = &self.landing else {
            return Vec::new();
        };
        let Some(tip) = l.commits.first() else {
            return match self.detail.as_ref().and_then(|d| d.merge_oid.as_ref()) {
                Some(Some(oid)) => vec![muted(format!("merged as {}", short(oid)))],
                Some(None) => vec![muted("GitHub gives no merge commit".into())],
                None => Vec::new(),
            };
        };
        let more = match l.commits.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        let mut out = vec![muted(format!("landed as {}{more}", short(&tip.oid)))];
        if !tip.failed.is_empty() {
            let names: Vec<String> = tip.failed.iter().map(|n| clean(n)).collect();
            let names = format!("failing: {}", names.join(", "));
            out.push(vec![Span::styled(names, t.alert)]);
        }
        // A rebase merge lands several commits; a revert can undo any.
        let reverted = (l.commits.iter())
            .find_map(|c| super::landed::revert_words("reverted by", &c.reverted_by))
            .filter(|by| said.split(" · ").all(|part| part != by));
        out.extend(reverted.map(|by| vec![Span::styled(by, t.notable)]));
        out
    }

    /// Lines added and removed, and files changed, for the head (NEX-160).
    fn size_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        match self.pr.details.as_ref().and_then(|d| d.size) {
            // A fact with its faint label, as the others (NEX-259).
            None => Line::from(vec![
                label("Size", t),
                Span::styled(t.icons.unknown, t.muted),
                Span::styled(" not known (not read for this head yet)", t.muted),
            ]),
            Some(s) => {
                let mut spans = vec![label("Size", t)];
                spans.extend(size_spans(s, t));
                Line::from(spans)
            }
        }
    }

    /// Where the PR changes (NEX-173): its files per area, from its file
    /// list for the head. A cut list says how much it counts.
    fn areas_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let label = label("Areas", t);
        if let Some(e) = &self.files_error {
            return Line::from(vec![
                label,
                Span::styled(
                    format!("{} files not read: {}", t.icons.bad, clean(e)),
                    t.alert,
                ),
            ]);
        }
        let Some(a) = self.pr.details.as_ref().and_then(|d| d.areas.as_ref()) else {
            return Line::from(vec![
                label,
                Span::styled(
                    format!(
                        "{} not known (files not read for this head yet)",
                        t.icons.unknown
                    ),
                    t.muted,
                ),
            ]);
        };
        let mut spans = vec![
            label,
            Span::raw(clean(&gic_core::files::areas_line(&a.areas, AREAS_SHOWN))),
        ];
        if !a.complete() {
            spans.push(Span::styled(
                format!(" (first {} of {} files)", a.listed, a.total),
                t.warn,
            ));
        }
        Line::from(spans)
    }

    /// The open PRs on its base that change the same files (NEX-173).
    /// "No file in common" only when every list, its own too, is whole.
    fn shared_line(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        // Wrapped rows start under the text, not under "Shared".
        under_label(
            "Shared",
            Line::from(self.shared_spans(ctx)),
            cols,
            ctx.theme,
        )
    }

    fn shared_spans(&self, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let Some(o) = &self.overlap else {
            return vec![Span::styled(
                format!(
                    "{} not known (files not read for this head yet)",
                    t.icons.unknown
                ),
                t.muted,
            )];
        };
        let base = clean(&o.base);
        let mut spans = Vec::new();
        // Its own list, when cut: how much of it was compared.
        let first = self
            .pr
            .details
            .as_ref()
            .and_then(|d| d.areas.as_ref())
            .filter(|_| !o.complete)
            .map(|a| a.listed);
        if o.with.is_empty() {
            let others = count(o.compared, "other open PR");
            spans.push(Span::raw(match first {
                _ if o.compared == 0 && o.not_known == 0 => {
                    format!("no other open PR on {base} in your sections")
                }
                None => format!("no file in common with {others} on {base}"),
                Some(n) => format!("none of its first {n} files in common with {others} on {base}"),
            }));
        } else {
            let refs: Vec<String> = o
                .with
                .iter()
                .take(SHARED_SHOWN)
                .map(|(pr, paths)| {
                    format!("#{} ({})", pr.pr_ref.number, count(paths.len(), "file"))
                })
                .collect();
            let more = o.with.len().saturating_sub(refs.len());
            spans.push(Span::styled(
                format!(
                    "{} on {base} {} the same files: ",
                    count(o.with.len(), "open PR"),
                    if o.with.len() == 1 {
                        "changes"
                    } else {
                        "change"
                    }
                ),
                t.notable,
            ));
            spans.push(Span::raw(refs.join(", ")));
            if more > 0 {
                spans.push(Span::raw(format!(" and {more} more")));
            }
        }
        if !o.complete && !o.with.is_empty() {
            spans.push(Span::styled(
                match first {
                    Some(n) => format!(" · only its first {n} files compared"),
                    None => " · only its first files compared".to_owned(),
                },
                t.warn,
            ));
        }
        if o.not_known > 0 {
            spans.push(Span::styled(
                format!(" · {} not known", count(o.not_known, "open PR")),
                t.warn,
            ));
        }
        spans
    }

    /// Conflicts with the base branch (NEX-160), from GitHub's
    /// `mergeable` for the head. "No conflicts" only from GitHub's own
    /// answer for this head; still checking or not read is unknown.
    /// Base drift follows in the same row (NEX-387, NEX-411: founder
    /// 2026-11-15), only when the base moved or its state is not known.
    fn base_rows(&self, age: &ViewAge, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let base = self
            .pr
            .details
            .as_ref()
            .and_then(|d| d.base_ref.as_deref())
            .map_or_else(|| "the base branch".to_owned(), clean);
        let mergeable = gic_core::merge::mergeable(&self.pr, self.detail.as_ref());
        let (glyph, style, words) = match mergeable {
            None => (
                t.icons.unknown,
                t.muted,
                "not known (not read for this head yet)".to_owned(),
            ),
            Some((Mergeable::Unknown, _)) => (
                t.icons.unknown,
                t.muted,
                "GitHub is still checking for conflicts".to_owned(),
            ),
            Some((Mergeable::Conflicting, _)) => {
                (t.icons.conflict, t.alert, format!("conflicts with {base}"))
            }
            Some((Mergeable::Mergeable, _)) => {
                (t.icons.ok, t.good, format!("no conflicts with {base}"))
            }
        };
        let mut first = vec![Span::styled(glyph, style), Span::raw(format!(" {words}"))];
        if let Some((_, at)) = mergeable {
            first.extend(age.within(at, t));
        }
        let mut parts = vec![first];
        if let Some(drift) = &self.drift {
            parts.extend(super::drift::parts(drift, age, ctx));
        }
        labelled_rows(label("Base", t), parts, cols)
    }

    /// The PRs of the `B` list (NEX-387): touching ones first.
    fn drift_rows(&self) -> &[gic_core::drift::DriftPr] {
        match &self.drift {
            Some(gic_core::drift::Drift::Read(m)) => &m.prs.checked,
            _ => &[],
        }
    }

    /// Keys while the `B` list is open: it takes every key.
    fn drift_key(&mut self, key: KeyEvent) -> Action {
        use super::drift::Step;
        let Some(mut list) = self.drift_list.take() else {
            return Action::None;
        };
        let prs = self.drift_rows();
        let keep = list.chosen(prs).map(|i| (prs[i].number, i));
        // A key the list does not use is the app's (review of #843): a
        // key of every view works here as anywhere, `?` the list's help.
        // `[` closes the list first, then goes back. A letter the list
        // uses is the list's; in its filter every letter is typed.
        if !list.typing() && crate::keys::find(super::drift::KEYS, &key).is_none() {
            if crate::keys::find(&[crate::keys::GO_BACK], &key).is_some() {
                if let Some((n, i)) = keep {
                    self.drift_memory.keep(n, i);
                }
            } else {
                self.drift_list = Some(list);
            }
            return Action::None;
        }
        match list.key(&key, prs) {
            Step::Open => {
                self.drift_list = Some(list);
                Action::Consumed
            }
            Step::Closed => {
                if let Some((n, i)) = keep {
                    self.drift_memory.keep(n, i);
                }
                Action::Consumed
            }
            Step::Go(number, goal) => {
                if let Some((n, i)) = keep {
                    self.drift_memory.keep(n, i);
                }
                super::drift::open(&self.pr.pr_ref.full_name, number, goal)
            }
        }
    }

    /// The Merge line (NEX-79): GitHub's merge state, and for a blocked
    /// PR what blocks it, in the order to act on it.
    fn merge_line(&self, known: &Known<'_>, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let verdict = &known.verdict;
        // Nothing read for this head: no time to give.
        let when = match (verdict, &self.detail) {
            (Verdict::NotRead, _) | (_, None) => None,
            (_, Some(d)) => known.age.after(d.fetched_at_ms, t),
        };
        let (glyph, style) = match verdict {
            Verdict::Ready => (t.icons.ok, t.good),
            Verdict::Blocked => (t.icons.bad, t.alert),
            Verdict::InQueue(_) => (t.icons.pending, t.pending),
            Verdict::Unknown | Verdict::NotRead => (t.icons.unknown, t.muted),
        };
        let words = merge_words(verdict, &known.blockers);
        // Wrapped rows start under the text, not under "Merge".
        let mut text = Line::from(vec![
            Span::styled(glyph, style),
            Span::raw(format!(" {words}")),
        ]);
        text.spans.extend(when);
        under_label("Merge", text, cols, t)
    }

    /// Checks, the landing and reviews, as rows `cols` wide; and the
    /// threads' heading, once the detail is read. Every part says how
    /// old it is; a list the host cut says so; unknown states stay
    /// unknown.
    fn detail_lines(
        &self,
        known: &Known<'_>,
        ctx: &Ctx<'_>,
        c: Columns,
    ) -> (Vec<Line<'static>>, Option<Line<'static>>) {
        let cols = c.fact_cols();
        let t = ctx.theme;
        let now = ctx.now_ms;
        let mut out = Vec::new();
        // The header says it failed; here is why.
        if let Some(e) = &self.detail_error {
            out.push(super::form::failed(&format!("detail sync failed: {e}"), t));
        }
        // The Path block says it (NEX-438).
        let landed: Vec<Line<'static>> = (self.landing.as_ref())
            .filter(|_| self.standing.is_none())
            .map_or_else(Vec::new, |l| hang(self.landed_line(l, ctx), cols));
        let (Some(d), Some((checks, replaced))) = (&self.detail, &known.checks) else {
            // Before the checks load, the landing still shows.
            out.extend(landed);
            if self.detail_error.is_none() && !self.missing {
                out.push(super::form::waiting(
                    &self.wait,
                    "checks and review threads",
                    ctx,
                ));
            }
            return (out, None);
        };
        let cut = |shown: usize, total: u64, what: &str| cut(shown, total, what, t);

        // Checks in rows of columns, as the checks view has them
        // (NEX-294), worst first, up to `CHECK_ROWS` (founder,
        // 2026-11-04), the rest counted. In one column only the ones that
        // need a look (`Outcome::needs_look`); in two columns every
        // check. Both list a cancelled one: it can be why CI fails
        // (NEX-303). Only the newest run of each check counts (NEX-89).
        let row = self.pr.details.as_ref();
        // #676: which checks must pass before the merge, by `gic ci`'s rule.
        let required = checks::required(&self.pr, d, checks);
        let mut summary = checks::summary_line(
            checks,
            &required,
            *replaced,
            row,
            known.age.of(d.checks_at_ms),
            checks::no_checks(d, row, now),
            t,
        );
        // A failed check: where its log is, when the line has room.
        if checks.iter().any(|(o, _)| *o == Outcome::Failed) {
            let hint = [
                Span::styled(" · ", t.faint),
                Span::styled("C", t.key),
                Span::styled(" opens the log", t.muted),
            ];
            let room: usize = hint.iter().map(|s| width(&s.content)).sum();
            if line_width(&summary) + room <= cols {
                summary.spans.extend(hint);
            }
        }
        out.push(summary);
        out.extend(checks::head_note(d, row, t));
        out.extend(checks::waiting_note(row, t));
        // #669: what the PR's running checks wait on.
        if let Some(words) = checks::last_words(checks, d, row) {
            out.push(checks::last_line(&words, cols, t));
        }
        let mut listed: Vec<(Outcome, &gic_core::cache::CheckRecord, Option<bool>)> = checks
            .iter()
            .zip(required)
            .map(|(&(o, c), r)| (o, c, r))
            .collect();
        if !c.two() {
            listed.retain(|(o, ..)| o.needs_look());
        }
        // A matrix with fail-fast cancels many jobs (review of #445).
        let more = listed.len().saturating_sub(CHECK_ROWS);
        listed.truncate(listed.len() - more);
        let required: Vec<Option<bool>> = listed.iter().map(|(.., r)| *r).collect();
        let listed: Vec<(Outcome, &gic_core::cache::CheckRecord)> =
            listed.into_iter().map(|(o, c, _)| (o, c)).collect();
        out.extend(checks::rows(&listed, &required, &d.run_again, now, cols, t));
        if more > 0 {
            out.push(Line::styled(
                format!("   +{more} more · C lists all"),
                t.muted,
            ));
        }
        out.extend(cut(d.checks.len(), d.checks_total, "checks"));
        out.extend(landed);
        out.push(Line::raw(""));
        // A long line goes on under its head, not at the edge.
        let mut out: Vec<Line<'static>> = out.into_iter().flat_map(|l| hang(l, cols)).collect();
        // The reviews come hung: their texts are cached.
        out.extend(self.review_lines(d, ctx, cols));
        (out, Some(self.threads_head(d, t)))
    }

    /// Reviews (NEX-294): one row per reviewer, with the glyph of their
    /// opinion (their latest approval or change request, NEX-151), else
    /// of their latest review, and what they wrote under it; then one row
    /// per reviewer still asked. A comment after an approval does not
    /// replace it. Each row hangs at `cols`. The texts are built again
    /// only when the width, the theme or what the view shows changes
    /// (NEX-151).
    fn review_lines(&self, d: &Detail, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let ell = t.icons.ellipsis;
        let shown = d.reviews_shown();
        // A list the host cut says so, also when it shows no row: GitHub
        // can count a reviewer it sends no node for.
        let opinions_cut = d
            .opinions
            .as_ref()
            .and_then(|o| cut(o.reviews.len(), o.total, "approvals and change requests", t));
        let requested_cut = cut(
            d.requested_reviewers.len(),
            d.requested_total,
            "requested reviewers",
            t,
        );
        let hung = |l: Line<'static>| hang(l, cols);
        if shown.is_empty() && d.requested_reviewers.is_empty() {
            let mut out = vec![Line::from(vec![
                Span::styled(" REVIEWS ", t.head()),
                Span::raw("none"),
            ])];
            out.extend(requested_cut);
            out.extend(opinions_cut);
            return out.into_iter().flat_map(hung).collect();
        }
        let mut out = hung(Line::styled(" REVIEWS", t.head()));
        // Each row: who, what, when; as wide as the widest of each.
        let rows: Vec<ReviewRow> = shown
            .iter()
            .map(|r| ReviewRow {
                who: reviewer(r, ctx.me),
                state: clean(&r.state).to_lowercase().replace('_', " "),
                mark: review_mark(&r.state, t),
                when: r.submitted_at_ms.map_or(String::new(), |at| ago(now, at)),
                new: self.is_new(r.submitted_at_ms, r.author_login.as_deref())
                    || r.author_login
                        .as_ref()
                        .is_some_and(|login| self.came(&changes::Fact::Reviewer(login.clone()))),
            })
            .chain(d.requested_reviewers.iter().map(|n| ReviewRow {
                who: super::text::author(Some(n), gic_proto::AuthorKind::Unknown, ctx.me),
                // "you requested" reads as if the viewer asked.
                state: if super::text::is_me(Some(n), gic_proto::AuthorKind::Unknown, ctx.me) {
                    "asked of you".to_owned()
                } else {
                    "requested".to_owned()
                },
                mark: t.review(ReviewNow::Decision(ReviewDecision::ReviewRequired)),
                when: String::new(),
                new: false,
            }))
            .collect();
        let widest =
            |f: fn(&ReviewRow) -> &str| rows.iter().map(|r| width(f(r))).max().unwrap_or(0);
        let (state_w, when_w) = (widest(|r| &r.state), widest(|r| &r.when));
        // "   ✓ " before the name, two cells between columns, one at the end.
        let room = cols.saturating_sub(5 + 2 + state_w + 2 + when_w + 1);
        let who_w = widest(|r| &r.who).min(room).max(4);
        let line = |r: &ReviewRow| {
            let (glyph, style) = r.mark;
            // The state in its glyph's tone; a glyph with none, body text.
            let tone = if style == ratatui::style::Style::new() {
                t.body
            } else {
                style
            };
            let mut spans = vec![
                Span::raw("   "),
                Span::styled(glyph, style),
                Span::raw(" "),
                Span::styled(fit(&fit_middle(&r.who, who_w, ell), who_w, ell), t.body),
                Span::raw("  "),
                Span::styled(fit(&r.state, state_w, ell), tone),
            ];
            if !r.when.is_empty() {
                spans.push(Span::raw("  "));
                spans.push(Span::styled(r.when.clone(), t.muted));
            }
            spans.extend(new_mark(r.new, t));
            Line::from(spans)
        };
        // What they wrote with their opinion (NEX-151).
        let key = PartKey {
            cols,
            stamp: t.stamp(),
            generation: self.generation.get(),
        };
        let mut cache = self.review_texts.borrow_mut();
        let kept = cache.take().filter(|(k, _)| *k == key);
        let (_, texts) = cache.insert(kept.unwrap_or_else(|| {
            let texts = shown.iter().map(|r| {
                let code = self
                    .code
                    .reviews
                    .get(&(r.author_login.clone(), r.submitted_at_ms));
                let lines = review_text(r, code.map_or(&[], Vec::as_slice), t);
                lines.into_iter().flat_map(hung).collect()
            });
            (key, texts.collect())
        }));
        for ((row, text), r) in rows.iter().zip(texts.iter()).zip(&shown) {
            let head = hung(line(row));
            match &r.author_login {
                // NEX-409: a review new to the view, by its reviewer.
                Some(login) => {
                    let fact = changes::Fact::Reviewer(login.clone());
                    out.extend(self.tinted(&fact, head, cols, ctx));
                }
                None => out.extend(head),
            }
            out.extend(text.iter().cloned());
        }
        out.extend(opinions_cut.into_iter().flat_map(hung));
        out.extend(rows[shown.len()..].iter().flat_map(|r| hung(line(r))));
        out.extend(requested_cut.into_iter().flat_map(hung));
        out
    }

    /// Threads: open ones in full with their code, resolved ones in a
    /// line. The counts say where to look first (NEX-161).
    fn threads_head(&self, d: &Detail, t: &crate::Theme) -> Line<'static> {
        let open = d.threads.iter().filter(|t| !t.is_resolved).count();
        let resolved = d.threads.len() - open;
        let outdated = d.threads.iter().filter(|t| t.is_outdated).count();
        let waits: Vec<Option<bool>> = d
            .threads
            .iter()
            .filter(|th| !th.is_resolved)
            .map(|th| self.waits(th))
            .collect();
        let waiting = waits.iter().filter(|w| **w == Some(true)).count();
        let unknown = waits.iter().filter(|w| w.is_none()).count();
        let mut spans = vec![
            Span::styled(" THREADS ", t.head()),
            Span::raw(format!("{open} open")),
        ];
        if open > 0 {
            spans.push(Span::raw(" · "));
            let words = match unknown {
                0 => format!("{waiting} waiting on you"),
                u => format!("{waiting} waiting on you, {u} not known"),
            };
            spans.push(Span::styled(
                words,
                if waiting > 0 { t.notable } else { t.muted },
            ));
        }
        spans.push(Span::raw(format!(
            " · {resolved} resolved · {outdated} outdated"
        )));
        Line::from(spans)
    }

    /// Whether `th` waits on the viewer's reply (NEX-161).
    fn waits(&self, th: &ThreadRecord) -> Option<bool> {
        gic_core::review::waits_on_me(th, self.me.as_deref(), self.pr.author_login.as_deref())
    }

    /// Threads that are open: they come first in the view's order.
    fn open_threads(&self) -> usize {
        self.threads().iter().filter(|th| !th.is_resolved).count()
    }

    /// The outline's rows that match `query`: indexes in the view's order.
    fn outlined(&self, query: &str) -> Vec<usize> {
        let q = query.to_lowercase();
        self.threads()
            .iter()
            .enumerate()
            .filter(|(_, th)| {
                q.is_empty()
                    || th.path.to_lowercase().contains(&q)
                    || th
                        .comments
                        .first()
                        .and_then(|c| c.author_login.as_deref())
                        .is_some_and(|a| a.to_lowercase().contains(&q))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn outline_key(&mut self, key: KeyEvent) -> Action {
        let Some(mut o) = self.outline.take() else {
            return Action::None;
        };
        let step = o.key(key, |q| self.outlined(q).len());
        if let Step::Closed(row) | Step::Chosen(row) = step
            && let Some(i) = row.and_then(|r| self.outlined(o.query()).get(r).copied())
            && let Some(th) = self.threads().get(i)
        {
            let id = th.node_id.clone();
            self.outline_memory.keep(id, i);
        }
        match step {
            Step::Open => self.outline = Some(o),
            Step::Closed(_) => {}
            Step::Chosen(row) => {
                if let Some(i) = row.and_then(|r| self.outlined(o.query()).get(r).copied()) {
                    self.thread = i;
                    self.picked = true;
                    self.follow.set(true);
                }
            }
        }
        Action::Consumed
    }

    /// The outline (NEX-161): one row per thread, open ones first.
    fn render_outline(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, o: &Filter) {
        let t = ctx.theme;
        let threads = self.threads();
        let lines = self
            .outlined(o.query())
            .into_iter()
            .enumerate()
            .map(|(n, i)| {
                (
                    outline_row(threads[i], self.waits(threads[i]), ctx.me, t),
                    Some(n),
                )
            })
            .collect();
        let look = Look {
            title: "threads",
            keys: &[("type", "to filter"), ("enter", "jump"), ("esc", "close")],
            prefix: " t ",
            max_width: 100,
            max_rows: 20,
            empty: " No thread matches.",
            column: 0,
        };
        o.render(frame, area, t, &look, lines);
    }

    /// The diff at the chosen thread's line (NEX-161).
    /// Enter: the diff at the chosen thread's line; with no thread, the
    /// diff from its top, as `d` (NEX-271, founder 2026-11-01).
    fn diff_at_thread(&self) -> Action {
        let Some(th) = self.threads().get(self.thread).copied() else {
            return Action::Push(Box::new(self.diff()));
        };
        let right = th.diff_side.as_deref() != Some("LEFT");
        Action::Push(Box::new(self.diff().at_line(&th.path, right, th.line)))
    }

    /// The PR's diff with what this view knows: the threads, and the PR's
    /// node ID for the writes the diff offers (NEX-231).
    fn diff(&self) -> super::diff::DiffView {
        let threads = self.detail.as_ref().map_or(&[][..], |d| &d.threads[..]);
        super::diff::DiffView::new(self.pr.clone(), threads, self.code.clone())
            .with_node_id(self.node_id.clone())
            .with_viewer(self.me.as_deref())
    }

    /// One thread: open ones in full with their code, resolved ones in a
    /// line. Also the time until which the ages in it hold. `cols` is
    /// the width its rows wrap at.
    fn thread_lines(
        &self,
        th: &ThreadRecord,
        chosen: bool,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> (Vec<Line<'static>>, i64) {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let mut out = Vec::new();
        let mut until = i64::MAX;
        let mark = if chosen { t.icons.cursor } else { " " };
        let line = th
            .line
            .or(th.original_line)
            .map_or(String::new(), |l| format!(":{l}"));
        let outdated = if th.is_outdated { " (outdated)" } else { "" };
        let hidden = th
            .comments
            .first()
            .filter(|c| c.minimized == Some(true))
            .map_or(String::new(), |c| {
                format!(" · {}", hidden_words(c.minimized_reason.as_deref()))
            });
        // NEX-315: a thread started since the last visit is new as a
        // whole; in an older one, each reply since is.
        let me = self.me.as_deref();
        let new_thread = self
            .visit()
            .is_some_and(|v| gic_core::review::thread_is_new(th, v.data_ms, me));
        if th.is_resolved {
            let mut spans = vec![Span::styled(
                format!(
                    "{mark}  {} {}{line}{outdated} resolved{hidden}",
                    t.icons.ok,
                    clean(&th.path)
                ),
                t.muted,
            )];
            spans.extend(new_mark(new_thread, t));
            // Its one line stands for its replies too: the count says
            // how many are new, so the marks add up to the `Looked` count.
            let replies = match self.visit() {
                Some(v) if !new_thread => gic_core::review::new_replies_in(th, v.data_ms, me),
                _ => 0,
            };
            if replies > 0 {
                spans.push(Span::styled(format!(" · {replies} new"), t.new));
            }
            let row = Line::from(spans);
            out.push(if chosen { row.style(t.selected) } else { row });
            return (out, until);
        }
        let mut spans = vec![
            Span::raw(format!("{mark}  ")),
            Span::styled(t.icons.pending, t.pending),
            Span::raw(format!(" {}{line}{outdated}{hidden}", clean(&th.path))),
        ];
        spans.extend(new_mark(new_thread, t));
        if self.waits(th) == Some(true) {
            spans.push(Span::styled(" · waiting on you", t.notable));
        }
        let row = Line::from(spans);
        out.push(if chosen { row.style(t.selected) } else { row });
        // The last lines of the hunk: the code the thread is about.
        if let Some(first) = th.comments.first() {
            let hunk: Vec<&str> = first.diff_hunk.lines().collect();
            let hidden = gic_core::threads::hunk_hidden_chars(&first.diff_hunk);
            let from = hunk.len().saturating_sub(CODE_LINES);
            for (code, hidden) in hunk[from..].iter().zip(&hidden[from..]) {
                // NEX-242: a line with hidden characters has the diff's
                // mark.
                let code = gic_core::text::shown_code(code);
                let mark = if *hidden > 0 {
                    Span::styled(t.icons.hidden, t.notable)
                } else {
                    Span::raw(" ")
                };
                out.push(Line::from(vec![
                    Span::raw("   "),
                    mark,
                    Span::styled(format!(" {code}"), t.muted),
                ]));
            }
        }
        // The chosen thread shows its comments whole; others show the
        // first line and say how much more there is (NEX-55).
        for c in &th.comments {
            let who = super::text::author(c.author_login.as_deref(), c.author_kind, ctx.me);
            let body: Vec<&str> = c.body.trim_end().lines().collect();
            let first = body.first().copied().unwrap_or_default();
            // When GitHub sent it (NEX-318): its age and whether it is new.
            let sent = c.sent_at_ms();
            until = until.min(gic_core::time::age_changes_at(now, sent));
            let new = !new_thread && self.is_new(Some(sent), c.author_login.as_deref());
            // GitHub hid it: say why; its text shows with `b` (NEX-161).
            if c.minimized == Some(true) && !self.full {
                let mut spans = vec![Span::styled(
                    format!("     {who} · {}", ago(now, sent)),
                    t.muted,
                )];
                spans.extend(new_mark(new, t));
                spans.push(Span::styled(
                    format!(": {}", hidden_words(c.minimized_reason.as_deref())),
                    t.muted,
                ));
                out.push(Line::from(spans));
                continue;
            }
            let whole = chosen || self.full;
            // NEX-243: the code blocks with hidden characters, when the
            // comment shows whole; a block on its first line is counted
            // before the row that shows that line.
            let blocks = match self.code.thread_comments.get(&c.db_id) {
                Some(b) if whole => b.as_slice(),
                _ => &[],
            };
            let mut next = 0;
            out.extend(count_rows(blocks, &mut next, 0, 7, t));
            let mut head = vec![Span::raw(format!("     {who} · {}", ago(now, sent)))];
            head.extend(new_mark(new, t));
            head.push(Span::raw(format!(": {}", clean(first))));
            let rest = body.len().saturating_sub(1);
            if rest > 0 && !whole {
                head.push(Span::styled(
                    format!(
                        "  {} +{rest} {}",
                        t.icons.ellipsis,
                        if rest == 1 { "line" } else { "lines" }
                    ),
                    t.muted,
                ));
            }
            out.push(Line::from(head));
            if whole {
                let rest: Vec<(usize, String)> = body
                    .iter()
                    .enumerate()
                    .skip(1)
                    .map(|(i, l)| (i, clean(l)))
                    .collect();
                out.extend(comment_rows(&rest, blocks, &mut next, 7, t));
            }
        }
        // NEX-332: as the conversation's cut line, with the key that
        // opens the PR on GitHub, where the whole thread is. A thread
        // reads its first comments; the conversation its last (NEX-393).
        // The line starts where the comments do.
        if th.comments_total > th.comments.len() as u64 {
            let cut = Line::styled(
                format!(
                    "     the first {} of {} comments · {} opens the PR on GitHub",
                    th.comments.len(),
                    th.comments_total,
                    KEYS[BROWSE].hint
                ),
                t.warn,
            );
            out.extend(super::text::wrap_indented(&cut, cols));
        }
        (out, until)
    }
}

/// What several facts of the view rest on, computed once for a build: the
/// merge state is asked for by five of them, and a PR can have 2,000
/// checks to sort.
struct Known<'a> {
    age: ViewAge,
    verdict: Verdict,
    blockers: Vec<Blocker>,
    /// The newest run of each check, worst first, and how many runs they
    /// replaced (`checks::newest_sorted`). `None`: no detail.
    checks: Option<(Vec<(Outcome, &'a gic_core::cache::CheckRecord)>, usize)>,
}

/// A fact that can wrap: its label, then `text` in rows that start
/// under the text, not under the label.
fn under_label(
    name: &str,
    text: Line<'static>,
    cols: usize,
    t: &crate::Theme,
) -> Vec<Line<'static>> {
    let mut line = text;
    line.spans.insert(0, label(name, t));
    hang(line, cols)
}

/// A fact's parts in rows under its label (NEX-385, NEX-411): rows
/// break between parts, so a part stays whole, and the next row starts
/// with the dot, as in the Journey mockup; a part longer than a row
/// wraps by words. `lead` leads the first row (a label, or spaces).
pub(super) fn labelled_rows(
    lead: Span<'static>,
    parts: Vec<Vec<Span<'static>>>,
    cols: usize,
) -> Vec<Line<'static>> {
    let room = cols.saturating_sub(LABEL_W).max(10);
    let mut rows: Vec<Vec<Span<'static>>> = vec![Vec::new()];
    let mut used = 0;
    for spans in parts.into_iter().filter(|p| !p.is_empty()) {
        let w: usize = spans.iter().map(|s| width(&s.content)).sum();
        if used > 0 && used + 3 + w > room {
            rows.push(vec![Span::raw("· ")]);
            used = 2;
        } else if used > 0 {
            rows.last_mut()
                .expect("one row at least")
                .push(Span::raw(" · "));
            used += 3;
        }
        rows.last_mut().expect("one row at least").extend(spans);
        used += w;
    }
    let mut lead = Some(lead);
    let mut out = Vec::new();
    for row in rows.into_iter().filter(|r| !r.is_empty()) {
        for mut l in wrap_fact(&Line::from(row), room) {
            let first = lead
                .take()
                .unwrap_or_else(|| Span::raw(" ".repeat(LABEL_W)));
            l.spans.insert(0, first);
            out.push(l);
        }
    }
    out
}

/// A journey's track (NEX-385; the issue view's too, NEX-423): from
/// `start` to `until` (`span`), a mark per stage at its place in time,
/// behind `lead`. `waits`: the last mark is now and what leads to it has
/// not happened yet (the rule before it is `not_yet`); `open`: the track
/// runs on to its end.
pub(super) fn journey_track(
    lead: Span<'static>,
    marks: &[(i64, (&'static str, ratatui::style::Style))],
    (start, until): (i64, i64),
    (waits, open): (bool, bool),
    cols: usize,
    t: &crate::Theme,
) -> Line<'static> {
    let cells = cols.saturating_sub(10).clamp(8, 48);
    let times: Vec<i64> = marks.iter().map(|(at, _)| *at).collect();
    let at = gic_core::life::places(&times, start, until, cells);
    let mut track = vec![lead];
    let mut x = 0;
    let n = marks.len();
    for (i, ((_, (g, style)), &place)) in marks.iter().zip(&at).enumerate() {
        if place > x {
            let rule = if waits && i + 1 == n {
                t.icons.not_yet
            } else {
                t.icons.rule
            };
            track.push(Span::styled(rule.repeat(place - x), t.faint));
        }
        track.push(Span::styled(*g, *style));
        x = place + 1;
    }
    if open && cells > x {
        track.push(Span::styled(t.icons.rule.repeat(cells - x), t.faint));
    }
    Line::from(track)
}

/// A journey's wait in its largest unit, as ages are; under a minute in
/// seconds (NEX-385).
pub(super) fn wait_span(ms: i64) -> String {
    match ms {
        ms if ms < 60_000 => crate::format::duration(ms),
        ms => crate::format::age(ms, 0),
    }
}

/// A line too wide for `cols` in rows that start under its text: its
/// first span (a fact's label, a section's head) leads the first row,
/// spaces as wide the others; a line of one span hangs under its own
/// indent. The facts column wraps lines that one column did not
/// (NEX-294).
pub(super) fn hang(mut line: Line<'static>, cols: usize) -> Vec<Line<'static>> {
    if line_width(&line) <= cols {
        return super::text::plain_spaces(vec![line]);
    }
    let lead_w = line.spans.first().map_or(0, span_width);
    if line.spans.len() < 2 || lead_w * 2 >= cols {
        return super::text::plain_spaces(super::text::wrap_indented(&line, cols));
    }
    let lead = line.spans.remove(0);
    wrap_fact(&line, cols - lead_w)
        .into_iter()
        .enumerate()
        .map(|(i, mut row)| {
            let lead = match i {
                0 => lead.clone(),
                _ => Span::raw(" ".repeat(lead_w)),
            };
            row.spans.insert(0, lead);
            row
        })
        .collect()
}

/// "showing 100 of 150 threads", when not all are shown.
fn cut(shown: usize, total: u64, what: &str, t: &crate::theme::Theme) -> Option<Line<'static>> {
    (total > shown as u64)
        .then(|| Line::styled(format!("   showing {shown} of {total} {what}"), t.warn))
}

/// `+74 −16 in 5 files`, in the diff's tones.
fn size_spans(s: gic_core::cache::Size, t: &crate::Theme) -> Vec<Span<'static>> {
    let files = if s.changed_files == 1 { "" } else { "s" };
    vec![
        Span::styled(format!("+{}", s.additions), t.added),
        Span::raw(" "),
        Span::styled(format!("{}{}", t.icons.minus, s.deletions), t.removed),
        Span::raw(format!(" in {} file{files}", s.changed_files)),
    ]
}

/// The open PRs on its base that change the same files (NEX-173), short:
/// `1 file shared with #4815`. `cut_said`: the fact says already that
/// only its first files were read.
fn shared_parts(
    o: &gic_core::overlap::ForPr,
    cut_said: bool,
    t: &crate::Theme,
) -> Vec<Vec<Span<'static>>> {
    let mut parts = Vec::new();
    match o.with.as_slice() {
        [] => {}
        [(pr, paths)] => parts.push(vec![Span::styled(
            format!(
                "{} shared with #{}",
                count(paths.len(), "file"),
                pr.pr_ref.number
            ),
            t.notable,
        )]),
        all => {
            let mut words: Vec<String> = (all.iter().take(SHARED_SHOWN))
                .map(|(pr, paths)| {
                    format!("#{} ({})", pr.pr_ref.number, count(paths.len(), "file"))
                })
                .collect();
            let more = all.len().saturating_sub(words.len());
            if more > 0 {
                words.push(format!("{more} more"));
            }
            parts.push(vec![Span::styled(
                format!("files shared with {}", words.join(", ")),
                t.notable,
            )]);
        }
    }
    if !o.complete && !cut_said {
        parts.push(vec![Span::styled("only its first files compared", t.warn)]);
    }
    if o.not_known > 0 {
        let words = format!("files of {} not known", count(o.not_known, "open PR"));
        parts.push(vec![Span::styled(words, t.warn)]);
    }
    parts
}

/// `1 file`, `2 files`; `1 new reply`, `2 new replies`.
pub(super) fn count(n: usize, what: &str) -> String {
    match (n, what.strip_suffix('y')) {
        (1, _) => format!("1 {what}"),
        (_, Some(stem)) => format!("{n} {stem}ies"),
        _ => format!("{n} {what}s"),
    }
}

/// One row under REVIEWS (NEX-294).
struct ReviewRow {
    who: String,
    state: String,
    mark: (&'static str, ratatui::style::Style),
    when: String,
    /// Submitted after the last visit (NEX-315).
    new: bool,
}

/// A review's glyph and tone by its state as GitHub gives it: an
/// approval and a change request in their tones; a comment, a dismissed
/// or a pending review muted; a state gic does not know `?`.
fn review_mark(state: &str, t: &crate::Theme) -> (&'static str, ratatui::style::Style) {
    match state {
        "APPROVED" => (t.icons.ok, t.good),
        "CHANGES_REQUESTED" => (t.icons.bad, t.alert),
        "COMMENTED" | "DISMISSED" => (t.icons.none, t.muted),
        "PENDING" => (t.icons.expected, t.muted),
        _ => (t.icons.unknown, t.muted),
    }
}

/// The text of a review, cleaned: its first lines, each cut to a length,
/// so a long review costs the frame little. Nothing for an empty text.
/// `code`: its code blocks with hidden characters (NEX-243), counted and
/// marked on the lines shown.
fn review_text(
    r: &ReviewRecord,
    code: &[HiddenCode],
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    let Some(body) = r.body.as_deref().filter(|b| !b.trim().is_empty()) else {
        return Vec::new();
    };
    let lines: Vec<(usize, &str)> = body
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .collect();
    let short = |l: &str| {
        let mut chars = l.trim_end().chars();
        let head: String = chars.by_ref().take(REVIEW_LINE_CHARS).collect();
        let more = if chars.next().is_some() {
            t.icons.ellipsis
        } else {
            ""
        };
        format!("{}{more}", clean(&head))
    };
    // Under the reviewer's name in its row (NEX-294).
    let mut next = 0;
    let shown: Vec<(usize, String)> = lines
        .iter()
        .take(REVIEW_LINES)
        .map(|&(i, l)| (i, short(l)))
        .collect();
    let mut out = comment_rows(&shown, code, &mut next, 5, t);
    let rest = lines.len().saturating_sub(REVIEW_LINES);
    if rest > 0 {
        out.push(Line::styled(
            format!(
                "     {} +{rest} {}",
                t.icons.ellipsis,
                if rest == 1 { "line" } else { "lines" }
            ),
            t.muted,
        ));
    }
    out
}

/// Lines of a review's text shown, and the characters of each.
const REVIEW_LINES: usize = 5;
const REVIEW_LINE_CHARS: usize = 160;

/// Newest commits and files listed under SINCE YOUR REVIEW.
const COMMIT_LINES: usize = 5;
const FILE_LINES: usize = 10;

/// Lines of code shown above an open thread.
const CODE_LINES: usize = 3;

/// Rows of the description shown before `b` (founder, NEX-161).
pub(super) const FOLD_ROWS: usize = 12;

/// Why GitHub hid a comment, in words: `hidden (off topic)`.
pub(super) fn hidden_words(reason: Option<&str>) -> String {
    match reason.map(|r| clean(r).to_lowercase().replace('_', " ")) {
        Some(r) if !r.trim().is_empty() => format!("hidden ({r})"),
        _ => "hidden".to_owned(),
    }
}

/// The new mark (NEX-315): ` · new` in the tone of what is new, after
/// the age of what came since the last visit, as `:next` says
/// `changed since you looked`. A word, so it reads without colour and in
/// ascii; the open thread's `◉` is not a new mark.
pub(super) fn new_mark(new: bool, t: &crate::theme::Theme) -> Option<Span<'static>> {
    new.then(|| Span::styled(" · new", t.new))
}

/// A comment's lines that are not blank, each with its place in the
/// body (NEX-243).
fn comment_lines(c: &ConversationComment) -> Vec<(usize, &str)> {
    c.body
        .lines()
        .map(str::trim_end)
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .collect()
}

/// One comment of the conversation: its first line and how much more,
/// or with `full` its first line, and the rest from `comment_rest`. A
/// hidden one says why, its text only with `full`. Only these rows say
/// the age: a new age builds them again, not the rest (NEX-151).
/// `code`: its code blocks with hidden characters (NEX-243), shown with
/// `full`.
/// `when`: its age, as `ago` gives it. `new`: it came after the last
/// visit (NEX-315), said after its age.
fn comment_head(
    c: &ConversationComment,
    code: &[HiddenCode],
    full: bool,
    when: &str,
    new: bool,
    me: Option<&str>,
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    let who = super::text::author(c.author_login.as_deref(), c.author_kind, me);
    let lines = comment_lines(c);
    if c.minimized && !full {
        let mut head = vec![Span::styled(format!("   {who} · {when}"), t.muted)];
        head.extend(new_mark(new, t));
        head.push(Span::styled(
            format!(": {}", hidden_words(c.minimized_reason.as_deref())),
            t.muted,
        ));
        return vec![Line::from(head)];
    }
    let (at, first) = lines.first().copied().unwrap_or_default();
    let code = if full { code } else { &[] };
    let mut next = 0;
    let mut out = count_rows(code, &mut next, at, 5, t);
    let mut head = vec![Span::raw(format!("   {who} · {when}"))];
    head.extend(new_mark(new, t));
    head.push(Span::raw(": "));
    if c.minimized {
        head.push(Span::styled(
            format!("{} · ", hidden_words(c.minimized_reason.as_deref())),
            t.muted,
        ));
    }
    head.push(Span::raw(clean(first)));
    let rest = lines.len().saturating_sub(1);
    if rest > 0 && !full {
        head.push(Span::styled(
            format!(
                "  {} +{rest} {}",
                t.icons.ellipsis,
                if rest == 1 { "line" } else { "lines" }
            ),
            t.muted,
        ));
    }
    out.push(Line::from(head));
    out
}

/// With `full`, a comment's lines after its first (`comment_head`);
/// else nothing.
fn comment_rest(
    c: &ConversationComment,
    code: &[HiddenCode],
    full: bool,
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    if !full {
        return Vec::new();
    }
    let lines = comment_lines(c);
    let at = lines.first().map_or(0, |&(i, _)| i);
    // The head counted the code blocks up to its line.
    let mut next = code.iter().take_while(|b| b.start <= at).count();
    let rest: Vec<(usize, String)> = lines.iter().skip(1).map(|&(i, l)| (i, clean(l))).collect();
    comment_rows(&rest, code, &mut next, 5, t)
}

/// The rows that count the hidden characters of each code block in
/// `blocks` (NEX-243), from `*next`, that starts at or before body line
/// `upto`; louder for a suggestion: GitHub commits its text as it is.
/// The mark sits two cells before a text `indent` cells in.
fn count_rows(
    blocks: &[HiddenCode],
    next: &mut usize,
    upto: usize,
    indent: usize,
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    let pad = " ".repeat(indent.saturating_sub(2));
    let mut out = Vec::new();
    while let Some(b) = blocks.get(*next).filter(|b| b.start <= upto) {
        let look = if b.suggestion {
            t.notable.add_modifier(ratatui::style::Modifier::BOLD)
        } else {
            t.notable
        };
        out.push(Line::from(vec![
            Span::raw(pad.clone()),
            Span::styled(t.icons.hidden, t.notable),
            Span::raw(" "),
            Span::styled(b.words(), look),
        ]));
        *next += 1;
    }
    out
}

/// A comment's text lines, `indent` cells in, each with its place in the
/// body and its text as shown (NEX-243): before each code block with
/// hidden characters (`blocks`, from `*next`) a row counts them
/// (`count_rows`), and each line that held some has the diff's mark two
/// cells before its text.
fn comment_rows(
    lines: &[(usize, String)],
    blocks: &[HiddenCode],
    next: &mut usize,
    indent: usize,
    t: &crate::theme::Theme,
) -> Vec<Line<'static>> {
    let pad = " ".repeat(indent.saturating_sub(2));
    let mut out = Vec::with_capacity(lines.len());
    for (i, text) in lines {
        out.extend(count_rows(blocks, next, *i, indent, t));
        // Blocks do not overlap: only the last one begun can hold it.
        out.push(if blocks[..*next].last().is_some_and(|b| b.on(*i) > 0) {
            Line::from(vec![
                Span::raw(pad.clone()),
                Span::styled(t.icons.hidden, t.notable),
                Span::raw(format!(" {text}")),
            ])
        } else {
            Line::raw(format!("{}{text}", " ".repeat(indent)))
        });
    }
    out
}

/// Where a thread sits: its file and line, cleaned (`src/a.rs:12`). An
/// outdated thread gives the line it was made on.
fn place(th: &ThreadRecord) -> String {
    th.place()
}

/// Whether a view offers write `kind` on `pr`: the PR view and the diff
/// use one rule (NEX-231). A review, the draft switch, a review request
/// and a merge are for open PRs only; GitHub takes comments on closed and
/// merged PRs, and a closed PR can be reopened. It takes no approval and
/// no change request from a PR's own author (`me`, `None`: not known).
pub(super) fn offered(kind: WriteKind, pr: &PrSummary, me: Option<&str>) -> bool {
    match kind {
        WriteKind::Approve | WriteKind::RequestChanges => pr.state == PrState::Open && !own(pr, me),
        WriteKind::Draft | WriteKind::Ready | WriteKind::RequestReview | WriteKind::Merge => {
            pr.state == PrState::Open
        }
        WriteKind::Close | WriteKind::Reopen => pr.state != PrState::Merged,
        WriteKind::Comment
        | WriteKind::LineComment
        | WriteKind::Reply
        | WriteKind::Resolve
        | WriteKind::Unresolve => true,
    }
}

/// Whether `me` opened `pr`.
pub(super) fn own(pr: &PrSummary, me: Option<&str>) -> bool {
    super::text::is_me(pr.author_login.as_deref(), pr.author_kind, me)
}

/// Ask the session to prepare write `kind` on `pr` (ADR 0019): the PR
/// view and the diff send the same command (NEX-231). `node_id` is the
/// PR's host ID, `None` until its detail is read; `seen_head` is the head
/// the user saw, so the dialog says when the PR moved since (NEX-60).
pub(super) fn prepare(
    pr: &PrSummary,
    node_id: Option<&str>,
    kind: WriteKind,
    thread: Option<String>,
    place: Option<Place>,
    seen_head: Option<String>,
) -> Action {
    let Some(node_id) = node_id else {
        return Action::None;
    };
    let target = WriteTarget {
        pr: pr.id.clone(),
        pr_ref: pr.pr_ref.clone(),
        node_id: node_id.to_owned(),
        thread,
        place,
        seen_head,
    };
    Action::Send(Command::Prepare { target, kind })
}

/// A thread in the outline: its place, who started it, how many replies,
/// and what state it is in.
fn outline_row(
    th: &ThreadRecord,
    waits: Option<bool>,
    me: Option<&str>,
    t: &crate::theme::Theme,
) -> Line<'static> {
    let first = th.comments.first();
    let who = first.map_or_else(
        || gic_core::text::UNKNOWN_AUTHOR.to_owned(),
        |c| super::text::author(c.author_login.as_deref(), c.author_kind, me),
    );
    let replies = th.comments_total.saturating_sub(1) as usize;
    let mut badges = Vec::new();
    if th.is_outdated {
        badges.push("outdated".to_owned());
    }
    if let Some(c) = first.filter(|c| c.minimized == Some(true)) {
        badges.push(hidden_words(c.minimized_reason.as_deref()));
    }
    let (glyph, style) = if th.is_resolved {
        badges.push("resolved".to_owned());
        (t.icons.ok, t.muted)
    } else {
        (t.icons.pending, t.pending)
    };
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(glyph, style),
        Span::raw(format!(
            " {} · {who} · {}",
            place(th),
            count(replies, "reply")
        )),
    ];
    if !badges.is_empty() {
        spans.push(Span::styled(format!(" · {}", badges.join(" · ")), t.muted));
    }
    if waits == Some(true) {
        spans.push(Span::styled(" · waiting on you", t.notable));
    }
    Line::from(spans)
}

impl Component for PrDetailView {
    fn take_message(&mut self) -> Option<super::status::Message> {
        self.note.take()
    }

    /// The merge key's note: the Merge line's verdict (NEX-257).
    fn note(&self, index: usize) -> Option<super::ActionNote> {
        (index == MERGE && self.drift_list.is_none())
            .then(|| super::merge_note(&self.pr, self.detail.as_ref()))
            .flatten()
    }

    fn name(&self) -> &'static str {
        // The `B` list has the keys (#843): its own help.
        if self.drift_list.is_some() {
            return super::drift::NAME;
        }
        NAME
    }

    /// The `B` list shows each PR's author (#843): `?` says what a bot's
    /// mark is.
    fn has_authors(&self) -> bool {
        self.drift_list.is_some()
    }

    /// The wait label's next step, while the description or the detail
    /// is on its way (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, theme: &crate::theme::Theme) -> Option<i64> {
        let waits = self.body.is_none() || (self.detail.is_none() && self.detail_error.is_none());
        let label = (waits && !self.missing)
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        // A frame when the detail on screen counts as seen (NEX-315).
        let seen = self
            .dwell
            .borrow()
            .as_ref()
            .filter(|d| !d.done)
            .map(|d| d.since_ms + super::diff::SEEN_AFTER_MS);
        let tint = self.tint_step(now_ms, theme);
        label.into_iter().chain(seen).chain(tint).min()
    }

    /// The time away was not on screen: the detail counts as seen only
    /// after it stayed again (NEX-315).
    fn came_back(&mut self) {
        self.dwell.replace(None);
    }

    /// Back after a leave (`]`, `-`) is a new visit, as a new open is:
    /// the leave saved this one (`saves`), so the visit to mark from is
    /// the session's next answer, not one from before that save
    /// (NEX-354).
    fn revived(&mut self, left: u64) {
        // What a read changed is marked for the visit it came in.
        self.tints.clear();
        self.changed();
        self.opened = None;
        self.left_before = left;
        self.count_news();
        self.threads_generation = self.threads_generation.wrapping_add(1);
    }

    /// How fresh the checks and reviews are (NEX-157): "updating" while
    /// the detail read runs, STALE after two missed polls, red when the
    /// last read failed.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        self.fresh().line(ctx)
    }

    /// NEX-291: the PR's state, its CI as the facts below say it, and
    /// when it last changed.
    fn facts(&self, ctx: &Ctx<'_>) -> Vec<Fact> {
        let p = &self.pr;
        let ci = match p.details.as_ref().map(|d| (d.ci(ctx.now_ms), d.runs)) {
            Some((gic_core::ci::CiNow::Known(state), runs)) => row_ci_word(state, runs).to_owned(),
            _ => NOT_KNOWN.to_owned(),
        };
        vec![
            Fact::new("state", state_words(p).to_owned()),
            Fact::new("CI", ci),
            Fact::new("updated", ago(ctx.now_ms, p.updated_at_ms)),
        ]
    }

    /// The PR's number alone (NEX-282): its header names the repo.
    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::of_pr("", &self.pr.id))
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        Some(&self.pr)
    }

    fn thread_place(&self, pr: &gic_proto::PrId, thread: &str) -> Option<String> {
        let d = self.detail.as_ref().filter(|_| *pr == self.pr.id)?;
        d.threads.iter().find(|th| th.node_id == thread).map(place)
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Open(self.pr.id.clone()))
    }

    /// The visit (NEX-315): the newest detail drawn. A view that drew
    /// none saves nothing, so the next visit marks from the one before.
    fn saves(&self) -> Option<Command> {
        Some(Command::LeftPr {
            id: self.pr.id.clone(),
            data_ms: self.seen_data.get()?,
            head: self.seen_head.borrow().clone(),
        })
    }

    /// Its PR's updates reach it while hidden; the app opens the PR
    /// again when a view of another PR left (`App::came_back_to`).
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn subject(&self) -> Subject<'_> {
        Subject {
            landing: self.landing.as_ref(),
            detail: self.detail.as_ref(),
            ..Subject::of_pr(&self.pr)
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        // While the `B` list is open it takes the keys: its table is the
        // one `?` and the header read (#843, doc 73 rule 7).
        if self.drift_list.is_some() {
            return super::drift::KEYS;
        }
        // My own PR that can merge: the merge is what it waits for.
        if self.mergeable_mine { &MINE } else { KEYS }
    }

    /// `v` and `X` on my own PR say why GitHub takes neither.
    fn answers(&self, index: usize) -> bool {
        self.drift_list.is_none()
            && matches!(index, APPROVE | CHANGES)
            && self.node_id.is_some()
            && self.pr.state == PrState::Open
            && own(&self.pr, self.me.as_deref())
    }

    fn available(&self, index: usize) -> bool {
        if self.drift_list.is_some() {
            return true;
        }
        let loaded = self.node_id.is_some();
        let threads = self.threads().len();
        let offered = |kind| loaded && offered(kind, &self.pr, self.me.as_deref());
        match index {
            APPROVE => offered(WriteKind::Approve),
            CHANGES => offered(WriteKind::RequestChanges),
            DRAFT => offered(WriteKind::Draft),
            REREQUEST => offered(WriteKind::RequestReview),
            MERGE => offered(WriteKind::Merge),
            CLOSE => offered(WriteKind::Close),
            COMMENT => offered(WriteKind::Comment),
            // Somewhere to go: another open thread, or one from a
            // resolved thread.
            THREAD => {
                let open = self.open_threads();
                open > 1 || (open == 1 && self.thread >= open)
            }
            ANY_THREAD => threads > 1,
            OUTLINE => threads > 0,
            // With no thread, Enter opens the diff, as `d` (NEX-271).
            GOTO => true,
            REPLY | RESOLVE => loaded && threads > 0,
            BASE_MOVED => !self.drift_rows().is_empty(),
            ISSUE => self.fixes.as_ref().is_some_and(|f| !f.is_empty()),
            DIFF_SINCE => self.diff_since(),
            _ => true,
        }
    }

    fn typing(&self) -> bool {
        self.outline.is_some() || self.drift_list.as_ref().is_some_and(|l| l.typing())
    }

    fn typing_hints(&self) -> Option<&'static [Entry]> {
        self.drift_list.as_ref().and_then(|l| l.typing_hints())
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if let Some(picker) = self.issue_picker.as_mut() {
            let done = picker.key(key);
            if done.is_some() {
                self.issue_picker = None;
            }
            return done.unwrap_or(Action::Consumed);
        }
        if self.outline.is_some() {
            return self.outline_key(key);
        }
        if self.drift_list.is_some() {
            return self.drift_key(key);
        }
        crate::keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if let Some(o) = self.outline.as_mut() {
            o.paste(text);
            return Action::Consumed;
        }
        if let Some(mut list) = self.drift_list.take() {
            list.paste(text, self.drift_rows());
            self.drift_list = Some(list);
            return Action::Consumed;
        }
        Action::None
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        // An entry of the `B` list's table (`keymap`), run from `?`.
        if self.drift_list.is_some() {
            return self.drift_key(key);
        }
        let scroll = self.scroll.get();
        match index {
            SCROLL if matches!(key.code, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll.set(scroll.saturating_sub(1));
            }
            SCROLL => self
                .scroll
                .set(scroll.saturating_add(1).min(self.max_scroll.get())),
            // A page keeps one row of the last one in sight.
            PAGE if matches!(key.code, KeyCode::PageUp | KeyCode::Char('u')) => {
                self.scroll.set(scroll.saturating_sub(self.page()));
            }
            PAGE => self.scroll.set(
                scroll
                    .saturating_add(self.page())
                    .min(self.max_scroll.get()),
            ),
            ENDS if matches!(key.code, KeyCode::Char('g') | KeyCode::Home) => self.scroll.set(0),
            ENDS => self.scroll.set(self.max_scroll.get()),
            // Sync the list and fetch this PR's detail now.
            SYNC => return Action::Send(Command::Refresh),
            APPROVE => return self.prepare(WriteKind::Approve),
            CHANGES => return self.prepare(WriteKind::RequestChanges),
            COMMENT => return self.prepare(WriteKind::Comment),
            DRAFT if self.pr.is_draft => return self.prepare(WriteKind::Ready),
            DRAFT => return self.prepare(WriteKind::Draft),
            REREQUEST => return self.prepare(WriteKind::RequestReview),
            MERGE => return self.prepare(WriteKind::Merge),
            CLOSE if self.pr.state == gic_proto::PrState::Open => {
                return self.prepare(WriteKind::Close);
            }
            CLOSE => return self.prepare(WriteKind::Reopen),
            ISSUE => {
                self.note = Some(super::status::Message::info(crate::keys::I_GOES));
                let items = self
                    .fixes
                    .iter()
                    .flat_map(|f| f.iter())
                    .map(|c| {
                        super::issue::Closes::new(
                            &c.repo,
                            c.number,
                            c.issue.clone(),
                            &self.pr.pr_ref.full_name,
                        )
                    })
                    .collect();
                return match super::issue::IssuePicker::open(items) {
                    Ok(action) => action,
                    Err(picker) => {
                        self.issue_picker = Some(picker);
                        Action::Consumed
                    }
                };
            }
            // Open threads come first in the view's order: `n` and `N`
            // go round them only (NEX-161).
            THREAD => {
                let n = self.open_threads().max(1);
                let back = key.code == KeyCode::Char('N');
                self.thread = match (self.thread < n, back) {
                    (true, true) => (self.thread + n - 1) % n,
                    (true, false) => (self.thread + 1) % n,
                    (false, true) => n - 1,
                    (false, false) => 0,
                };
                self.picked = true;
                self.follow.set(true);
            }
            ANY_THREAD => {
                let n = self.threads().len().max(1);
                self.thread = if key.code == KeyCode::Char('p') {
                    (self.thread + n - 1) % n
                } else {
                    (self.thread + 1) % n
                };
                self.picked = true;
                self.follow.set(true);
            }
            OUTLINE => {
                // The thread it last had chosen (NEX-246).
                let at = self
                    .outline_memory
                    .find(self.threads().iter().map(|th| th.node_id.as_str()))
                    .unwrap_or(0);
                self.outline = Some(Filter::at(Choice::at(at)));
            }
            GOTO => return self.diff_at_thread(),
            // The PR it last had chosen (keep-position rule).
            BASE_MOVED => {
                let at = self
                    .drift_memory
                    .find(self.drift_rows().iter().map(|p| p.number))
                    .unwrap_or(0);
                self.drift_list = Some(super::drift::List::at(at));
            }
            FULL => {
                // Each thread keeps its rows for both states.
                self.full = !self.full;
                self.changed();
            }
            REPLY => return self.prepare(WriteKind::Reply),
            BROWSE => {
                return Action::Send(Command::Browse(Page::Pr {
                    repo: self.pr.pr_ref.full_name.clone(),
                    number: self.pr.pr_ref.number,
                    files: false,
                }));
            }
            CI => return Action::Ci(Box::new(self.pr.clone())),
            TREE => {
                return Action::Push(Box::new(
                    super::xray::XrayView::new(
                        self.pr.clone(),
                        self.detail.as_ref().map(|d| (d, &self.code)),
                    )
                    .with_node_id(self.node_id.clone()),
                ));
            }
            DIFF => return Action::Push(Box::new(self.diff())),
            DIFF_SINCE => return Action::Push(Box::new(self.diff().since_review())),
            RESOLVE => {
                let resolved = self
                    .threads()
                    .get(self.thread)
                    .is_some_and(|th| th.is_resolved);
                return self.prepare(if resolved {
                    WriteKind::Unresolve
                } else {
                    WriteKind::Resolve
                });
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        self.changed();
        match event {
            Update::Account { label, .. } => {
                self.me = Some(super::text::login_of(label).to_owned());
            }
            Update::PrFixes { id, issues } if *id == self.pr.id => {
                self.fixes = Some(issues.clone());
            }
            Update::Pr(view) if view.summary.id == self.pr.id => {
                let old_pr = std::mem::replace(&mut self.pr, view.summary.clone());
                self.node_id = Some(view.node_id.clone());
                self.since_review = view.since_review.clone();
                let old_landing = std::mem::replace(&mut self.landing, view.landing.clone());
                self.overlap = view.overlap.clone();
                // The open list stays on its PR, not its place: a new read
                // sorts the rows again (keep-position rule, review of #580).
                let chosen = self.drift_list.as_ref().and_then(|l| {
                    let rows = self.drift_rows();
                    l.chosen(rows).map(|i| rows[i].number)
                });
                self.drift = view.drift.clone();
                self.standing = view.standing.clone();
                self.checked = view.checked.clone();
                self.main_ci_time = view.main_ci_time.clone();
                self.review_wait = view.review_wait.clone();
                if self.drift_rows().is_empty() {
                    self.drift_list = None;
                } else if let Some(mut list) = self.drift_list.take() {
                    // The filter reads the new rows too (NEX-411).
                    list.refresh(self.drift_rows(), chosen);
                    self.drift_list = Some(list);
                }
                if view.files.is_some() {
                    self.files_error = None;
                }
                if self.body.as_deref() != Some(view.body.as_str()) {
                    self.body_rows.replace([None, None]);
                }
                self.body = Some(view.body.clone());
                self.doc = Some(view.doc.clone());
                self.code = view.code.clone();
                // A newer snapshot clears an old failure; the same one does not.
                if view.detail.as_ref().map(|d| d.fetched_at_ms)
                    != self.detail.as_ref().map(|d| d.fetched_at_ms)
                {
                    self.detail_error = None;
                }
                // A thread the user chose stays chosen, not its place: a
                // resolve moves the thread down the order (NEX-200). The
                // default choice keeps its place, and the view never
                // scrolls to a thread the user did not choose.
                let chosen = self
                    .threads()
                    .get(self.thread)
                    .filter(|_| self.picked)
                    .map(|th| th.node_id.clone());
                let old_detail = std::mem::replace(&mut self.detail, view.detail.clone());
                if self.loaded {
                    self.note_changes(PrRead {
                        pr: &old_pr,
                        detail: old_detail.as_ref(),
                        landing: old_landing.as_ref(),
                    });
                }
                self.loaded = true;
                self.detail_data = self.detail.as_ref().map(gic_core::seen::data_of);
                self.count_news();
                self.thread_order = thread_order(self.detail.as_ref());
                self.threads_generation = self.threads_generation.wrapping_add(1);
                self.missing = false;
                let threads = self.threads();
                // Threads can come and go: keep the choice on one that exists.
                let thread = chosen
                    .and_then(|id| threads.iter().position(|th| th.node_id == id))
                    .unwrap_or_else(|| self.thread.min(threads.len().saturating_sub(1)));
                // A moved thread takes the view with it, so the marker
                // stays in sight.
                if thread != self.thread {
                    self.follow.set(true);
                }
                self.thread = thread;
            }
            Update::DetailFailed { id, message, .. } if *id == self.pr.id => {
                self.detail_error = Some(message.clone());
            }
            Update::PrMissing(id) if *id == self.pr.id => self.missing = true,
            // The first answer is this visit's: a later one (Back to the
            // view) comes after this visit's own save would (NEX-315).
            // Review of #468: an answer to an open from before this
            // view's own (`left` below `left_before`) is from before a
            // save, and stale.
            Update::PrOpened { id, opened, left }
                if *id == self.pr.id && self.opened.is_none() && *left >= self.left_before =>
            {
                self.opened = Some(opened.clone());
                self.count_news();
                self.threads_generation = self.threads_generation.wrapping_add(1);
            }
            Update::FilesFailed { id, message } if *id == self.pr.id => {
                self.files_error = Some(message.clone());
            }
            Update::Reading(r) => self.reading = r.pr.as_ref() == Some(&self.pr.id),
            // A fresher list row for this PR replaces the fields (not the body).
            Update::Section(v) => {
                if let Some(fresh) = v.prs.iter().find(|p| p.id == self.pr.id) {
                    let old = std::mem::replace(&mut self.pr, fresh.clone());
                    if self.loaded {
                        // The same detail on both sides: only the row's
                        // facts can change.
                        let read = |pr| PrRead {
                            pr,
                            detail: self.detail.as_ref(),
                            landing: self.landing.as_ref(),
                        };
                        let changed = changes::pr(
                            read(&old),
                            read(&self.pr),
                            self.now_ms.get(),
                            &mut self.merges,
                        );
                        for (fact, change) in changed {
                            self.tints
                                .insert(fact, (change, std::cell::Cell::new(None)));
                        }
                    }
                }
            }
            _ => {}
        }
        self.mergeable_mine = own(&self.pr, self.me.as_deref())
            && super::follow::approval(
                &self.pr,
                Some(&gic_core::merge::of(&self.pr, self.detail.as_ref()).0),
            ) == super::follow::Approval::Ready;
    }

    /// One column below `TWO_COLUMNS_FROM`; from it, the title over two
    /// columns (NEX-294). One scroll moves both columns: `j`/`k`, pages
    /// and `g`/`G` reach the end of the longer one, and each column
    /// stops once its last row is on screen. The thread keys and Enter
    /// act on the text column's threads, as in one column.
    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        self.now_ms.set(ctx.now_ms);
        self.start_tints(ctx.now_ms);
        let cols = usize::from(area.width.max(1));
        let c = Columns::of(cols);
        // A resize across the threshold keeps the place: `scroll` alone
        // means another row in the other layout. Rare, so the old layout
        // is built again only then, and first: the caches hold the new.
        let from = self
            .drawn_cols
            .replace(Some(cols))
            .filter(|was| Columns::of(*was).two() != c.two())
            .map(|was| self.head_rows(ctx, was));
        let page = self.head_rows(ctx, cols);
        if let Some(from) = from {
            let row = same_place(
                &from,
                &page,
                usize::from(self.scroll.get()),
                usize::from(area.height),
            );
            self.scroll.set(u16::try_from(row).unwrap_or(u16::MAX));
        }
        let pinned = u16::try_from(page.len(Col::Over))
            .unwrap_or(u16::MAX)
            .min(area.height);
        let over: Vec<Line<'static>> = page.rows(Col::Over).cloned().collect();
        frame.render_widget(
            Paragraph::new(over),
            Rect {
                height: pinned,
                ..area
            },
        );
        let body = Rect {
            y: area.y + pinned,
            height: area.height - pinned,
            ..area
        };
        let height = usize::from(body.height);
        let text_max = page.len(Col::Text).saturating_sub(height);
        let facts_max = page.len(Col::Facts).saturating_sub(height);
        let max = u16::try_from(text_max.max(facts_max)).unwrap_or(u16::MAX);
        self.max_scroll.set(max);
        self.height.set(body.height);
        if self.follow.take()
            && let Some(row) = page.thread_row
        {
            // The chosen thread near the top, one row of context above.
            self.scroll
                .set(u16::try_from(row.saturating_sub(1)).unwrap_or(u16::MAX));
        }
        // Less content or a taller screen: keys move from what is shown.
        self.scroll.set(self.scroll.get().min(max));
        let scroll = usize::from(self.scroll.get());
        let text_top = scroll.min(text_max);
        let text_area = if c.two() {
            let cells = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
            let shown: Vec<Line<'static>> = page
                .rows(Col::Facts)
                .skip(scroll.min(facts_max))
                .take(height)
                .cloned()
                .collect();
            frame.render_widget(
                Paragraph::new(shown),
                Rect {
                    width: cells(c.facts),
                    ..body
                },
            );
            // The rule between the columns, as the list's preview has.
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
        self.dwell_on(ctx.now_ms);
        // Only the rows on screen are built into the frame.
        let visible: Vec<Line<'static>> = page
            .rows(Col::Text)
            .skip(text_top)
            .take(height)
            .cloned()
            .collect();
        frame.render_widget(Paragraph::new(visible), text_area);
        // The chosen thread's first row, when it is on screen (NEX-85).
        if let Some(row) = page.thread_row.and_then(|r| r.checked_sub(text_top)) {
            ctx.select_row(text_area, row);
        }
        if let Some(o) = &self.outline {
            self.render_outline(frame, area, ctx, o);
        }
        if let (Some(list), Some(gic_core::drift::Drift::Read(m))) = (&self.drift_list, &self.drift)
        {
            list.render(frame, area, ctx, m);
        }
        if let Some(picker) = &self.issue_picker {
            picker.render(frame, area, ctx);
        }
        // The PR's ref links to it (NEX-84).
        ctx.link(
            area,
            self.pr.pr_ref.to_string(),
            Page::Pr {
                repo: self.pr.pr_ref.full_name.clone(),
                number: self.pr.pr_ref.number,
                files: false,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    /// NEX-263: at most `SPLIT_GLYPHS` glyphs per group, then a count; no
    /// line when the kinds are not known or no one said anything.
    #[test]
    fn the_split_line_caps_its_glyphs_and_needs_known_kinds() {
        let t = crate::Theme::new(gic_core::config::IconSet::Unicode, false);
        let o = |approved, bots| Opinions {
            approved,
            changes_requested: 0,
            bots,
        };
        let none = Some(gic_core::review::Bots {
            approved: 0,
            changes_requested: 0,
        });
        let line = split_line(Some(o(10, none)), &t).expect("a line");
        assert_eq!(text(&line).trim(), "people ✓ ✓ ✓ ✓ ✓ ✓ ✓ ✓ +2");
        assert!(
            split_line(Some(o(2, None)), &t).is_none(),
            "kinds not known"
        );
        assert!(split_line(Some(o(0, none)), &t).is_none(), "no opinion");
    }

    const NOW: i64 = 1_700_000_000_000;

    fn summary() -> PrSummary {
        let host = gic_proto::Host::github_com();
        PrSummary {
            id: gic_proto::PrId {
                host: host.clone(),
                repo_db_id: 1,
                number: 7,
            },
            pr_ref: gic_proto::PrRef {
                host,
                full_name: "o/r".into(),
                number: 7,
            },
            title: "A title".into(),
            author_login: Some("ann".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 2,
            created_at_ms: NOW - 3_600_000,
            updated_at_ms: NOW - 3_600_000,
            fetched_at_ms: NOW,
            details: None,
            seen_ms: None,
        }
    }

    /// A review with seven long lines: five show, each cut, then "+2 lines".
    fn review(who: &str, ago_ms: i64) -> ReviewRecord {
        let line = format!("{who} says the refresh path needs a lock. ").repeat(6);
        ReviewRecord {
            author_login: Some(who.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: "APPROVED".into(),
            submitted_at_ms: Some(NOW - ago_ms),
            body: Some(vec![line; 7].join("\n")),
            commit: None,
        }
    }

    fn comment(id: u64, ago_ms: i64) -> ConversationComment {
        let line = format!("Comment {id} words that wrap at each width. ").repeat(8);
        ConversationComment {
            db_id: id,
            author_login: Some(format!("user{id}")),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            body: format!("{line}\n```\nlet ok = true;\u{FE01}\n```\n{line}"),
            created_at_ms: NOW - ago_ms,
            minimized: false,
            minimized_reason: None,
        }
    }

    fn pr_view(reviews: Vec<ReviewRecord>) -> gic_core::cache::PrView {
        let detail = Detail {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: None,
            fetched_at_ms: NOW,
            pr_updated_at_ms: None,
            checks_at_ms: NOW,
            head_sha: None,
            checks: vec![],
            check_medians: vec![],
            run_again: Vec::new(),
            checks_total: 0,
            events_known: true,
            merge: None,
            reviews: vec![],
            opinions: Some(gic_core::cache::Opinionated {
                total: reviews.len() as u64,
                reviews,
            }),
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: Some(None),
            stack_layers: None,
            // One comment turns "just now" to "1m ago" a second after NOW.
            conversation: Some(gic_core::cache::Conversation {
                comments: vec![comment(1, 59_000), comment(2, 600_000)],
                total: 2,
                reviews: None,
            }),
            life: None,
        };
        gic_core::cache::PrView {
            drift: None,
            standing: None,
            summary: summary(),
            body: "A body.".into(),
            doc: std::sync::Arc::new(gic_core::markdown::Doc::parse("A body.")),
            code: std::sync::Arc::new(gic_core::cache::bodies_code(Some(&detail))),
            node_id: "PR_7".into(),
            detail: Some(detail),
            since_review: None,
            landing: None,
            files: None,
            overlap: None,
            checked: None,
            main_ci_time: None,
            review_wait: None,
        }
    }

    fn opened(view: &gic_core::cache::PrView, full: bool) -> PrDetailView {
        let mut v = PrDetailView::new(summary());
        v.update(&Update::Pr(Box::new(view.clone())));
        v.full = full;
        v.changed();
        v
    }

    /// Every row the view builds at `cols`, with its styles.
    fn rows(v: &PrDetailView, t: &crate::Theme, cols: usize, now_ms: i64) -> Vec<String> {
        let links = super::super::Links::default();
        let selection = std::cell::Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: t,
            now_ms,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        let shown = v.head_rows(&ctx, cols);
        shown
            .parts
            .iter()
            .flat_map(|(_, rows)| rows.iter())
            .map(|l| format!("{l:?}"))
            .collect()
    }

    fn painted(name: gic_core::config::ThemeName) -> crate::Theme {
        crate::Theme::new(gic_core::config::IconSet::Unicode, true)
            .truecolor(true)
            .look(name, false)
    }

    /// NEX-151: the cached review texts and comments are built again
    /// for a new width, a new theme, and a new review with an edited
    /// comment: the rows are those of a view that never drew. In both
    /// folds (`b`).
    #[test]
    fn cached_texts_are_built_again_for_a_width_a_theme_and_a_review() {
        use gic_core::config::ThemeName;
        let (primer, kanagawa) = (painted(ThemeName::Primer), painted(ThemeName::Kanagawa));
        assert_ne!(primer.muted, kanagawa.muted, "the themes differ");
        let one = pr_view(vec![review("ann", 120_000)]);
        let mut two = pr_view(vec![review("ann", 120_000), review("bob", 180_000)]);
        if let Some(c) = two.detail.as_mut().and_then(|d| d.conversation.as_mut()) {
            c.comments[0].body = "An edited comment.".into();
        }
        for full in [false, true] {
            let v = opened(&one, full);
            let fresh = |view, t, cols| rows(&opened(view, full), t, cols, NOW);
            assert_eq!(rows(&v, &primer, 200, NOW), fresh(&one, &primer, 200));
            // Two columns at 165 have a narrower facts column than at
            // 200; one column wraps the facts and the text at its width.
            for cols in [165, 150, 90] {
                assert_ne!(fresh(&one, &primer, cols), fresh(&one, &primer, 200));
                assert_eq!(rows(&v, &primer, cols, NOW), fresh(&one, &primer, cols));
            }
            assert_eq!(rows(&v, &kanagawa, 90, NOW), fresh(&one, &kanagawa, 90));
            let mut v = v;
            v.update(&Update::Pr(Box::new(two.clone())));
            let shown = rows(&v, &kanagawa, 90, NOW);
            // Bob's review came while the view was open: it says `new`
            // (NEX-409), which a view that never drew cannot know.
            let new = format!(", {:?}", Span::styled(" · new", kanagawa.new));
            assert!(shown.iter().any(|r| r.contains("bob") && r.contains(&new)));
            let shown: Vec<String> = shown.iter().map(|r| r.replace(&new, "")).collect();
            assert_eq!(shown, fresh(&two, &kanagawa, 90));
            assert!(shown.iter().any(|r| r.contains("bob says")), "{full}");
            assert!(shown.iter().any(|r| r.contains("An edited")), "{full}");
        }
    }

    /// NEX-151: ages change each second, in the review rows and in the
    /// comments, while the rest of each comment stays cached.
    #[test]
    fn cached_comments_and_reviews_say_their_new_age_each_second() {
        let t = painted(gic_core::config::ThemeName::Primer);
        let view = pr_view(vec![review("ann", 59_000)]);
        for full in [false, true] {
            let v = opened(&view, full);
            let before = rows(&v, &t, 150, NOW);
            let now = |r: &[String]| r.iter().filter(|l| l.contains("1m ago")).count();
            assert_eq!(now(&before), 0, "{full}: {before:#?}");
            let after = rows(&v, &t, 150, NOW + 1_000);
            assert_eq!(now(&after), 2, "{full}: the review and the comment");
            assert_eq!(after, rows(&opened(&view, full), &t, 150, NOW + 1_000));
        }
    }
}
