//! Go to (`.`, NEX-441): where the thing under the cursor leads. Every
//! entry comes from the view's subject, as stored: building the list reads
//! nothing. What is not known has no entry; a fact older than `OLD_MS`
//! says its age.
//!
//! Typing filters. An entry's letter is a word to type, not a jump: `l`
//! puts the landed row first, and Enter opens it. A letter that jumped
//! would take the first letter of every typed word.

use crossterm::event::KeyEvent;
use gic_core::cache::StoredIssue;
use gic_core::grammar::IssueTarget;
use gic_core::issues::{FixState, Standing};
use gic_core::landed::{Ci, LandedRow, PrLink, RevertLink};
use gic_proto::PrState;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::landed::LandedView;
use super::popup::{Choice, Filter, Look, Step};
use super::runs::RunsView;
use super::text::{clean, fit, width};
use super::xray_path::PathView;
use crate::action::{Action, Goal};
use crate::format::ago;
use crate::subject::{PrAt, Subject};
use crate::theme::Theme;

const TITLE: &str = "go to";
/// The keys on its bottom border (NEX-259).
const KEYS: &[(&str, &str)] = &[("type", "to find"), ("enter", "open"), ("esc", "close")];
const MAX_WIDTH: u16 = 72;
const ROWS: usize = 14;
/// Older facts say their age (as `:next`'s merge facts, NEX-126).
const OLD_MS: i64 = 5 * 60_000;
/// Entries of one kind (sub-issues, stack layers) it lists at most; the
/// view they are in lists the rest.
const OF_A_KIND: usize = 20;

/// What an entry is. The picker opens again on the kind last chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The merged PR a line came with, and the others that hold its
    /// commit (NEX-234 part 2).
    Wrote,
    Holds,
    Landed,
    Runs,
    Checks,
    Reverts,
    RevertedBy,
    /// The same of an issue's fix: never of the issue.
    FixReverts,
    FixReverted,
    Fixes,
    FixedBy,
    Parent,
    Blocker,
    SubIssue,
    Layer,
    Author,
    Path,
}

impl Kind {
    /// Its letter, as a word to type, and its name.
    fn words(self) -> (char, &'static str) {
        match self {
            Self::Wrote => ('w', "wrote this line"),
            Self::Holds => ('h', "holds the commit"),
            Self::Landed => ('l', "landed row"),
            Self::Runs => ('c', "CI runs"),
            Self::Checks => ('k', "checks"),
            Self::Reverts => ('v', "reverts"),
            Self::RevertedBy => ('r', "reverted by"),
            Self::FixReverts => ('v', "fix reverts"),
            Self::FixReverted => ('r', "fix reverted"),
            Self::Fixes => ('i', "issue it fixes"),
            Self::FixedBy => ('f', "fixed by"),
            Self::Parent => ('u', "parent"),
            Self::Blocker => ('b', "blocked by"),
            Self::SubIssue => ('d', "sub-issue"),
            Self::Layer => ('s', "stack layer"),
            Self::Author => ('a', "by"),
            Self::Path => ('p', "path"),
        }
    }
}

/// How an entry's state reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tone {
    Plain,
    Good,
    Bad,
}

/// What an entry opens.
#[derive(Debug, Clone)]
enum Open {
    Landed(String, String, i64),
    Runs(String, String, String),
    Pr(String, u64, Goal),
    /// A PR the row holds.
    Row(Box<gic_core::cache::PrSummary>, Goal),
    Issue(String, u64),
    Search(String),
    Path(gic_core::xray::path::Ask),
}

