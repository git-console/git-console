//! One PR (NEX-11): what the list knows at once, the body when it loads.
//! Every value shows its age; unknown review or CI reads "unknown".

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::cache::{CheckRecord, PrDetailView as Detail, PrSummary, ThreadRecord};
use ngt_core::checks::{Outcome, outcome, raw};
use ngt_core::landed::PrLanding;
use ngt_core::merge::{Blocker, Verdict};
use ngt_core::review::{FileChangeKind, SinceReview, WriteKind, WriteTarget};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_proto::{CiState, PrState, ReviewDecision};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::landed::{ci_label, release_label};
use super::text::{clean, clean_code, wrap_line};
use super::{Component, Ctx};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::ago;
use crate::keys::{Entry, HELP_ONLY, Key};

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
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
    },
    // Review writes (NEX-37, gh-dash keys). Each asks before it sends.
    Entry {
        keys: &[Key::char('v')],
        hint: "v",
        label: "approve",
        priority: 3,
    },
    Entry {
        keys: &[Key::char('X')],
        hint: "X",
        label: "request changes",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('c')],
        hint: "c",
        label: "comment",
        priority: 4,
    },
    Entry {
        keys: &[Key::char('W')],
        hint: "W",
        label: "ready for review / draft",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('R')],
        hint: "R",
        label: "re-request review",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous thread",
        priority: 5,
    },
    Entry {
        keys: &[Key::char('e')],
        hint: "e",
        label: "reply to the thread",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "resolve/unresolve the thread",
        priority: HELP_ONLY,
    },
    Entry {
        keys: &[Key::char('d')],
        hint: "d",
        label: "diff",
        priority: 2,
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 6,
    },
];

const SCROLL: usize = 0;
const SYNC: usize = 1;
const APPROVE: usize = 2;
const CHANGES: usize = 3;
const COMMENT: usize = 4;
const DRAFT: usize = 5;
const REREQUEST: usize = 6;
const THREAD: usize = 7;
const REPLY: usize = 8;
const RESOLVE: usize = 9;
const DIFF: usize = 10;
const BROWSE: usize = 11;

pub struct PrDetailView {
    pr: PrSummary,
    /// `None` until the body loads.
    body: Option<String>,
    /// Checks, reviews and threads as stored; `None` until fetched once.
    detail: Option<Detail>,
    /// The threads in the order the view lists them (open first), as
    /// indexes into `detail.threads`: sorted once per detail, not per frame
    /// (NEX-73).
    thread_order: Vec<usize>,
    /// Bumped whenever what the view shows changes, except the chosen
    /// thread and the time: the key of `head_cache`.
    generation: std::cell::Cell<u64>,
    head_cache: std::cell::RefCell<Option<HeadCache>>,
    /// The last detail fetch failed; the stored detail stays with its age.
    detail_error: Option<String>,
    /// The session found no such PR in the account's cache.
    missing: bool,
    scroll: std::cell::Cell<u16>,
    /// Scroll to the chosen thread at the next draw.
    follow: std::cell::Cell<bool>,
    /// The chosen thread, in the order the view lists them.
    thread: usize,
    /// The host's node ID, once the PR is loaded: writes need it.
    node_id: Option<String>,
    /// The last write's result, or what the app says about it.
    notice: Option<(String, bool)>,
    /// What changed since the viewer's latest review, when fetched.
    since_review: Option<SinceReview>,
    /// Where a merged PR landed, with CI and release (NEX-51).
    landing: Option<PrLanding>,
    /// The viewer's login: their own comments are not news to them.
    me: Option<String>,
    /// The last scroll offset that still shows content, from the last draw.
    max_scroll: std::cell::Cell<u16>,
    /// The description wrapped for a width: wrapping a long body on every
    /// frame costs more than the frame budget (NEX-55). Cleared when the
    /// body changes.
    body_rows: std::cell::RefCell<Option<(usize, std::rc::Rc<Vec<Line<'static>>>)>>,
}

impl PrDetailView {
    /// What the view shows changed: the cached rows are old.
    fn changed(&self) {
        self.generation.set(self.generation.get().wrapping_add(1));
    }
}

/// What the cached rows above the description were built for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeadKey {
    cols: usize,
    thread: usize,
    generation: u64,
    second: i64,
}