#[derive(Debug, Clone)]
struct Entry {
    kind: Kind,
    /// What it leads to: host text, cleaned.
    what: String,
    /// Its state, as stored.
    state: Option<(&'static str, Tone)>,
    /// When its facts were read, for those that can be old.
    at_ms: Option<i64>,
    open: Open,
}

/// Where an entry's facts stand against the view's repo: `#12`, or
/// `owner/name#12` in another repo.
fn reference(repo: &str, number: u64, here: Option<&str>) -> String {
    if here == Some(repo) {
        format!("#{number}")
    } else {
        format!("{}#{number}", clean(repo))
    }
}

fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// A landing has runs to show. Its CI's word is not said: the row does not
/// say when that CI was read.
fn has_runs(r: &LandedRow) -> bool {
    !matches!(r.ci, Ci::Unknown | Ci::NoRuns)
}

/// How a linked issue stands, as the issue view says it, and when that was
/// read.
fn issue_state(i: &StoredIssue) -> (&'static str, i64) {
    let word = match i.standing() {
        Standing::NotKnown => "state not known",
        standing => standing.words(),
    };
    (word, i.state_read.map_or(i.fetched_at_ms, |s| s.at_ms))
}

fn pr_state(state: PrState) -> (&'static str, Tone) {
    match state {
        PrState::Open => ("open", Tone::Plain),
        PrState::Merged => ("merged", Tone::Good),
        PrState::Closed => ("closed", Tone::Plain),
    }
}

/// Whether the subject leads anywhere, for the key's hint in each frame:
/// the same rules as `entries`, without building them.
pub fn leads(s: &Subject<'_>, view: &str) -> bool {
    let landing = |r: &LandedRow| {
        view != LANDED
            || has_runs(r)
            || !r.closes.is_empty()
            || r.reverts_also
                .iter()
                .any(|(_, pr)| matches!(pr, PrLink::Pr(_)))
            || [&r.reverts, &r.reverted_by].into_iter().any(|l| {
                matches!(
                    l,
                    RevertLink::Commit {
                        pr: PrLink::Pr(_),
                        ..
                    }
                )
            })
    };
    (s.pr.is_some() && view != super::ci::NAME)
        || s.landings().any(landing)
        || (s.landed_at.is_some() && view != LANDED)
        || s.holds.is_some_and(|(_, prs, _)| !prs.is_empty())
        || s.path
            .is_some_and(|(repo, path)| gic_core::xray::path::Ask::takes(repo, path))
        || s.author.is_some_and(searchable)
        || matches!(s.pr, Some(PrAt::Row(pr)) if s.issue.is_none() && closes(pr))
        || s.detail
            .and_then(|d| d.stack_layers.as_ref())
            .is_some_and(|l| l.layers.len() > 1)
        || s.issue.is_some_and(|i| {
            i.record.fixes.as_ref().is_some_and(|f| !f.prs.is_empty())
                || matches!(i.record.parent, Some(Some(_)))
        })
        || s.page.and_then(|p| p.related.as_ref()).is_some_and(|r| {
            !r.sub_issues.issues.is_empty()
                || r.blocked_by.as_ref().is_some_and(|b| !b.issues.is_empty())
        })
}

/// The PR closes an issue, as its links were read.
fn closes(pr: &gic_core::cache::PrSummary) -> bool {
    let links = pr.details.as_ref().and_then(|d| d.links.as_ref());
    links.is_some_and(|(l, _)| !l.issues.is_empty())
}

/// A login a search can name: a word of its grammar.
fn searchable(login: &str) -> bool {
    !login.is_empty()
        && login
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The entries, in the order of the mockup (doc 69): the landing and its
/// CI, what it undoes, the issues, the stack, the author, the path.
fn entries(s: &Subject<'_>, view: &str, viewer: Option<&str>) -> (Vec<Entry>, Cut) {
    let mut out: Vec<Entry> = Vec::new();
    let mut cut: Cut = Vec::new();
    let here = s.repo();
    let mut add = |kind, what: String, state, at_ms, open| {
        if out.iter().filter(|e: &&Entry| e.kind == kind).count() < OF_A_KIND {
            out.push(Entry {
                kind,
                what,
                state,
                at_ms,
                open,
            });
        } else if let Some((_, n)) = cut.iter_mut().find(|(k, _)| *k == kind) {
            *n += 1;
        } else {
            cut.push((kind, 1));
        }
    };
    let held = s.holds.into_iter().flat_map(|(repo, prs, wrote)| {
        let of = move |p: &&gic_core::xray::line::CommitPr| Some(p.number) == wrote;
        let first = prs.iter().filter(of).map(|p| (Kind::Wrote, p));
        let rest = prs.iter().filter(move |p| !of(p));
        first
            .chain(rest.map(|p| (Kind::Holds, p)))
            .map(move |(kind, p)| (kind, repo, p))
    });
    for (kind, repo, p) in held {
        let title = (p.title.as_deref()).map_or(String::new(), |t| format!(" {}", clean(t)));
        let what = format!("{}{title}", reference(repo, p.number, here));
        let open = Open::Pr(repo.to_owned(), p.number, Goal::Pr);
        add(kind, what, Some(pr_state(PrState::Merged)), None, open);
    }
    let landings = || s.landings();
    if view != LANDED {
        for r in landings() {
            let what = format!("{} {}", short(&r.oid), clean(&r.headline));
            let open = Open::Landed(r.repo.clone(), r.oid.clone(), r.landed_at_ms);
            add(Kind::Landed, what, None, None, open);
        }
        if s.landings().next().is_none()
            && let Some((repo, oid, at)) = s.landed_at
        {
            let open = Open::Landed(repo.to_owned(), oid.to_owned(), at);
            add(Kind::Landed, short(oid).to_owned(), None, None, open);
        }
    }
    if view != super::runs::NAME {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for r in landings().filter(|r| has_runs(r)) {
            // A commit inside a push shows its tip's runs (NEX-335): the
            // commits of one push have one entry.
            let oid = r.ci_on.as_ref().unwrap_or(&r.oid);
            if seen.contains(&(r.repo.as_str(), oid.as_str())) {
                continue;
            }
            seen.push((&r.repo, oid));
            let open = Open::Runs(r.repo.clone(), oid.clone(), r.headline.clone());
            let what = format!("on {}", short(oid));
            add(Kind::Runs, what, None, None, open);
        }
    }
    if let Some(pr) = &s.pr
        && view != super::ci::NAME
    {
        let what = reference(pr.repo(), pr.number(), here);
        add(Kind::Checks, what, None, None, of_pr(pr, Goal::Checks));
    }
    for r in landings() {
        let (reverts, reverted) = if s.issue.is_some() {
            (Kind::FixReverts, Kind::FixReverted)
        } else {
            (Kind::Reverts, Kind::RevertedBy)
        };
        fn link(kind: Kind, l: &RevertLink) -> Option<(Kind, &str, PrLink)> {
            match l {
                RevertLink::Commit { oid, pr } => Some((kind, oid, *pr)),
                RevertLink::None | RevertLink::Unknown => None,
            }
        }
        // A squash of several reverts leads to each (#831).
        let also = r
            .reverts_also
            .iter()
            .map(|(oid, pr)| Some((reverts, oid.as_str(), *pr)));
        let links = std::iter::once(link(reverts, &r.reverts))
            .chain(also)
            .chain([link(reverted, &r.reverted_by)])
            .flatten();
        for (kind, oid, pr) in links {
            if let PrLink::Pr(n) = pr {
                let what = format!("{} in {}", reference(&r.repo, n, here), short(oid));
                add(
                    kind,
                    what,
                    None,
                    None,
                    Open::Pr(r.repo.clone(), n, Goal::Pr),
                );
            }
        }
    }
    // The issues it closes: the PR's links as read, and the landing's.
    let mut seen: Vec<(String, u64)> = Vec::new();
    if let Some(PrAt::Row(pr)) = s.pr
        && s.issue.is_none()
        && let Some((links, at)) = pr.details.as_ref().and_then(|d| d.links.as_ref())
    {
        for i in &links.issues {
            seen.push((i.repo.clone(), i.number));
            let what = reference(&i.repo, i.number, here);
            let open = Open::Issue(i.repo.clone(), i.number);
            add(Kind::Fixes, what, None, Some(*at), open);
        }
    }
    // An issue's landing is its fix's: what that closes is the issue.
    for r in landings().filter(|_| s.issue.is_none()) {
        for (repo, n) in &r.closes {
            if !seen.contains(&(repo.clone(), *n)) {
                seen.push((repo.clone(), *n));
                let open = Open::Issue(repo.clone(), *n);
                add(Kind::Fixes, reference(repo, *n, here), None, None, open);
            }
        }
    }
    if let Some(i) = s.issue {
        let at = i.fixes_at_ms;
        for p in i.record.fixes.iter().flat_map(|f| &f.prs) {
            let state = match FixState::of(p) {
                FixState::Merged => ("merged", Tone::Good),
                FixState::Failing => ("CI failing", Tone::Bad),
                FixState::Approved => ("approved", Tone::Good),
                FixState::Open => ("open", Tone::Plain),
                FixState::Draft => ("draft", Tone::Plain),
                FixState::Closed => ("closed", Tone::Plain),
            };
            let repo = &p.repo.full_name;
            let what = reference(repo, p.number, here);
            let open = Open::Pr(repo.clone(), p.number, Goal::Pr);
            add(Kind::FixedBy, what, at.map(|_| state), at, open);
        }
        if let Some(Some(parent)) = &i.record.parent {
            let title = s
                .page
                .and_then(|p| p.parent.as_ref())
                .map(|p| format!(" {}", clean(&p.record.title)))
                .unwrap_or_default();
            let what = format!(
                "{}{title}",
                reference(&parent.full_name, parent.number, here)
            );
            let open = Open::Issue(parent.full_name.clone(), parent.number);
            add(Kind::Parent, what, None, Some(i.fetched_at_ms), open);
        }
    }
    if let Some(related) = s.page.and_then(|p| p.related.as_ref()) {
        let blockers = related.blocked_by.iter().flat_map(|r| &r.issues);
        let subs = related.sub_issues.issues.iter();
        for (kind, (link, stored)) in blockers
            .map(|l| (Kind::Blocker, l))
            .chain(subs.map(|l| (Kind::SubIssue, l)))
        {
            let title = (stored.as_ref())
                .map(|i| format!(" {}", clean(&i.record.title)))
                .unwrap_or_default();
            let state = stored.as_ref().map(issue_state);
            // As old as the older of the link and the state.
            let read = related.fetched_at_ms;
            let at = Some(state.map_or(read, |(_, at)| at.min(read)));
            let state = state.map(|(word, _)| (word, Tone::Plain));
            let what = format!("{}{title}", reference(&link.full_name, link.number, here));
            let open = Open::Issue(link.full_name.clone(), link.number);
            add(kind, what, state, at, open);
        }
    }
    if let (Some(PrAt::Row(pr)), Some(d)) = (s.pr, s.detail)
        && let Some(layers) = &d.stack_layers
    {
        for l in layers
            .layers
            .iter()
            .filter(|l| l.number != pr.pr_ref.number)
        {
            let state = if l.draft && l.state == PrState::Open {
                ("draft", Tone::Plain)
            } else {
                pr_state(l.state)
            };
            let what = format!("#{} {} of {}", l.number, l.position, layers.size);
            let open = Open::Pr(pr.pr_ref.full_name.clone(), l.number, Goal::Pr);
            add(Kind::Layer, what, Some(state), Some(d.fetched_at_ms), open);
        }
    }
    if let Some(login) = s.author.filter(|l| searchable(l)) {
        let open = Open::Search(format!("author:{login}"));
        let what = if viewer.is_some_and(|v| v.eq_ignore_ascii_case(login)) {
            "you: your PRs in the cache".to_owned()
        } else {
            format!("{login}: their PRs in the cache")
        };
        add(Kind::Author, what, None, None, open);
    }
    if let Some((repo, path)) = s.path
        && let Ok(ask) = gic_core::xray::path::Ask::new(repo, path, None)
    {
        add(Kind::Path, clean(path), None, None, Open::Path(ask));
    }
    // What the host counts and gic did not read.
    let mut unread = |kind, total: u64, read: usize| {
        let n = usize::try_from(total)
            .unwrap_or(usize::MAX)
            .saturating_sub(read);
        match cut.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, more)) => *more += n,
            None if n > 0 => cut.push((kind, n)),
            None => {}
        }
    };
    if let Some(f) = s.issue.and_then(|i| i.record.fixes.as_ref()) {
        unread(Kind::FixedBy, f.total, f.prs.len());
    }
    if let Some(r) = s.page.and_then(|p| p.related.as_ref()) {
        unread(
            Kind::SubIssue,
            r.sub_issues.total,
            r.sub_issues.issues.len(),
        );
        if let Some(b) = &r.blocked_by {
            unread(Kind::Blocker, b.total, b.issues.len());
        }
    }
    (out, cut)
}