/// The rows, and the chosen thread's first row.
type HeadCache = (HeadKey, std::rc::Rc<Vec<Line<'static>>>, Option<usize>);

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
            thread_order: Vec::new(),
            generation: std::cell::Cell::new(0),
            head_cache: std::cell::RefCell::new(None),
            detail_error: None,
            missing: false,
            scroll: std::cell::Cell::new(0),
            follow: std::cell::Cell::new(false),
            thread: 0,
            node_id: None,
            notice: None,
            since_review: None,
            landing: None,
            me: None,
            max_scroll: std::cell::Cell::new(u16::MAX),
            body_rows: std::cell::RefCell::new(None),
        }
    }
}

/// "1st", "2nd", "3rd", "11th"…
fn ordinal(n: u32) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// "2 required checks failing (build, lint)", names cleaned, at most two.
fn named(n: usize, one: &str, many: &str, names: &[String]) -> String {
    let mut shown: Vec<String> = names.iter().take(2).map(|x| clean(x)).collect();
    if names.len() > 2 {
        shown.push(format!("+{} more", names.len() - 2));
    }
    format!(
        "{n} {} ({})",
        if n == 1 { one } else { many },
        shown.join(", ")
    )
}

/// What a blocker says on the Merge line (NEX-79).
fn blocker_words(b: &Blocker) -> String {
    let count = |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    match b {
        Blocker::Draft => "draft".into(),
        Blocker::Conflicts => "conflicts with the base branch".into(),
        Blocker::BehindBase => "behind the base branch".into(),
        Blocker::RequiredChecksFailing(v) => named(
            v.len(),
            "required check failing",
            "required checks failing",
            v,
        ),
        Blocker::RequiredChecksMissing(v) => named(
            v.len(),
            "required check not reported yet",
            "required checks not reported yet",
            v,
        ),
        Blocker::WorkflowsWaiting(n) => count(
            *n,
            "workflow waits for approval",
            "workflows wait for approval",
        ),
        Blocker::RequiredChecksPending(v) => named(
            v.len(),
            "required check running",
            "required checks running",
            v,
        ),
        Blocker::ChangesRequested => "changes requested".into(),
        Blocker::ReviewRequired(Some(k)) => {
            format!(
                "review required ({})",
                count(u64::from(*k), "approval", "approvals")
            )
        }
        Blocker::ReviewRequired(None) => "review required".into(),
        Blocker::ThreadsUnresolved(n) => count(*n, "unresolved thread", "unresolved threads"),
        Blocker::Unexplained => "reason unknown".into(),
    }
}

fn ci_word(ci: Option<CiState>) -> &'static str {
    match ci {
        None => "no checks",
        Some(CiState::Success) => "passing",
        Some(CiState::Failure) => "failing",
        Some(CiState::Error) => "error",
        Some(CiState::Pending) => "pending",
        Some(CiState::Expected) => "expected",
    }
}

fn review_word(r: Option<ReviewDecision>) -> &'static str {
    match r {
        None => "no review required",
        Some(ReviewDecision::Approved) => "approved",
        Some(ReviewDecision::ChangesRequested) => "changes requested",
        Some(ReviewDecision::ReviewRequired) => "review required",
    }
}

impl PrDetailView {
    /// The viewer's login, from the account label `login@host`.
    pub fn with_viewer(mut self, account: Option<&str>) -> Self {
        self.me = account.and_then(|a| a.split('@').next()).map(str::to_owned);
        self.changed();
        self
    }