/// The kinds with more than `OF_A_KIND`, and how many more.
type Cut = Vec<(Kind, usize)>;

/// Landed's name, as the help knows it.
const LANDED: &str = "Landed";

fn of_pr(pr: &PrAt<'_>, goal: Goal) -> Open {
    match pr {
        PrAt::Row(p) => Open::Row(Box::new((*p).clone()), goal),
        PrAt::Number(repo, n) => Open::Pr((*repo).to_owned(), *n, goal),
    }
}

/// The entry last chosen in a kind of view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Last {
    kind: Kind,
    what: String,
}

/// The entries that match the typed text, best first: an entry's letter
/// alone, its name, then what it leads to.
fn matches(entries: &[Entry], query: &str) -> Vec<usize> {
    let q = query.trim();
    let mut found: Vec<(u8, usize)> = entries
        .iter()
        .enumerate()
        .filter_map(|(i, e)| {
            let (letter, name) = e.kind.words();
            let rank = if q.eq_ignore_ascii_case(letter.encode_utf8(&mut [0; 4])) {
                Some(0)
            } else {
                crate::keys::rank(name, q)
                    .or_else(|| crate::keys::rank(&e.what, q).map(|r| r + 4))
                    .map(|r| r + 1)
            };
            rank.map(|r| (r, i))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, i)| i).collect()
}