    /// Since the viewer's latest review (NEX-38): new commits or force
    /// pushes, the files that differ, and what others wrote. Nothing when
    /// the viewer never reviewed or ngt does not know.
    /// The description, cleaned and wrapped to `cols`; cached per width.
    /// Line breaks stay; tabs keep their indentation, as in code (NEX-55).
    fn body_rows(&self, cols: usize) -> std::rc::Rc<Vec<Line<'static>>> {
        let Some(b) = self.body.as_deref().filter(|b| !b.trim().is_empty()) else {
            return std::rc::Rc::new(Vec::new());
        };
        if let Some((w, rows)) = self.body_rows.borrow().as_ref()
            && *w == cols
        {
            return rows.clone();
        }
        let rows: Vec<Line<'static>> = b
            .lines()
            .flat_map(|l| wrap_line(&Line::raw(format!(" {}", clean_code(l))), cols))
            .collect();
        let rows = std::rc::Rc::new(rows);
        self.body_rows.replace(Some((cols, rows.clone())));
        rows
    }

    fn since_lines(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(Some(mine)) = self.pr.details.as_ref().map(|d| &d.my_review) else {
            return Vec::new();
        };
        let Some(mine) = mine.as_ref() else {
            return Vec::new();
        };
        let short: String = mine.commit_oid.chars().take(7).collect();
        let mut out = vec![Line::from(vec![
            Span::styled(" Since your review ", t.title),
            Span::styled(
                format!("({}, on {short})", ago(ctx.now_ms, mine.submitted_at_ms)),
                t.dim,
            ),
        ])];
        let changed = self
            .pr
            .details
            .as_ref()
            .is_some_and(|d| d.changed_since_my_review());
        match (&self.since_review, changed) {
            (_, false) => out.push(Line::raw("   no new commits")),
            (None, true) => out.push(Line::styled(
                format!("   new commits · loading what changed{}", t.icons.ellipsis),
                t.dim,
            )),
            (Some(s), true) => {
                match &s.new_commits {
                    Some(commits) => {
                        out.push(Line::raw(format!(
                            "   {}",
                            count(commits.len(), "new commit")
                        )));
                        for c in commits.iter().rev().take(COMMIT_LINES) {
                            let oid: String = c.oid.chars().take(7).collect();
                            out.push(Line::raw(format!("     {oid} {}", clean(&c.headline))));
                        }
                        if commits.len() > COMMIT_LINES {
                            out.push(Line::styled(
                                format!("     and {} older", commits.len() - COMMIT_LINES),
                                t.dim,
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
                                " · the reviewed commit is no longer in the PR"
                            } else {
                                ""
                            }
                        ),
                        t.warn,
                    ));
                }
                if !s.reviewed_found {
                    out.push(Line::styled(
                        "   GitHub no longer has the reviewed commit: files cannot be compared",
                        t.warn,
                    ));
                } else {
                    let more = if s.files_complete { "" } else { " (list cut)" };
                    let differ = if s.files.len() == 1 {
                        "differs"
                    } else {
                        "differ"
                    };
                    out.push(Line::raw(format!(
                        "   {} {differ}{more}",
                        count(s.files.len(), "file")
                    )));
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
                            line.push_span(Span::styled("  not in the PR's diff", t.dim));
                        }
                        out.push(line);
                    }
                    if s.files.len() > FILE_LINES {
                        out.push(Line::styled(
                            format!("     and {} more", s.files.len() - FILE_LINES),
                            t.dim,
                        ));
                    }
                }
            }
        }
        if let Some(d) = &self.detail {
            let (threads, replies) = ngt_core::review::activity_since(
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
    fn threads(&self) -> Vec<&ThreadRecord> {
        let Some(d) = &self.detail else {
            return Vec::new();
        };
        self.thread_order.iter().map(|i| &d.threads[*i]).collect()
    }

    fn target(&self, thread: Option<String>) -> Option<WriteTarget> {
        Some(WriteTarget {
            pr: self.pr.id.clone(),
            pr_ref: self.pr.pr_ref.clone(),
            node_id: self.node_id.clone()?,
            thread,
            seen_head: self.pr.details.as_ref().and_then(|d| d.head_sha.clone()),
        })
    }

    fn prepare(&self, kind: WriteKind) -> Action {
        let thread = if kind.on_thread() {
            match self.threads().get(self.thread) {
                Some(th) => Some(th.node_id.clone()),
                None => return Action::None,
            }
        } else {
            None
        };
        match self.target(thread) {
            Some(target) => Action::Send(Command::Prepare { target, kind }),
            None => Action::None,
        }
    }

    /// Where a merged PR went (NEX-51): the branch, when, as which
    /// commit, the CI on that commit and the first release that holds it,
    /// as GitHub words a merge ("merged commit … into trunk"). Without a
    /// landing in the store, it says why.
    fn landed_line(&self, l: &PrLanding, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let mut spans = vec![Span::styled(" Landed ", t.title)];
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
            spans.push(Span::styled(format!("{merged}{why}"), t.dim));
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
        spans.push(Span::raw(" · release "));
        let (release, release_style) = release_label(&tip.release, 40, t);
        spans.push(Span::styled(release, release_style));
        // A rebase merge lands several commits; a revert can undo any.
        if let Some(words) = l
            .commits
            .iter()
            .find_map(|c| super::landed::revert_words("reverted by", &c.reverted_by))
        {
            spans.push(Span::styled(format!(" · {words}"), t.warn));
        }
        Line::from(spans)
    }

    /// The rows above the description, wrapped, and the chosen thread's
    /// first row. Built again only when what they show changes: the
    /// width, the chosen thread, an update, or the second (for "2m ago").
    /// At the limit (100 threads of 50 comments) building them each frame
    /// cost most of the frame (NEX-73).
    fn head_rows(
        &self,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> (std::rc::Rc<Vec<Line<'static>>>, Option<usize>) {
        let key = HeadKey {
            cols,
            thread: self.thread,
            generation: self.generation.get(),
            second: ctx.now_ms.div_euclid(1000),
        };
        if let Some((k, rows, at)) = self.head_cache.borrow().as_ref()
            && *k == key
        {
            return (rows.clone(), *at);
        }
        let t = ctx.theme;
        let now = ctx.now_ms;
        let p = &self.pr;
        let state = match (p.state, p.is_draft) {
            (PrState::Open, true) => "open, draft",
            (PrState::Open, false) => "open",
            (PrState::Closed, _) => "closed",
            (PrState::Merged, _) => "merged",
        };
        let author = match (&p.author_login, p.author_is_bot) {
            (None, _) => "a deleted user".to_owned(),
            (Some(a), true) => format!("{a} (bot)"),
            (Some(a), false) => a.clone(),
        };
        let mut lines = Vec::new();
        if let Some((text, bad)) = &self.notice {
            let (glyph, style) = if *bad {
                (t.icons.bad, t.alert)
            } else {
                (t.icons.ok, t.good)
            };
            lines.push(Line::styled(format!(" {glyph} {}", clean(text)), style));
        }
        lines.extend([
            Line::styled(format!(" {}", clean(&p.title)), t.title),
            // The head the user sees, as the write confirmation names it
            // (NEX-55, ADR 0019).
            Line::raw(format!(
                " {} · {state} · by {}{}",
                p.pr_ref,
                clean(&author),
                p.details
                    .as_ref()
                    .and_then(|d| d.head_sha.as_deref())
                    .map_or(String::new(), |h| format!(
                        " · head {}",
                        h.chars().take(12).collect::<String>()
                    ))
            )),
            Line::raw(""),
        ]);
        // Why it waits (NEX-79): open PRs only.
        if p.state == PrState::Open {
            lines.extend(self.merge_line(ctx, cols));
        }
        match &p.details {
            None => {
                let (g, s) = t.review(None);
                lines.push(Line::from(vec![
                    Span::raw(" Review "),
                    Span::styled(g, s),
                    Span::raw(" unknown"),
                ]));
                let (g, s) = t.ci(None);
                lines.push(Line::from(vec![
                    Span::raw(" CI     "),
                    Span::styled(g, s),
                    Span::raw(" unknown"),
                ]));
            }
            Some(d) => {
                let when = format!(" (as of {})", ago(now, d.fetched_at_ms));
                let (g, s) = t.review(d.review());
                let words = match d.review() {
                    Some(decision) => format!(" {}{when}", review_word(decision)),
                    // NEX-90: a decision ngt could not read.
                    None => format!(" unknown ({})", ngt_core::ci::Why::NotRead.words()),
                };
                lines.push(Line::from(vec![
                    Span::raw(" Review "),
                    Span::styled(g, s),
                    Span::raw(words),
                ]));
                // A kept state shows when it was seen (NEX-75). Where
                // waiting workflows make it differ from GitHub's rollup,
                // say what GitHub says (NEX-89).
                let host = d.host_differs().map_or(String::new(), |h| {
                    format!("; GitHub's rollup says {}", ci_word(h))
                });
                let (glyph, words) = match d.ci(now) {
                    ngt_core::ci::CiNow::Known(state) => (
                        t.ci(Some(state)),
                        format!(" {} (as of {}{host})", ci_word(state), ago(now, d.ci_at_ms)),
                    ),
                    ngt_core::ci::CiNow::Unknown(why) => {
                        (t.ci(None), format!(" unknown ({})", why.words()))
                    }
                };
                lines.push(Line::from(vec![
                    Span::raw(" CI     "),
                    Span::styled(glyph.0, glyph.1),
                    Span::raw(words),
                ]));
            }
        }
        if !p.labels.is_empty() {
            let names: Vec<String> = p.labels.iter().map(|l| clean(&l.name)).collect();
            lines.push(Line::raw(format!(" Labels {}", names.join(", "))));
        }
        lines.push(Line::styled(
            format!(
                " Updated {} · opened {} · {} comments · data from {}",
                ago(now, p.updated_at_ms),
                ago(now, p.created_at_ms),
                p.comments_count,
                ago(now, p.fetched_at_ms)
            ),
            t.dim,
        ));
        let rule = Line::styled(
            format!(" {}", t.icons.rule.repeat(cols.saturating_sub(2))),
            t.dim,
        );
        lines.push(rule.clone());
        let since = self.since_lines(ctx);
        if !since.is_empty() {
            lines.extend(since);
            lines.push(Line::raw(""));
        }
        let (detail, chosen) = self.detail_lines(ctx);
        let chosen = chosen.map(|at| lines.len() + at);
        lines.extend(detail);
        lines.push(rule);
        match &self.body {
            None if self.missing => lines.push(Line::styled(
                " This PR is not in this account's cache. Go back and press r to sync.",
                t.alert,
            )),
            None => lines.push(Line::styled(
                format!(" Loading the description{}", t.icons.ellipsis),
                t.dim,
            )),
            Some(b) if b.trim().is_empty() => lines.push(Line::styled(" No description.", t.dim)),
            // Wrapped once per width: `body_rows`.
            Some(_) => {}
        }
        // Wrap once, here: the rows drawn are the rows counted, so `j`
        // stops where the content ends (NEX-55).
        let mut head: Vec<Line<'static>> = Vec::new();
        let mut thread_row = None;
        for (i, l) in lines.iter().enumerate() {
            if chosen == Some(i) {
                thread_row = Some(head.len());
            }
            head.extend(wrap_line(l, cols));
        }
        let head = std::rc::Rc::new(head);
        self.head_cache
            .replace(Some((key, head.clone(), thread_row)));
        (head, thread_row)
    }

    /// The Merge line (NEX-79): GitHub's merge state, and for a blocked
    /// PR what blocks it, in the order to act on it.
    fn merge_line(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let (verdict, blockers) = ngt_core::merge::of(&self.pr, self.detail.as_ref());
        // Nothing read for this head: no time to give.
        let when = match (&verdict, &self.detail) {
            (Verdict::NotRead, _) | (_, None) => String::new(),
            (_, Some(d)) => format!(" · as of {}", ago(ctx.now_ms, d.fetched_at_ms)),
        };
        let ((glyph, style), words) = match verdict {
            Verdict::Ready => ((t.icons.ok, t.good), "ready to merge".to_owned()),
            Verdict::Blocked => {
                let why: Vec<String> = blockers.iter().map(blocker_words).collect();
                (
                    (t.icons.bad, t.alert),
                    format!("blocked: {}", why.join(", ")),
                )
            }
            Verdict::InQueue(q) => {
                let eta = q.eta_secs.map_or(String::new(), |s| {
                    let min = s.div_ceil(60);
                    if min < 120 {
                        format!(", about {min} min")
                    } else {
                        format!(", about {} h", min.div_ceil(60))
                    }
                });
                let state = clean(&q.state.to_lowercase().replace('_', " "));
                (
                    (t.icons.pending, t.warn),
                    format!("in merge queue: {}, {state}{eta}", ordinal(q.position)),
                )
            }
            Verdict::Unknown => (
                (t.icons.unknown, t.dim),
                "unknown: GitHub is still computing it".to_owned(),
            ),
            Verdict::NotRead => (
                (t.icons.unknown, t.dim),
                "unknown: not read for this head yet".to_owned(),
            ),
        };
        // Wrapped rows start under the text, not under "Merge".
        const LABEL: &str = " Merge  ";
        let text = Line::from(vec![
            Span::styled(glyph, style),
            Span::raw(format!(" {words}")),
            Span::styled(when, t.dim),
        ]);
        wrap_line(&text, cols.saturating_sub(LABEL.len()))
            .into_iter()
            .enumerate()
            .map(|(i, mut row)| {
                let lead = if i == 0 { LABEL } else { "        " };
                row.spans.insert(0, Span::raw(lead));
                row
            })
            .collect()
    }

    /// Checks, reviews and threads. Every part says how old it is; a list
    /// the host cut says so; unknown states stay unknown.
    /// Also returns the line of the chosen thread, if one is listed.
    fn detail_lines(&self, ctx: &Ctx<'_>) -> (Vec<Line<'static>>, Option<usize>) {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let mut out = Vec::new();
        if let Some(e) = &self.detail_error {
            out.push(Line::styled(
                format!(" {} detail sync failed: {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        let landed = self.landing.as_ref().map(|l| self.landed_line(l, ctx));
        let Some(d) = &self.detail else {
            // Before the checks load, the landing still shows.
            out.extend(landed);
            if self.detail_error.is_none() && !self.missing {
                out.push(Line::styled(
                    format!(" Loading checks and review threads{}", t.icons.ellipsis),
                    t.dim,
                ));
            }
            return (out, None);
        };
        let cut = |shown: usize, total: u64, what: &str| {
            (total > shown as u64)
                .then(|| Line::styled(format!("   showing {shown} of {total} {what}"), t.warn))
        };

        // Checks: the ones that need attention one per line, the rest
        // counted. Only the newest run of each check counts (NEX-89).
        let (newest, replaced) = ngt_core::checks::newest(&d.checks, d.events_known);
        let mut checks: Vec<(Outcome, &CheckRecord)> =
            newest.into_iter().map(|c| (outcome(c), c)).collect();
        checks.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.name.cmp(&b.1.name)));
        let count = |o: Outcome| checks.iter().filter(|(x, _)| *x == o).count();
        let summary: Vec<String> = [
            Outcome::Failed,
            Outcome::Running,
            Outcome::Unknown,
            Outcome::Cancelled,
            Outcome::Passed,
            Outcome::Skipped,
        ]
        .into_iter()
        .filter(|o| count(*o) > 0)
        .map(|o| format!("{} {}", count(o), o.word()))
        .collect();
        // Waiting workflows are read for the PR row's head (NEX-89).
        let waiting = self
            .pr
            .details
            .as_ref()
            .and_then(|x| x.waiting)
            .unwrap_or(0);
        let plural =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let notes: String = [
            (replaced > 0).then(|| {
                plural(
                    replaced as u64,
                    "replaced run not counted",
                    "replaced runs not counted",
                )
            }),
            (waiting > 0).then(|| {
                plural(
                    waiting,
                    "workflow waits for approval",
                    "workflows wait for approval",
                )
            }),
        ]
        .into_iter()
        .flatten()
        .map(|n| format!(" · {n}"))
        .collect();
        // No checks on an old head may be expired history (NEX-75).
        let expired = self
            .pr
            .details
            .as_ref()
            .is_none_or(|x| x.retention.may_have_expired(x.head_at_ms, now));
        out.push(Line::from(vec![
            Span::styled(" Checks ", t.title),
            Span::raw(match (summary.is_empty(), waiting > 0, expired) {
                (true, false, true) => "unknown (CI history may have expired)".to_owned(),
                (true, false, false) => "none".to_owned(),
                (true, true, _) => "none started".to_owned(),
                (false, _, _) => summary.join(", "),
            }),
            Span::raw(notes),
            Span::styled(format!(" · as of {}", ago(now, d.checks_at_ms)), t.dim),
        ]));
        // The PR row can be newer than this snapshot (NEX-53): say whose
        // checks these are.
        let head = self.pr.details.as_ref().and_then(|x| x.head_sha.as_deref());
        if let (Some(snap), Some(head)) = (d.head_sha.as_deref(), head)
            && snap != head
        {
            let short = |s: &str| s.chars().take(7).collect::<String>();
            out.push(Line::styled(
                format!(
                    "   these checks are for commit {}; the PR's head is {} now",
                    short(snap),
                    short(head)
                ),
                t.warn,
            ));
        }
        if waiting > 0 {
            out.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(t.icons.expected, t.warn),
                Span::raw(format!(
                    " {} by a maintainer",
                    plural(
                        waiting,
                        "workflow waits for approval",
                        "workflows wait for approval"
                    )
                )),
            ]));
        }
        for (o, c) in checks
            .iter()
            .filter(|(o, _)| matches!(o, Outcome::Failed | Outcome::Running | Outcome::Unknown))
        {
            let (glyph, style) = match o {
                Outcome::Failed => (t.icons.bad, t.alert),
                Outcome::Running => (t.icons.pending, t.warn),
                _ => (t.icons.unknown, t.dim),
            };
            let word = match o {
                Outcome::Unknown => format!("unknown ({})", clean(&raw(c))),
                o => o.word().to_owned(),
            };
            let workflow = c
                .workflow
                .as_deref()
                .map_or(String::new(), |w| format!(" ({})", clean(w)));
            let when = match (o, c.completed_at_ms, c.started_at_ms) {
                (Outcome::Running, _, Some(at)) => format!(", started {}", ago(now, at)),
                (_, Some(at), _) | (_, None, Some(at)) => format!(" {}", ago(now, at)),
                _ => String::new(),
            };
            out.push(Line::from(vec![
                Span::raw("   "),
                Span::styled(glyph, style),
                Span::raw(format!(" {}{workflow} {word}{when}", clean(&c.name))),
            ]));
        }
        out.extend(cut(d.checks.len(), d.checks_total, "checks"));
        out.extend(landed);

        // Reviews: each reviewer's latest, then who is still asked.
        let mut review: Vec<String> = d
            .reviews
            .iter()
            .map(|r| {
                let who = r
                    .author_login
                    .as_deref()
                    .map_or("a deleted user".into(), clean);
                let state = clean(&r.state).to_lowercase().replace('_', " ");
                match r.submitted_at_ms {
                    Some(at) => format!("{who} {state} {}", ago(now, at)),
                    None => format!("{who} {state}"),
                }
            })
            .collect();
        if !d.requested_reviewers.is_empty() {
            let names: Vec<String> = d.requested_reviewers.iter().map(|n| clean(n)).collect();
            review.push(format!("requested: {}", names.join(", ")));
        }
        out.push(Line::from(vec![
            Span::styled(" Reviews ", t.title),
            Span::raw(if review.is_empty() {
                "none".to_owned()
            } else {
                review.join(" · ")
            }),
        ]));
        out.extend(cut(
            d.requested_reviewers.len(),
            d.requested_total,
            "requested reviewers",
        ));

        // Threads: open ones in full with their code, resolved ones in a line.
        let open = d.threads.iter().filter(|t| !t.is_resolved).count();
        out.push(Line::from(vec![
            Span::styled(" Threads ", t.title),
            Span::raw(format!("{open} open of {}", d.threads.len())),
        ]));
        let mut chosen_at = None;
        for (n, th) in self.threads().into_iter().enumerate() {
            let chosen = n == self.thread;
            let mark = if chosen { t.icons.cursor } else { " " };
            let line = th
                .line
                .or(th.original_line)
                .map_or(String::new(), |l| format!(":{l}"));
            let outdated = if th.is_outdated { " (outdated)" } else { "" };
            if chosen {
                chosen_at = Some(out.len());
            }
            if th.is_resolved {
                let row = Line::styled(
                    format!(
                        " {mark} {} {}{line}{outdated} resolved",
                        t.icons.ok,
                        clean(&th.path)
                    ),
                    t.dim,
                );
                out.push(if chosen { row.style(t.selected) } else { row });
                continue;
            }
            let row = Line::from(vec![
                Span::raw(format!(" {mark} ")),
                Span::styled(t.icons.pending, t.warn),
                Span::raw(format!(" {}{line}{outdated}", clean(&th.path))),
            ]);
            out.push(if chosen { row.style(t.selected) } else { row });
            // The last lines of the hunk: the code the thread is about.
            if let Some(first) = th.comments.first() {
                let hunk: Vec<&str> = first.diff_hunk.lines().collect();
                for code in &hunk[hunk.len().saturating_sub(CODE_LINES)..] {
                    out.push(Line::styled(format!("     {}", clean_code(code)), t.dim));
                }
            }
            // The chosen thread shows its comments whole; others show the
            // first line and say how much more there is (NEX-55).
            for c in &th.comments {
                let who = c
                    .author_login
                    .as_deref()
                    .map_or("a deleted user".into(), clean);
                let body: Vec<&str> = c.body.trim_end().lines().collect();
                let first = body.first().copied().unwrap_or_default();
                let mut head = vec![Span::raw(format!(
                    "     {who} · {}: {}",
                    ago(now, c.created_at_ms),
                    clean(first)
                ))];
                let rest = body.len().saturating_sub(1);
                if rest > 0 && !chosen {
                    head.push(Span::styled(
                        format!(
                            "  {} +{rest} {}",
                            t.icons.ellipsis,
                            if rest == 1 { "line" } else { "lines" }
                        ),
                        t.dim,
                    ));
                }
                out.push(Line::from(head));
                if chosen {
                    for l in body.iter().skip(1) {
                        out.push(Line::raw(format!("       {}", clean(l))));
                    }
                }
            }
            out.extend(cut(th.comments.len(), th.comments_total, "comments"));
        }
        out.extend(cut(d.threads.len(), d.threads_total, "threads"));
        (out, chosen_at)
    }
}

/// `1 file`, `2 files`; `1 new reply`, `2 new replies`.
fn count(n: usize, what: &str) -> String {
    match (n, what.strip_suffix('y')) {
        (1, _) => format!("1 {what}"),
        (_, Some(stem)) => format!("{n} {stem}ies"),
        _ => format!("{n} {what}s"),
    }
}

/// Newest commits and files listed under "Since your review".
const COMMIT_LINES: usize = 5;
const FILE_LINES: usize = 10;

/// Lines of code shown above an open thread.
const CODE_LINES: usize = 3;

impl Component for PrDetailView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn say(&mut self, text: String, bad: bool) {
        self.notice = Some((text, bad));
        self.changed();
    }

    fn crumb(&self) -> Option<String> {
        Some(self.pr.pr_ref.to_string())
    }

    fn shows_its_ref(&self) -> bool {
        true
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::Open(self.pr.id.clone()))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        let loaded = self.node_id.is_some();
        let threads = self.threads().len();
        match index {
            APPROVE | CHANGES | COMMENT | DRAFT | REREQUEST => loaded,
            THREAD => threads > 1,
            REPLY | RESOLVE => loaded && threads > 0,
            _ => true,
        }
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        let scroll = self.scroll.get();
        match index {
            SCROLL if matches!(key.code, KeyCode::Char('k') | KeyCode::Up) => {
                self.scroll.set(scroll.saturating_sub(1));
            }
            SCROLL => self
                .scroll
                .set(scroll.saturating_add(1).min(self.max_scroll.get())),
            // Sync the list and fetch this PR's detail now.
            SYNC => return Action::Send(Command::Refresh),
            APPROVE => return self.prepare(WriteKind::Approve),
            CHANGES => return self.prepare(WriteKind::RequestChanges),
            COMMENT => return self.prepare(WriteKind::Comment),
            DRAFT if self.pr.is_draft => return self.prepare(WriteKind::Ready),
            DRAFT => return self.prepare(WriteKind::Draft),
            REREQUEST => return self.prepare(WriteKind::RequestReview),
            THREAD => {
                let n = self.threads().len().max(1);
                self.thread = if key.code == KeyCode::Char('N') {
                    (self.thread + n - 1) % n
                } else {
                    (self.thread + 1) % n
                };
                self.follow.set(true);
            }
            REPLY => return self.prepare(WriteKind::Reply),
            BROWSE => {
                return Action::Send(Command::Browse(Page::Pr {
                    repo: self.pr.pr_ref.full_name.clone(),
                    number: self.pr.pr_ref.number,
                    files: false,
                }));
            }
            DIFF => {
                let threads = self.detail.as_ref().map_or(&[][..], |d| &d.threads[..]);
                return Action::Push(Box::new(super::diff::DiffView::new(
                    self.pr.clone(),
                    threads,
                )));
            }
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

    fn notice(&mut self, pr: &ngt_proto::PrId, text: String, bad: bool) {
        if *pr == self.pr.id {
            self.notice = Some((text, bad));
            self.changed();
        }
    }

    fn update(&mut self, event: &AppEvent) {
        self.changed();
        match event {
            Update::Pr(view) if view.summary.id == self.pr.id => {
                self.pr = view.summary.clone();
                self.node_id = Some(view.node_id.clone());
                self.since_review = view.since_review.clone();
                self.landing = view.landing.clone();
                if self.body.as_deref() != Some(view.body.as_str()) {
                    self.body_rows.replace(None);
                }
                self.body = Some(view.body.clone());
                // A newer snapshot clears an old failure; the same one does not.
                if view.detail.as_ref().map(|d| d.fetched_at_ms)
                    != self.detail.as_ref().map(|d| d.fetched_at_ms)
                {
                    self.detail_error = None;
                }
                self.detail = view.detail.clone();
                self.thread_order = thread_order(self.detail.as_ref());
                self.missing = false;
                // Threads can come and go: keep the choice on one that exists.
                self.thread = self.thread.min(self.threads().len().saturating_sub(1));
            }
            Update::DetailFailed { id, message, .. } if *id == self.pr.id => {
                self.detail_error = Some(message.clone());
            }
            Update::PrMissing(id) if *id == self.pr.id => self.missing = true,
            // A fresher list row for this PR replaces the fields (not the body).
            Update::Section(v) => {
                if let Some(fresh) = v.prs.iter().find(|p| p.id == self.pr.id) {
                    self.pr = fresh.clone();
                }
            }
            _ => {}
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let (head, thread_row) = self.head_rows(ctx, cols);
        let body = self.body_rows(cols);
        let total = head.len() + body.len();
        let max = u16::try_from(total.saturating_sub(usize::from(area.height))).unwrap_or(u16::MAX);
        self.max_scroll.set(max);
        if self.follow.take()
            && let Some(row) = thread_row
        {
            // The chosen thread near the top, one row of context above.
            self.scroll
                .set(u16::try_from(row.saturating_sub(1)).unwrap_or(u16::MAX));
        }
        // Only the rows on screen are built into the frame.
        let visible: Vec<Line<'static>> = head
            .iter()
            .chain(body.iter())
            .skip(usize::from(self.scroll.get().min(max)))
            .take(usize::from(area.height))
            .cloned()
            .collect();
        frame.render_widget(Paragraph::new(visible), area);
    }
}