#[derive(Debug)]
pub struct GoTo {
    entries: Vec<Entry>,
    cut: Cut,
    filter: Filter,
}

/// What a key did.
pub enum Did {
    Open,
    /// It closes; the entry the cursor was on, for the next opening.
    Closed(Option<Last>),
    Chosen(Last, Box<Action>),
}

impl GoTo {
    /// Open on the entry last chosen in this kind of view, else on one of
    /// its kind, else on the first. `None`: the subject leads nowhere.
    pub fn open(
        s: &Subject<'_>,
        view: &str,
        viewer: Option<&str>,
        last: Option<&Last>,
    ) -> Option<Self> {
        let (entries, cut) = entries(s, view, viewer);
        if entries.is_empty() {
            return None;
        }
        let at = last
            .and_then(|l| {
                let same = |e: &Entry| e.kind == l.kind && e.what == l.what;
                (entries.iter().position(same))
                    .or_else(|| entries.iter().position(|e| e.kind == l.kind))
            })
            .unwrap_or(0);
        Some(Self {
            entries,
            cut,
            filter: Filter::at(Choice::at(at)),
        })
    }

    fn last(&self, row: Option<usize>) -> Option<Last> {
        let i = *matches(&self.entries, self.filter.query()).get(row?)?;
        let e = &self.entries[i];
        Some(Last {
            kind: e.kind,
            what: e.what.clone(),
        })
    }

    pub fn key(
        &mut self,
        key: KeyEvent,
        now_ms: i64,
        tz: &TimeZone,
        queries: &std::sync::Arc<std::sync::atomic::AtomicU64>,
    ) -> Did {
        let entries = &self.entries;
        match self.filter.key(key, |q| matches(entries, q).len()) {
            Step::Open => Did::Open,
            Step::Closed(row) => Did::Closed(self.last(row)),
            Step::Chosen(row) => {
                let at =
                    row.and_then(|r| matches(&self.entries, self.filter.query()).get(r).copied());
                let Some(e) = at.map(|i| &self.entries[i]) else {
                    return Did::Open;
                };
                let last = Last {
                    kind: e.kind,
                    what: e.what.clone(),
                };
                let action = act(&e.open, now_ms, tz, queries);
                Did::Chosen(last, Box::new(action))
            }
        }
    }

    pub fn paste(&mut self, text: &str) {
        self.filter.paste(text);
    }

    pub fn render(&self, frame: &mut Frame, area: Rect, t: &Theme, now_ms: i64) {
        let inner = usize::from(area.width.saturating_sub(4).min(MAX_WIDTH)).saturating_sub(3);
        let name_w = 14;
        let tail = |e: &Entry| -> (String, Style) {
            let (word, style) = match e.state {
                Some((w, Tone::Good)) => (w, t.good),
                Some((w, Tone::Bad)) => (w, t.alert),
                Some((w, Tone::Plain)) => (w, t.muted),
                None => ("", t.muted),
            };
            let old = e.at_ms.filter(|at| now_ms - at > OLD_MS);
            match (old, word.is_empty()) {
                (Some(at), true) => (format!("as of {}", ago(now_ms, at)), t.warn),
                (Some(at), false) => (format!("{word} · as of {}", ago(now_ms, at)), t.warn),
                (None, _) => (word.to_owned(), style),
            }
        };
        let found = matches(&self.entries, self.filter.query());
        // Beside the last one of a kind: how many more there are.
        let more = |row: usize, e: &Entry| {
            let (_, n) = self.cut.iter().find(|(kind, _)| *kind == e.kind)?;
            let last = |i: &usize| self.entries[*i].kind == e.kind;
            (found.iter().rposition(last) == Some(row)).then(|| format!("{n} more"))
        };
        let lines = (found.iter())
            .enumerate()
            .map(|(row, i)| {
                let e = &self.entries[*i];
                let (letter, name) = e.kind.words();
                let (mut tail, style) = tail(e);
                if let Some(more) = more(row, e) {
                    tail = if tail.is_empty() {
                        more
                    } else {
                        format!("{tail} · {more}")
                    };
                }
                let tail_w = width(&tail);
                let room = inner
                    .saturating_sub(5 + name_w + 1)
                    .saturating_sub(if tail_w > 0 { tail_w + 2 } else { 0 });
                let what = fit(&e.what, room, t.icons.ellipsis);
                let pad = " ".repeat(room.saturating_sub(width(&what)));
                let mut spans = vec![
                    Span::raw("  "),
                    Span::styled(format!("{letter}  "), t.key),
                    Span::styled(format!("{name:<name_w$} "), t.muted),
                    Span::styled(format!("{what}{pad}"), t.body),
                ];
                if tail_w > 0 {
                    spans.push(Span::styled(format!("  {tail}"), style));
                }
                (Line::from(spans), Some(row))
            })
            .collect();
        let look = Look {
            title: TITLE,
            keys: KEYS,
            prefix: " . ",
            max_width: MAX_WIDTH,
            max_rows: ROWS,
            empty: " nothing matches",
            column: 0,
        };
        self.filter.render(frame, area, t, &look, lines);
    }
}

/// The action that opens it, on top of the view: Esc comes back to the
/// same row.
fn act(
    open: &Open,
    now_ms: i64,
    tz: &TimeZone,
    queries: &std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> Action {
    match open.clone() {
        Open::Landed(repo, oid, at) => Action::Push(Box::new(LandedView::at(
            &repo,
            &oid,
            at,
            now_ms,
            tz.clone(),
        ))),
        Open::Runs(repo, oid, title) => {
            Action::Push(Box::new(RunsView::new(repo, oid, title, tz.clone())))
        }
        Open::Pr(repo, number, goal) => PrAt::Number(&repo, number).open(goal),
        Open::Row(pr, goal) => goal.open(pr),
        Open::Issue(full_name, number) => Action::OpenIssue(
            Box::new(IssueTarget::Ref {
                host: None,
                full_name,
                number,
            }),
            None,
        ),
        Open::Search(query) => Action::Push(Box::new(
            super::search::SearchView::new(&query, tz.clone(), queries.clone()).reading(),
        )),
        Open::Path(ask) => Action::Push(Box::new(PathView::new(ask))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A path that the path view does not take leads nowhere, so the key
    /// is not offered for it.
    #[test]
    fn a_path_the_path_view_refuses_leads_nowhere() {
        let offered = |path| {
            let s = Subject {
                path: Some(("org/app", path)),
                ..Subject::default()
            };
            assert_eq!(leads(&s, ""), !entries(&s, "", None).0.is_empty(), "{path}");
            leads(&s, "")
        };
        assert!(offered("src/main.rs"));
        assert!(!offered("src/../main.rs"));
        assert!(!offered("src/a\u{7}b.rs"));
        assert!(!offered(""));
    }
}
