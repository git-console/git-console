//! The Following tab of `:next` (NEX-438, doc 69, section 7): what is
//! followed, off track first, then on the way, then arrived. Its rows, its
//! cursor and how it draws; `:next` holds its keys.

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::followed::{FollowedRow, FollowedView, LIMIT, What};
use gic_core::issues::Fix;
use gic_core::scope::{Active, People, Scope, Who};
use gic_core::session::PrNumber;
use gic_core::standing::Follow;
use gic_proto::{IssueId, PrId};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::columns::{self, Repos};
use super::filter_line::{self, FilterLine};
use super::follow::{self, Approval, CELLS, ReadyPrs};
use super::preview::{self, Below};
use super::rows::{Gone, Kind, Rows};
use super::status::ViewAge;
use super::text::{clean, fit, right, width};
use super::{Ctx, form};
use crate::format::{AGO_W, ago};
use crate::subject::{self, PrAt, Subject};
use crate::theme::Theme;

/// What a row is, across reads.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Pr(PrId),
    Issue(IssueId),
}

impl Key {
    fn of(row: &FollowedRow) -> Self {
        match &row.what {
            What::Pr(id, _) => Self::Pr(id.clone()),
            What::Issue(id, _) => Self::Issue(id.clone()),
        }
    }

    fn is(&self, row: &FollowedRow) -> bool {
        match (self, &row.what) {
            (Self::Pr(a), What::Pr(b, _)) => a == b,
            (Self::Issue(a), What::Issue(b, _)) => a == b,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Group {
    OffTrack,
    OnTheWay,
    Arrived,
}

impl Group {
    const ALL: [Self; 3] = [Self::OffTrack, Self::OnTheWay, Self::Arrived];

    fn name(self) -> &'static str {
        match self {
            Self::OffTrack => "OFF TRACK",
            Self::OnTheWay => "ON THE WAY",
            Self::Arrived => "ARRIVED",
        }
    }
}

/// Where a row stands. Off needs a fact, and an end is one: what is not
/// known after it does not undo it. All else that is not known is on the
/// way, and says that it is not known.
fn group(row: &FollowedRow) -> Group {
    if row.off() {
        Group::OffTrack
    } else if row.ended() {
        Group::Arrived
    } else {
        Group::OnTheWay
    }
}

/// A line of the tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Place {
    Head(Group, usize),
    Row(usize),
}

impl Place {
    fn kind(self) -> Kind {
        match self {
            Self::Head(..) => Kind::Head,
            Self::Row(_) => Kind::Item,
        }
    }
}

/// The lines of the rows at `of`: each group that has rows, the newest
/// change of a group first; one with no known time is last. Equal ones by
/// their key, so a read that changes nothing moves nothing.
fn layout(rows: &[FollowedRow], of: &[usize]) -> Vec<Place> {
    let since = |i: usize| rows[i].standing.as_ref().and_then(|s| s.since_ms);
    let key = |i: usize| match &rows[i].what {
        What::Pr(id, _) => (0, id.repo_db_id, id.number),
        What::Issue(id, _) => (1, id.repo_db_id, id.number),
    };
    let mut out = Vec::with_capacity(of.len() + Group::ALL.len());
    for g in Group::ALL {
        let mut of: Vec<usize> = (of.iter().copied())
            .filter(|&i| group(&rows[i]) == g)
            .collect();
        of.sort_by_key(|&i| (std::cmp::Reverse(since(i)), key(i)));
        if !of.is_empty() {
            out.push(Place::Head(g, of.len()));
            out.extend(of.into_iter().map(Place::Row));
        }
    }
    out
}

/// An issue's fix as the issues view names it: `#4812+1`, with its repo
/// when that is another one, `?` before it when another PR can come first.
fn fix_name(row: &FollowedRow) -> Option<String> {
    let Some(Fix::Pr { others, sure, .. }) = row.fix() else {
        return None;
    };
    let pr = row.fix_pr()?;
    let repo = if pr.repo.full_name.eq_ignore_ascii_case(&row.repo) {
        String::new()
    } else {
        clean(&pr.repo.full_name)
    };
    let sure = if sure { "" } else { "? " };
    let others = match others {
        0 => String::new(),
        n => format!("+{n}"),
    };
    Some(format!("{sure}{repo}#{}{others}", pr.number))
}

/// Whether the row's PR, or its issue's fix, is approved and waits for
/// its merge (NEX-449), from the PR's own stored row, which the standing
/// rests on too. Never from the read of an issue's closing PRs: that one
/// can be older, or newer, than the standing beside it. No detail is read
/// here: that GitHub can merge it, and since when, comes from the queue.
fn approval(row: &FollowedRow, ready: &ReadyPrs, now_ms: i64) -> (Approval, Option<i64>) {
    let pr = match &row.what {
        What::Pr(_, pr) => pr,
        What::Issue(..) => &row.fix_row,
    };
    ready.approval(pr.as_deref(), now_ms)
}

/// Since when the row is where its words say. `None`: not known.
fn since(row: &FollowedRow, ready: &ReadyPrs, now_ms: i64) -> Option<i64> {
    follow::since(row.standing.as_ref(), approval(row, ready, now_ms), now_ms)
}

/// Where a row is now, in words that fit `cols`. An issue names its fix;
/// with none, its own state, or why no fix is known.
fn words(row: &FollowedRow, ready: &ReadyPrs, cols: usize, now_ms: i64, t: &Theme) -> String {
    let (approval, _) = approval(row, ready, now_ms);
    let of = |cols| follow::words(row.standing.as_ref(), approval, cols, now_ms, t);
    let What::Issue(_, issue) = &row.what else {
        return of(cols);
    };
    let own = |long: &str, short: &str| {
        if width(long) <= cols {
            return long.to_owned();
        }
        fit(short, cols, t.icons.ellipsis).trim_end().to_owned()
    };
    if let Some(name) = fix_name(row).filter(|_| !row.ended() || row.standing.is_some()) {
        // Narrow, it still says that these are the words of a fix.
        let heads = [format!("fix {name} \u{b7} "), "fix \u{b7} ".to_owned()];
        let said = |h: &String| format!("{h}{}", of(cols.saturating_sub(width(h))));
        let named = said(&heads[0]);
        let cut = width(&named) > cols || named.contains(t.icons.ellipsis);
        let said = if cut { said(&heads[1]) } else { named };
        return if width(&said) <= cols {
            said
        } else {
            fit(&said, cols, t.icons.ellipsis).trim_end().to_owned()
        };
    }
    let Some(issue) = issue else {
        return own(
            "the issue and its closing PRs were not read",
            "issue not read",
        );
    };
    if row.ended() {
        let said = issue.standing().words();
        return own(said, said.trim_start_matches("closed as "));
    }
    let short = match row.fix() {
        Some(Fix::None) => "no linked PR read",
        _ => "fixes not read",
    };
    // An old read of the closing PRs says its age (#900).
    match row.fixes_old_at(now_ms) {
        Some(at) => follow::aged(subject::no_fix(issue), short, at, cols, now_ms, t),
        None => own(subject::no_fix(issue), short),
    }
}

/// The tone of a row's words.
fn tone(row: &FollowedRow, t: &Theme) -> ratatui::style::Style {
    match row.standing {
        Some(_) => follow::tone(row.standing.as_ref(), t),
        None => t.muted,
    }
}

/// The row's cells. An issue that no PR closes has no path: `None`.
fn cells(row: &FollowedRow, now_ms: i64, t: &Theme) -> Option<Vec<Span<'static>>> {
    // The rule of every view (`gic_core::followed::has_path`).
    row.has_path()
        .then(|| follow::path(row.standing.as_ref(), now_ms, t).to_vec())
}

/// The widths of the columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    reference: usize,
    title: usize,
    words: usize,
}

/// Cells before the reference: the cursor, a space.
const LEAD: usize = 2;
const GAP: usize = columns::GAP;
const REFERENCE: usize = 24;
const REFERENCE_MIN: usize = 12;
/// From `WIDE` cells the title has at least this many.
const WIDE: usize = 78;
const TITLE: usize = 20;
const TITLE_MIN: usize = 12;
const TITLE_GOOD: usize = 40;
/// The short words.
const WORDS_MIN: usize = 18;
const WORDS: usize = 44;

impl Columns {
    /// The title first: it says what the row is, and the preview has the
    /// words in full. Then the words in their short form, then the
    /// reference; what is left goes to the title until it reads well, to
    /// the words in their long form, to the title, up to the longest one
    /// (past it the path would stand far from its row, NEX-451), and to
    /// the widest words.
    /// `widest` is the rows' widest reference, words and title.
    fn of(widest: (usize, usize, usize), cols: usize) -> Self {
        // One free cell at the end.
        let fixed = LEAD + GAP + CELLS + GAP + GAP + AGO_W + 1;
        let mut reference = widest.0.clamp(9, REFERENCE);
        let mut words = widest.1.clamp("WHERE IT IS NOW".len(), WORDS_MIN);
        let free = cols.saturating_sub(fixed);
        let title = if cols >= WIDE {
            let short = (reference + GAP + TITLE + words).saturating_sub(free);
            reference -= short.min(reference.saturating_sub(REFERENCE_MIN));
            free.saturating_sub(reference + GAP + words).min(TITLE)
        } else {
            match free.saturating_sub(reference + GAP + words) {
                n if n < TITLE_MIN => 0,
                n => n.min(TITLE),
            }
        };
        let gap = if title == 0 { 0 } else { GAP };
        let mut left = free.saturating_sub(reference + gap + title + words);
        let mut title = title;
        let mut give = |to: &mut usize, most: usize| {
            let n = left.min(most.saturating_sub(*to));
            *to += n;
            left -= n;
        };
        if title > 0 {
            give(&mut title, TITLE_GOOD);
        }
        give(&mut words, widest.1.min(WORDS));
        if title > 0 {
            give(&mut title, widest.2);
            give(&mut words, widest.1);
        } else {
            give(&mut words, usize::MAX);
        }
        // Too narrow for all of it: the words are cut last of all.
        let used = fixed + reference + gap + title + words;
        reference -= used.saturating_sub(cols).min(reference);
        Self {
            reference,
            title,
            words,
        }
    }

    /// The heads of the columns.
    fn heads(self, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut s = format!("{}{}  ", " ".repeat(LEAD), fit("PR", self.reference, ell));
        if self.title > 0 {
            s.push_str(&fit("TITLE", self.title, ell));
            s.push_str("  ");
        }
        s.push_str(&fit(follow::PATH_HEAD, CELLS, ell));
        s.push_str("  ");
        s.push_str(&fit("WHERE IT IS NOW", self.words, ell));
        s.push_str("  ");
        s.push_str(&right("SINCE", AGO_W, ell));
        Line::styled(s, t.faint)
    }
}

/// The rows that show, and those that the scope hides. A muted change is
/// not followed.
fn held(view: &FollowedView, scope: Option<&Scope>) -> (Vec<usize>, Vec<usize>) {
    (0..view.rows.len())
        .filter(|&i| view.rows[i].follow != Follow::Muted)
        .partition(|&i| scope.is_none_or(|s| view.rows[i].in_scope(s)))
}

/// What stands before the title of a row that is not a PR.
fn kind_mark(row: &FollowedRow) -> &'static str {
    match row.what {
        What::Issue(..) => "[issue] ",
        What::Pr(..) => "",
    }
}

/// What is said of some rows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Counts {
    rows: usize,
    off: usize,
    not_known: usize,
}

impl Counts {
    fn of(view: &FollowedView, of: &[usize]) -> Self {
        let count =
            |is: &dyn Fn(&FollowedRow) -> bool| of.iter().filter(|&&i| is(&view.rows[i])).count();
        Self {
            rows: of.len(),
            off: count(&|r| group(r) == Group::OffTrack),
            not_known: count(&FollowedRow::not_known),
        }
    }
}

/// The age of the rows at `of`, as of `now_ms`: the oldest read from the
/// host that one of them rests on, also an issue's read of its closing
/// PRs when no standing holds it (#900). A row with old facts says its
/// own age. Old is decided at draw time (`old_at`, review of #937), as
/// the cells do: no allocation, one comparison per row.
fn age(view: &FollowedView, of: &[usize], now_ms: i64) -> Option<i64> {
    let as_of = |i: &usize| {
        let row = &view.rows[*i];
        match &row.standing {
            Some(s) => s.as_of_ms.filter(|_| s.old_at(now_ms).is_none()),
            None => row
                .fixes_as_of()
                .filter(|_| row.fixes_old_at(now_ms).is_none()),
        }
    };
    of.iter().filter_map(as_of).min()
}

/// The words for an age that is not known.
pub const NO_AGE: &str = "age not known";

/// `2 off track, 3 ?, 1 off outside, 3m ago`: what the palette says of
/// the tab. `None`: no pass has read all of it yet.
pub fn note(view: &FollowedView, now_ms: i64, scope: &Active) -> Option<String> {
    view.read_at_ms?;
    let (shown, hidden) = held(view, scope.scope());
    let (here, out) = (Counts::of(view, &shown), Counts::of(view, &hidden));
    let mut parts = vec![format!("{} off track", here.off)];
    if here.not_known > 0 {
        parts.push(format!("{} ?", here.not_known));
    }
    if out.off > 0 {
        parts.push(format!("{} off outside", out.off));
    }
    parts.push(age(view, &shown, now_ms).map_or(NO_AGE.to_owned(), |at| ago(now_ms, at)));
    Some(parts.join(", "))
}

/// The tab, from the last read of what is followed.
pub struct Following {
    view: Arc<FollowedView>,
    /// What the scope narrows the rows to.
    scope: Active,
    /// The `/` filter, and the rows that pass it and the scope.
    query: Option<FilterLine<FollowedRow>>,
    passing: Vec<usize>,
    /// What `/` may show, and what of its matches the scope hides.
    here: Counts,
    outside: Counts,
    /// A row shown leads to a PR.
    any_pr: bool,
    /// The rows that `/` may show.
    held: Vec<usize>,
    layout: Vec<Place>,
    list: Rows<Key>,
    /// Rows that a read put off track, not chosen since.
    marks: HashSet<Key>,
    repos: Repos,
    /// What the queue knows to be ready to merge.
    ready: Arc<ReadyPrs>,
    /// The widest reference, words and title; measured at the first frame after a
    /// change.
    widest: Cell<Option<(usize, usize, usize)>>,
    /// The local time zone (ADR 0020): main CI's clock time is said in it.
    tz: jiff::tz::TimeZone,
}

impl Following {
    pub fn new(view: Arc<FollowedView>, scope: &Active) -> Self {
        let mut out = Self {
            view,
            scope: scope.clone(),
            query: None,
            passing: Vec::new(),
            here: Counts::default(),
            outside: Counts::default(),
            any_pr: false,
            held: Vec::new(),
            layout: Vec::new(),
            list: Rows::default(),
            marks: HashSet::new(),
            repos: Repos::default(),
            ready: Arc::default(),
            widest: Cell::new(None),
            tz: jiff::tz::TimeZone::UTC,
        };
        out.rebuild(Gone::Place);
        out
    }

    /// The local time zone, for the clock time of main CI (#669). The app
    /// loads it before the first frame (ADR 0020).
    pub fn with_zone(mut self, tz: jiff::tz::TimeZone) -> Self {
        self.tz = tz;
        self
    }

    /// A new read. The cursor keeps its change; when it is gone, its
    /// place. A change that went off track since the read before is
    /// marked until it is chosen, as the queue's changes.
    pub fn set(&mut self, view: Arc<FollowedView>) {
        let off = |v: &FollowedView| -> HashSet<Key> {
            (v.rows.iter())
                .filter(|r| group(r) == Group::OffTrack)
                .map(Key::of)
                .collect()
        };
        let (old, new) = (off(&self.view), off(&view));
        // Nothing is new in the first whole read.
        if self.view.read_at_ms.is_some() {
            self.marks.extend(new.difference(&old).cloned());
        }
        self.marks.retain(|k| new.contains(k));
        self.view = view;
        self.rebuild(Gone::Place);
    }

    /// A new queue: the words and the times of PRs that are ready.
    pub fn set_ready(&mut self, ready: Arc<ReadyPrs>) {
        self.ready = ready;
        self.widest.set(None);
    }

    pub fn set_scope(&mut self, scope: &Active) {
        self.scope = scope.clone();
        self.rebuild(Gone::Place);
    }

    /// The rows again; `gone` says where the cursor goes when its row
    /// went. The scope does not hold under a filter that asks for a repo
    /// outside it (NEX-321).
    fn rebuild(&mut self, gone: Gone) {
        let rows = &self.view.rows;
        let filter = self.query.as_ref().map(FilterLine::applied);
        let scope = match filter {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        // No term reads the clock.
        let passes = |i: &usize| filter.is_none_or(|f| f.matches(&rows[*i], 0));
        let (shown, hidden) = held(&self.view, scope);
        let hidden: Vec<usize> = hidden.into_iter().filter(passes).collect();
        self.here = Counts::of(&self.view, &shown);
        self.outside = Counts::of(&self.view, &hidden);
        self.passing = shown.iter().copied().filter(passes).collect();
        self.any_pr = (self.passing.iter()).any(|&i| rows[i].pr().is_some());
        self.layout = layout(rows, &self.passing);
        // The columns fit what the tab holds, not what `/` shows of it.
        self.repos = Repos::of(shown.iter().map(|&i| rows[i].repo.as_str()));
        self.held = shown;
        self.widest.set(None);
        let kind = |i: usize| self.layout[i].kind();
        let find = |key: &Key| {
            (self.layout.iter()).position(|p| matches!(*p, Place::Row(i) if key.is(&rows[i])))
        };
        let at = (self.list).placed(gone, self.layout.len(), kind, find);
        self.go(at);
    }

    /// The cursor on line `at`.
    fn go(&mut self, at: Option<usize>) {
        let row = at.and_then(|at| self.row_at(at));
        let key = row.map(|i| Key::of(&self.view.rows[i]));
        self.list.put(at, key);
    }

    fn row_at(&self, at: usize) -> Option<usize> {
        match *self.layout.get(at)? {
            Place::Row(i) => Some(i),
            Place::Head(..) => None,
        }
    }

    /// A key that moves.
    pub fn moves(&mut self, code: KeyCode) {
        let kind = |i: usize| self.layout[i].kind();
        let at = self.list.moved(code, self.layout.len(), kind);
        self.go(at);
    }

    /// The chosen row is seen: its mark goes.
    pub fn chosen_is_seen(&mut self) {
        if let Some(key) = self.list.key() {
            self.marks.remove(key);
        }
    }

    /// The cursor on this PR or issue; `false` when no row shows it. A
    /// filter that hides it goes: it was asked for by itself. Not when the
    /// scope hides it without the filter: the filter stays, and so does the
    /// cursor (review of #827).
    pub fn show(&mut self, repo: &str, number: u64) -> bool {
        let find = |f: &Self| {
            f.layout.iter().position(|p| {
                let Place::Row(i) = *p else { return false };
                let row = &f.view.rows[i];
                row.number() == number && row.repo.eq_ignore_ascii_case(repo)
            })
        };
        let mut at = find(self);
        let scope = self.scope.scope();
        let hidden = |i: &usize| {
            let row = &self.view.rows[*i];
            row.number() == number
                && row.repo.eq_ignore_ascii_case(repo)
                && scope.is_none_or(|s| row.in_scope(s))
        };
        if at.is_none() && self.held.iter().any(hidden) {
            self.clear();
            at = find(self);
        }
        if at.is_some() {
            self.go(at);
        }
        at.is_some()
    }

    pub fn chosen(&self) -> Option<&FollowedRow> {
        self.row_at(self.list.at()).map(|i| &self.view.rows[i])
    }

    /// What the cursor is on.
    pub fn subject(&self) -> Subject<'_> {
        let Some(row) = self.chosen() else {
            return Subject::default();
        };
        match &row.what {
            What::Pr(_, Some(pr)) => Subject::of_pr(pr),
            What::Issue(_, Some(issue)) => Subject::of_issue(issue),
            What::Pr(_, None) | What::Issue(_, None) => Subject {
                pr: row.pr().map(|(repo, number)| PrAt::Number(repo, number)),
                ..Subject::default()
            },
        }
    }

    /// The change of the chosen row, also when it is not stored (NEX-438).
    pub fn chosen_key(&self) -> Option<gic_core::follows::Key> {
        Some(match &self.chosen()?.what {
            What::Pr(id, _) => gic_core::follows::Key::Pr(id.clone()),
            What::Issue(id, _) => gic_core::follows::Key::Issue(id.clone()),
        })
    }

    /// The stored PR of the chosen row.
    pub fn chosen_pr(&self) -> Option<&gic_core::cache::PrSummary> {
        match &self.chosen()?.what {
            What::Pr(_, pr) => pr.as_deref(),
            What::Issue(..) => None,
        }
    }

    pub fn any_pr(&self) -> bool {
        self.any_pr
    }

    /// How many rows show; `None` until a pass read all of them.
    pub fn held(&self) -> Option<usize> {
        self.view.read_at_ms.map(|_| self.here.rows)
    }

    /// The age of the rows shown, as of `now_ms` (the frame's).
    pub fn age(&self, now_ms: i64) -> Option<i64> {
        age(&self.view, &self.held, now_ms)
    }

    pub fn problem(&self) -> Option<&str> {
        self.view.problem.as_deref()
    }

    pub fn query(&self) -> Option<&FilterLine<FollowedRow>> {
        self.query.as_ref()
    }

    /// The filter that has the keys.
    pub fn editing(&mut self) -> Option<&mut FilterLine<FollowedRow>> {
        self.query.as_mut().filter(|q| q.editing())
    }

    /// `/`: the keys to the filter.
    pub fn filter(&mut self) {
        self.query.get_or_insert_with(FilterLine::new).edit();
    }

    /// No filter.
    pub fn clear(&mut self) {
        self.query = None;
        self.rebuild(Gone::Place);
    }

    /// A word of the facet picker, in or out of the filter.
    pub fn toggle(&mut self, word: &str) {
        let step = filter_line::toggle(&mut self.query, word);
        self.step(step);
    }

    /// What a key did to the filter.
    pub fn step(&mut self, step: filter_line::Step) {
        match step {
            filter_line::Step::Changed => self.rebuild(Gone::First),
            filter_line::Step::Cleared => self.clear(),
            filter_line::Step::Move(code) => self.moves(code),
            filter_line::Step::Kept => {}
        }
    }

    /// The values of the rows that show, for the picker.
    pub fn facets(&self) -> gic_core::filter::Facets {
        let rows = self.passing.iter().map(|&i| &self.view.rows[i]);
        gic_core::filter::Facets::for_rows(rows, 0)
    }

    /// How many rows `/` shows, of how many.
    pub fn matched(&self) -> (usize, usize) {
        (self.passing.len(), self.here.rows)
    }

    /// The repos and authors of the followed changes that pass the filter,
    /// in the scope or not.
    pub fn all(&self) -> impl Iterator<Item = (&str, Who<'_>)> {
        let filter = self.query.as_ref().map(FilterLine::applied);
        (self.view.rows.iter())
            .filter(|r| r.follow != Follow::Muted)
            .filter(move |r| filter.is_none_or(|f| f.matches(r, 0)))
            .map(|r| (r.repo.as_str(), r.who()))
    }

    /// `2 off`, or `2 off, 3 ?` when the track of some is not known.
    /// `None` until a pass read all of them.
    pub fn track(&self) -> Option<String> {
        self.view.read_at_ms?;
        Some(match self.here.not_known {
            0 => format!("{} off", self.here.off),
            n => format!("{} off, {n} ?", self.here.off),
        })
    }

    /// `7 followed`, filtered `3 of 7 followed`. With a scope, what it
    /// hides first: the header cuts the end. `None` until a pass read all
    /// of them.
    pub fn showing(&self) -> Option<String> {
        self.view.read_at_ms?;
        let here = match self.matched() {
            (n, all) if n == all => all.to_string(),
            (n, all) => format!("{n} of {all}"),
        };
        Some(match (self.outside.rows, self.outside.off) {
            (0, _) => format!("{here} followed"),
            (n, 0) => format!("{n} outside, {here} here"),
            (n, off) => format!("{n} outside ({off} off), {here} here"),
        })
    }

    /// What follows the tabs: what the limit holds out.
    pub fn more(&self, t: &Theme) -> Vec<Span<'static>> {
        let text = match self.view.held_out {
            Some(0) => return Vec::new(),
            Some(n) => format!(" \u{b7} {n} more held out, the limit is {LIMIT}"),
            None if self.view.rows.len() >= LIMIT => {
                format!(" \u{b7} the limit of {LIMIT} can hold out more")
            }
            None => return Vec::new(),
        };
        vec![Span::styled(text, t.warn)]
    }

    /// What the scope hides is never silent, and what of it is off track.
    fn outside_line(&self, cols: usize, t: &Theme) -> Option<Line<'static>> {
        let Counts { rows, off, .. } = self.outside;
        let hidden = self.scope.scope().filter(|_| rows > 0).map(|s| {
            let off = match off {
                0 => String::new(),
                n => format!(" ({n} off track)"),
            };
            let label = clean(s.label());
            format!("{rows} more followed{off} outside scope {label}")
        });
        let scope = match self.query.as_ref().map(FilterLine::applied) {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        super::scope_line("   ", hidden, scope, People::PRS, cols, t)
    }

    /// What the pane reads below its top block: the row's PR.
    pub fn below(&self) -> Below<'static> {
        Below::Key(self.chosen().and_then(|r| r.pr()).map(|(repo, number)| {
            preview::Key::Number(PrNumber {
                repo: repo.to_owned(),
                number,
            })
        }))
    }

    fn preview_top(&self, row: &FollowedRow, ctx: &Ctx<'_>, w: preview::Cols) -> preview::Top {
        let t = ctx.theme;
        let how = match row.follow {
            Follow::Auto => "yours",
            Follow::Chosen => "you follow it",
            Follow::Muted => "muted",
        };
        let mut name = vec![format!("{}#{}", clean(&row.repo), row.number())];
        if let What::Issue(_, issue) = &row.what {
            name.push("issue".to_owned());
            name.extend(issue.as_ref().map(|i| i.standing().words().to_owned()));
        }
        name.push(how.to_owned());
        let name = Line::styled(name.join(" \u{b7} "), t.muted);
        let mut lines = preview::padded(&name, w.whole);
        lines.push(Line::raw(""));
        let mut path = cells(row, ctx.now_ms, t).unwrap_or_default();
        let said = words(row, &self.ready, usize::MAX, ctx.now_ms, t);
        if !path.is_empty() {
            path.push(Span::raw("  "));
        }
        path.push(Span::styled(said, tone(row, t)));
        lines.extend(preview::fact("Path", path, w.fact, t));
        let room = preview::fact_room(w.fact);
        if let Some(waits) = usual_wait(row, room, ctx.now_ms, &self.tz, t) {
            lines.extend(preview::fact("", preview::joined(waits), w.fact, t));
        }
        let standing = row.standing.as_ref();
        // With no standing, an issue's row rests on its read of the
        // closing PRs (#900).
        let as_of = standing.map_or_else(|| row.fixes_as_of(), |s| s.as_of_ms);
        // An approved PR: its standing says when it came to review, and the
        // queue since when it is ready.
        let at = since(row, &self.ready, ctx.now_ms);
        let came = match at {
            Some(_) => "since",
            None => "in review since",
        };
        // The pane's last row says the age of a stored PR's row (NEX-449).
        let row_ms = match &row.what {
            What::Pr(_, Some(pr)) => Some(pr.fetched_at_ms),
            What::Pr(_, None) | What::Issue(..) => None,
        };
        let as_of = as_of.and_then(|at| match row_ms {
            Some(row_ms) => ViewAge::new(ctx.now_ms, row_ms).of(at),
            None => Some(format!("as of {}", ago(ctx.now_ms, at))),
        });
        let since = at.or_else(|| standing.and_then(|s| s.since_ms));
        let since = since.map(|at| format!("{came} {}", ago(ctx.now_ms, at)));
        let when: Vec<String> = since.into_iter().chain(as_of).collect();
        if !when.is_empty() {
            let when = vec![Span::styled(when.join(" \u{b7} "), t.muted)];
            lines.extend(preview::fact("When", when, w.fact, t));
        }
        preview::Top {
            title: row.title().map(str::to_owned),
            lines,
            ..preview::Top::default()
        }
    }

    /// The widest reference, words and title, not measured in each frame.
    fn widest(&self, now_ms: i64, t: &Theme) -> (usize, usize, usize) {
        if let Some(w) = self.widest.get() {
            return w;
        }
        let rows = self.held.iter().map(|&i| &self.view.rows[i]);
        let mut w = (0, 0, 0);
        for r in rows {
            let reference = columns::cells(self.repos.shown(&r.repo)) + columns::number(r.number());
            w.0 = w.0.max(reference);
            w.1 =
                w.1.max(width(&words(r, &self.ready, usize::MAX, now_ms, t)));
            let title = r.title().map_or(0, columns::cells);
            w.2 = w.2.max(width(kind_mark(r)) + title);
        }
        self.widest.set(Some(w));
        w
    }

    pub fn render(&self, frame: &mut Frame, body: Rect, ctx: &Ctx<'_>, pane: &preview::Pane) {
        let t = ctx.theme;
        let within = match self.scope.scope().filter(|_| self.outside.rows > 0) {
            Some(s) => format!(" in scope {}", clean(s.label())),
            None => String::new(),
        };
        if self.passing.is_empty() && self.here.rows > 0 {
            let query = self.query.as_ref().map_or("", FilterLine::text);
            let line = form::no_match("followed change", query, &within, &[], t);
            let outside = self.outside_line(usize::MAX, t);
            form::draw(frame, body, std::iter::once(line).chain(outside).collect());
            return;
        }
        if self.here.rows == 0 {
            let says = match self.view.read_at_ms {
                Some(_) => format!("Nothing is followed{within}"),
                None => "What is followed is not read yet".to_owned(),
            };
            let outside = self.outside_line(usize::MAX, t);
            let says = match ctx.blocked.filter(|_| self.view.read_at_ms.is_none()) {
                Some(blocked) => blocked.not_read(t),
                None => form::says(&says, &[], t),
            };
            let lines = std::iter::once(says).chain(outside);
            form::draw(frame, body, lines.collect());
            return;
        }
        let outside = self.outside_line(usize::from(body.width), t);
        let [body, below] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(crate::components::text::Row(line), below);
        }
        let body = match self.chosen() {
            Some(row) if pane.on() => pane.render(
                frame,
                body,
                |w| self.preview_top(row, ctx, w),
                self.below(),
                ctx,
            ),
            _ => body,
        };
        let c = Columns::of(self.widest(ctx.now_ms, t), usize::from(body.width.max(1)));
        let [heads, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(crate::components::text::Row(c.heads(t)), heads);
        let height = usize::from(body.height).max(1);
        let kind = |i: usize| self.layout[i].kind();
        let window = (self.list).window(height, self.layout.len(), kind, |_| 1);
        let chosen = self.chosen().map(|_| self.list.at());
        let lines: Vec<Line> = (window.clone().enumerate())
            .map(|(y, at)| {
                let mut line = self.line(self.layout[at], c, ctx.now_ms, t);
                if chosen != Some(at) {
                    return line;
                }
                ctx.select_row(body, y);
                line.spans[0] = Span::styled(t.icons.cursor, t.accent);
                line.style(t.selected)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        for (at, y) in window.zip(body.y..body.bottom()) {
            let Some(i) = self.row_at(at) else { continue };
            let row = &self.view.rows[i];
            let area = Rect {
                y,
                height: 1,
                ..body
            };
            ctx.link(area, self.reference(row, c.reference, t), page(row));
        }
    }

    /// `web-app#9921`, as the tab's rows name their repos.
    fn reference(&self, row: &FollowedRow, cols: usize, t: &Theme) -> String {
        (self.repos).numbered(&row.repo, row.number(), cols, t.icons.ellipsis)
    }

    /// One line of the tab, with the cursor's cell first: the mark of a
    /// row that went off track, until the cursor was on it.
    fn line(&self, place: Place, c: Columns, now_ms: i64, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let row = match place {
            Place::Head(g, n) => {
                let tone = match g {
                    Group::OffTrack => t.alert,
                    Group::OnTheWay | Group::Arrived => t.muted,
                };
                return Line::from(vec![
                    Span::styled(format!("  {}", g.name()), t.muted),
                    Span::styled(format!("  {n}"), tone),
                ]);
            }
            Place::Row(i) => &self.view.rows[i],
        };
        let mark = match self.marks.contains(&Key::of(row)) {
            true => Span::styled(t.icons.mark, t.new),
            false => Span::raw(" "),
        };
        let mut spans = vec![
            mark,
            Span::raw(" ".repeat(LEAD - 1)),
            Span::styled(
                fit(&self.reference(row, c.reference, t), c.reference, ell),
                t.muted,
            ),
            Span::raw(" ".repeat(GAP)),
        ];
        if c.title > 0 {
            let issue = kind_mark(row);
            let (title, style) = match row.title() {
                Some(title) => (clean(title), t.body),
                None => ("title not read".to_owned(), t.faint),
            };
            spans.push(Span::styled(issue, t.muted));
            spans.push(Span::styled(fit(&title, c.title - issue.len(), ell), style));
            spans.push(Span::raw(" ".repeat(GAP)));
        }
        spans.extend(cells(row, now_ms, t).unwrap_or_else(|| vec![Span::raw(" ".repeat(CELLS))]));
        let said = words(row, &self.ready, c.words, now_ms, t);
        // A time that no stored fact says is not known, never a blank.
        // A row with no path has no such time.
        let since = match since(row, &self.ready, now_ms) {
            Some(at) => ago(now_ms, at),
            None if row.has_path() => "?".to_owned(),
            None => String::new(),
        };
        spans.extend([
            Span::raw(" ".repeat(GAP)),
            Span::styled(fit(&said, c.words, ell), tone(row, t)),
            Span::raw(" ".repeat(GAP)),
            Span::styled(right(&since, AGO_W, ell), t.muted),
        ]);
        Line::from(spans)
    }
}

/// When the thing a row waits on usually comes (#669, #903), as the PR
/// view says it (`waits::line`), from what the read measured
/// (`FollowedRow::waits`). The row's cell is too narrow even for the
/// count, so only the preview says it.
fn usual_wait(
    row: &FollowedRow,
    room: usize,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
    t: &Theme,
) -> Option<Vec<Vec<Span<'static>>>> {
    use gic_core::followed::Waits;
    let usual = match row.waits.as_ref()? {
        Waits::MainCi { expected, branch } => super::waits::Usual {
            main_ci: Some(&**expected),
            branch: branch.as_deref(),
            ..Default::default()
        },
        Waits::Release(rhythm) => super::waits::Usual {
            rhythm: Some(rhythm),
            ..Default::default()
        },
        Waits::Review(wait) => super::waits::Usual {
            review: Some(&**wait),
            ..Default::default()
        },
    };
    super::waits::line(row.standing.as_ref()?.stage, usual, room, now_ms, tz, t)
}

/// The row's page on the host.
pub fn page(row: &FollowedRow) -> gic_core::web::Page {
    let (repo, number) = (row.repo.clone(), row.number());
    match row.what {
        What::Pr(..) => gic_core::web::Page::Pr {
            repo,
            number,
            files: false,
        },
        What::Issue(..) => gic_core::web::Page::Issue { repo, number },
    }
}

/// Why `d`, `C` and `T` open nothing on the row.
pub fn no_fix(row: &FollowedRow) -> Option<&'static str> {
    match &row.what {
        What::Issue(_, Some(issue)) => row.pr().is_none().then(|| subject::no_fix(issue)),
        What::Issue(_, None) => Some("the issue and its closing PRs were not read"),
        What::Pr(..) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::text::line_width;
    use super::*;
    use gic_core::cache::{PrSummary, StoredIssue};
    use gic_core::config::IconSet;
    use gic_core::issues::{FixPr, Fixes, IssueRecord, Ship, StateReason};
    use gic_core::standing::{MainCi, Off, Stage, Standing, Track, Unknown};
    use gic_proto::{AuthorKind, Host, IssueState, PrRef, PrState};

    const NOW: i64 = 1_800_000_000_000;
    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;

    fn id(number: u64) -> PrId {
        PrId {
            host: Host::github_com(),
            repo_db_id: 1,
            number,
        }
    }

    fn pr(number: u64, repo: &str, title: &str, standing: Option<Standing>) -> FollowedRow {
        let repo = format!("org/{repo}");
        let pr = PrSummary {
            id: id(number),
            pr_ref: PrRef {
                host: Host::github_com(),
                full_name: repo.clone(),
                number,
            },
            title: title.into(),
            author_login: Some("lena".into()),
            author_kind: AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 0,
            created_at_ms: 0,
            updated_at_ms: 0,
            fetched_at_ms: 0,
            details: None,
            seen_ms: None,
        };
        FollowedRow {
            what: What::Pr(id(number), Some(Box::new(pr))),
            repo,
            follow: Follow::Auto,
            past_end: false,
            title: None,
            standing,
            waits: None,
            fix_row: None,
        }
    }

    fn fix(repo: &str, number: u64, state: PrState) -> FixPr {
        FixPr {
            node_id: format!("PR_{number}"),
            repo: gic_core::issues::IssueLinkRepo {
                full_name: repo.into(),
                db_id: 1,
            },
            number,
            title: None,
            state,
            is_draft: false,
            created_at_ms: 0,
            merged_at_ms: None,
            merge_oid: None,
            review_decision: None,
            review_known: true,
            ci_state: None,
            ci_known: true,
            row: None,
            head_oid: None,
            author_login: None,
            author_kind: AuthorKind::User,
        }
    }

    fn fixes(prs: Vec<FixPr>, total: u64) -> Option<Fixes> {
        Some(Fixes { prs, total })
    }

    /// An issue of `org/api-gateway` with these closing PRs (`None`: not
    /// read), closed for `closed`.
    fn issue(
        number: u64,
        fixes: Option<Fixes>,
        closed: Option<StateReason>,
        standing: Option<Standing>,
    ) -> FollowedRow {
        let id = IssueId {
            host: Host::github_com(),
            repo_db_id: 1,
            number,
        };
        let record = IssueRecord {
            repo: gic_core::cache::RepoRecord {
                db_id: 1,
                node_id: String::new(),
                full_name: "org/api-gateway".into(),
                is_private: false,
            },
            number,
            node_id: String::new(),
            title: "Requests time out".into(),
            body: None,
            state: match closed {
                Some(_) => IssueState::Closed,
                None => IssueState::Open,
            },
            state_reason: closed,
            state_reason_known: true,
            issue_type: None,
            status: None,
            fields: None,
            author_login: Some("lena".into()),
            author_kind: AuthorKind::User,
            author_association: String::new(),
            labels: vec![],
            labels_total: 0,
            assignees: vec![],
            assignees_total: 0,
            comments_total: None,
            thumbs_up: None,
            sub_issues: None,
            dependencies: None,
            parent: None,
            duplicate_of: None,
            created_at_ms: 0,
            updated_at_ms: 0,
            host_updated_at: String::new(),
            closed_at_ms: None,
            fixes,
            closer: None,
        };
        let stored = StoredIssue {
            id: id.clone(),
            record,
            fetched_at_ms: 0,
            fixes_at_ms: None,
            moved_to: None,
            ship: Ship::NoFix,
            ship_at: None,
            state_read: None,
        };
        FollowedRow {
            what: What::Issue(id, Some(Box::new(stored))),
            repo: "org/api-gateway".into(),
            follow: Follow::Chosen,
            past_end: false,
            title: None,
            standing,
            waits: None,
            fix_row: None,
        }
    }

    fn at(stage: Stage, track: Track, ago: i64) -> Option<Standing> {
        Some(Standing {
            stage,
            track,
            ci: MainCi::Passed,
            ci_unknown: None,
            since_ms: Some(NOW - ago),
            as_of_ms: Some(NOW - 3 * MIN),
            old_ms: None,
            old_after_ms: None,
            release: (stage == Stage::Released).then(|| "v6.14.0".into()),
            via: (stage == Stage::Queue).then_some(gic_core::standing::Via::MergeQueue),
            prerelease: None,
        })
    }

    fn off(stage: Stage, why: Off, ago: i64) -> Option<Standing> {
        at(stage, Track::Off(why), ago)
    }

    /// Doc 69's mockup, with issues, old facts and what is not known.
    fn rows() -> Vec<FollowedRow> {
        let left = Off::LeftQueue(Some("failed checks".into()));
        let mut muted = pr(5, "docs", "Muted", at(Stage::Review, Track::On, MIN));
        muted.follow = Follow::Muted;
        let mut old = off(Stage::Unreleased, Off::Reverted(None), 3 * HOUR);
        if let Some(s) = &mut old {
            s.old_ms = Some(NOW - 2 * HOUR);
            s.as_of_ms = Some(NOW - 2 * HOUR);
        }
        let open = fix("org/api-gateway", 4801, PrState::Open);
        vec![
            pr(
                2210,
                "mobile-ios",
                "Cache avatar images on disk",
                at(Stage::Unreleased, Track::On, HOUR),
            ),
            pr(
                1204,
                "billing",
                "Retry Stripe webhooks once",
                off(Stage::Review, left, 22 * MIN),
            ),
            pr(
                311,
                "infra",
                "Bump aws provider to 6.14",
                at(Stage::Released, Track::On, 2 * HOUR),
            ),
            pr(
                9921,
                "web-app",
                "Move settings to new router",
                off(Stage::Unreleased, Off::MainRedSince, 14 * MIN),
            ),
            pr(
                4801,
                "api-gateway",
                "Split the middleware",
                at(Stage::Queue, Track::On, 6 * MIN),
            ),
            pr(77, "docs", "Explain the retry rules", None),
            pr(
                78,
                "docs",
                "Say why a retry waits",
                at(Stage::Review, Track::Unknown(Unknown::Hidden), 5 * MIN),
            ),
            FollowedRow {
                what: What::Pr(id(312), None),
                ..pr(
                    312,
                    "infra",
                    "",
                    at(
                        Stage::Released,
                        Track::Unknown(Unknown::ReleaseNotKnown),
                        130 * MIN,
                    ),
                )
            },
            issue(801, fixes(vec![], 0), None, None),
            issue(802, None, None, None),
            issue(
                803,
                fixes(vec![open], 1),
                None,
                at(Stage::Queue, Track::On, 6 * MIN),
            ),
            issue(804, fixes(vec![], 0), Some(StateReason::NotPlanned), None),
            pr(90, "docs", "Reverted, and not read for long", old),
            muted,
        ]
    }

    fn view(rows: Vec<FollowedRow>) -> Arc<FollowedView> {
        Arc::new(FollowedView {
            rows,
            read_at_ms: Some(NOW - MIN),
            held_out: Some(0),
            problem: None,
        })
    }

    fn tab(rows: Vec<FollowedRow>) -> Following {
        Following::new(view(rows), &Active::Off)
    }

    fn lines(f: &Following, cols: usize, t: &Theme) -> Vec<Line<'static>> {
        let c = Columns::of(f.widest(NOW, t), cols);
        std::iter::once(c.heads(t))
            .chain(f.layout.iter().map(|p| f.line(*p, c, NOW, t)))
            .collect()
    }

    fn text(l: &Line<'_>) -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn table(cols: usize, set: IconSet) -> String {
        let t = Theme::new(set, false);
        (lines(&tab(rows()), cols, &t).iter())
            .map(|l| format!("|{}|\n", text(l)))
            .collect()
    }

    #[test]
    fn following_60() {
        insta::assert_snapshot!(table(60, IconSet::Unicode));
    }

    #[test]
    fn following_80() {
        insta::assert_snapshot!(table(80, IconSet::Unicode));
    }

    #[test]
    fn following_120() {
        insta::assert_snapshot!(table(120, IconSet::Unicode));
    }

    #[test]
    fn following_80_ascii() {
        insta::assert_snapshot!(table(80, IconSet::Ascii));
    }

    fn order(f: &Following) -> Vec<String> {
        (f.layout.iter())
            .map(|p| match *p {
                Place::Head(g, n) => format!("{} {n}", g.name()),
                Place::Row(i) => {
                    let row = &f.view.rows[i];
                    format!("{}#{}", row.repo, row.number())
                }
            })
            .collect()
    }

    /// Off track first, the newest of a group first. What is not known is
    /// on the way, never off; an end stays an end; old facts keep their
    /// group. A muted row is not there. The order does not depend on the
    /// order of the read.
    #[test]
    fn the_groups_hold_their_rows_in_one_order() {
        let want = [
            "OFF TRACK 3",
            "org/web-app#9921",
            "org/billing#1204",
            "org/docs#90",
            "ON THE WAY 7",
            "org/docs#78",
            "org/api-gateway#4801",
            "org/api-gateway#803",
            "org/mobile-ios#2210",
            "org/docs#77",
            "org/api-gateway#801",
            "org/api-gateway#802",
            "ARRIVED 3",
            "org/infra#311",
            "org/infra#312",
            "org/api-gateway#804",
        ];
        let mut all = rows();
        assert_eq!(order(&tab(all.clone())), want);
        all.reverse();
        assert_eq!(order(&tab(all)), want);
        assert!(order(&tab(Vec::new())).is_empty());
    }

    fn scope(filter: &str) -> Active {
        let scope = gic_core::scope::Scope::parse(None, filter).expect("a scope");
        Active::On(Arc::new(scope))
    }

    fn set_author(row: &mut FollowedRow, author: Option<&str>) {
        if let What::Pr(_, Some(pr)) = &mut row.what {
            pr.author_login = author.map(str::to_owned);
        }
    }

    /// The counts say what is not known, what the scope hides and how
    /// much of it is off track, and leave the muted out. An issue that no
    /// PR closes is no unknown.
    #[test]
    fn the_counts_hold_only_what_is_known() {
        let f = tab(rows());
        assert_eq!(f.held(), Some(13));
        assert_eq!(f.showing().as_deref(), Some("13 followed"));
        // #77, #78, #312 and the issue whose closing PRs were not read.
        assert_eq!(f.track().as_deref(), Some("3 off, 4 ?"));
        let some = scope("repo:org/web-app|org/mobile-ios");
        let f = Following::new(view(rows()), &some);
        // What is hidden comes first: the header cuts the end.
        assert_eq!(f.showing().as_deref(), Some("11 outside (2 off), 2 here"));
        assert_eq!(f.track().as_deref(), Some("1 off"));
        assert_eq!(
            note(&view(rows()), NOW, &some).as_deref(),
            Some("1 off track, 2 off outside, 3m ago")
        );
        let all = note(&view(rows()), NOW, &Active::Off);
        assert_eq!(all.as_deref(), Some("3 off track, 4 ?, 3m ago"));
        let t = Theme::new(IconSet::Unicode, false);
        let hidden = |f: &Following| f.outside_line(200, &t).map(|l| text(&l));
        let said = hidden(&f).expect("a line");
        assert!(
            said.contains("11 more followed (2 off track) outside scope "),
            "{said}"
        );
        let f = Following::new(view(rows()), &scope("-repo:org/mobile-ios"));
        let said = hidden(&f).expect("a line");
        assert!(said.contains("1 more followed outside scope"), "{said}");
        assert_eq!(f.showing().as_deref(), Some("1 outside, 12 here"));
        // A people scope: by the author, and one not known is not shown.
        let mut some = rows();
        set_author(&mut some[0], Some("Ana"));
        set_author(&mut some[1], None);
        let lena = Following::new(view(some.clone()), &scope("@lena"));
        // #312 is not in the cache.
        assert_eq!(
            lena.showing().as_deref(),
            Some("3 outside (1 off), 10 here")
        );
        let ana = Following::new(view(some), &scope("@ana repo:org/mobile-ios"));
        assert_eq!(ana.showing().as_deref(), Some("12 outside (3 off), 1 here"));
        // A label scope (NEX-320, part 4): the labels of a stored PR; a row
        // with none known is kept by a hide and not shown by a show.
        let mut some = rows();
        if let What::Pr(_, Some(pr)) = &mut some[0].what {
            pr.labels = vec![gic_core::cache::Label {
                name: "wip".into(),
                color: "ededed".into(),
            }];
        }
        let f = Following::new(view(some.clone()), &scope("label:wip"));
        assert!(
            (f.showing()).is_some_and(|s| s.starts_with("12 outside") && s.ends_with(" 1 here")),
            "{:?}",
            f.showing()
        );
        let f = Following::new(view(some), &scope("-label:wip"));
        assert!(
            (f.showing()).is_some_and(|s| s.starts_with("1 outside") && s.ends_with(" 12 here")),
            "{:?}",
            f.showing()
        );
        // With no whole pass yet there is no count.
        let mut none = (*view(rows())).clone();
        none.read_at_ms = None;
        assert_eq!(note(&none, NOW, &Active::Off), None);
        let f = Following::new(Arc::new(none), &Active::Off);
        assert_eq!((f.held(), f.showing(), f.track()), (None, None, None));
    }

    /// The age is the oldest read of the rows shown that are not old. A
    /// pass over the cache reads nothing from the host.
    #[test]
    fn the_age_is_that_of_the_facts() {
        let read = |mut s: Option<Standing>, ago: Option<i64>, old: bool| {
            if let Some(s) = &mut s {
                s.as_of_ms = ago.map(|ago| NOW - ago);
                s.old_ms = s.as_of_ms.filter(|_| old);
            }
            pr(1, "web-app", "One", s)
        };
        let on = || at(Stage::Review, Track::On, MIN);
        let age = |rows: Vec<FollowedRow>| tab(rows).age(NOW);
        // Review of #937: a row whose facts passed their limit after the
        // read is old at draw time, as one that was old at the read.
        let mut aged = read(on(), Some(50 * MIN), false);
        if let Some(s) = &mut aged.standing {
            s.old_after_ms = Some(NOW - MIN);
        }
        let all = vec![
            read(on(), Some(5 * MIN), false),
            read(on(), Some(40 * MIN), false),
            aged,
            read(on(), Some(9 * HOUR), true),
            read(on(), None, false),
            read(None, None, false),
        ];
        assert_eq!(age(all.clone()), Some(NOW - 40 * MIN));
        assert_eq!(age(all[2..].to_vec()), None);
        assert_eq!(age(Vec::new()), None);
        let noted = |rows| note(&view(rows), NOW, &Active::Off).expect("a note");
        assert!(noted(all.clone()).ends_with(", 40m ago"));
        assert!(noted(all[2..].to_vec()).ends_with(", age not known"));
    }

    /// Review of #971: an issue's row with no standing rests on the read
    /// of its closing PRs. The tab's age counts that read until it is
    /// old, as a standing's; an old one says its own age, and an ended
    /// row's does not count.
    #[test]
    fn an_issues_read_of_its_fixes_counts_in_the_age() {
        let read_at = |reason: Option<StateReason>, ago: i64| {
            let mut row = issue(1, fixes(vec![], 0), reason, None);
            if let What::Issue(_, Some(i)) = &mut row.what {
                i.fixes_at_ms = Some(NOW - ago);
            }
            row
        };
        let age = |rows: Vec<FollowedRow>| tab(rows).age(NOW);
        // Its facts were read 3 minutes ago.
        let on = || pr(2, "web-app", "Two", at(Stage::Review, Track::On, MIN));
        assert_eq!(read_at(None, 50 * MIN).fixes_as_of(), Some(NOW - 50 * MIN));
        assert_eq!(
            age(vec![on(), read_at(None, 50 * MIN)]),
            Some(NOW - 50 * MIN)
        );
        assert_eq!(
            age(vec![on(), read_at(None, 3 * HOUR)]),
            Some(NOW - 3 * MIN)
        );
        let ended = read_at(Some(StateReason::NotPlanned), 50 * MIN);
        assert_eq!(ended.fixes_as_of(), None);
        assert_eq!(age(vec![on(), ended]), Some(NOW - 3 * MIN));
    }

    /// The limit's words: a count only when it is known.
    #[test]
    fn what_the_limit_holds_out_is_said() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |n: usize, held_out| {
            let one = pr(1, "docs", "One", None);
            let f = Following::new(
                Arc::new(FollowedView {
                    held_out,
                    ..(*view(vec![one; n])).clone()
                }),
                &Active::Off,
            );
            (f.more(&t).iter())
                .map(|s| s.content.as_ref())
                .collect::<String>()
        };
        assert_eq!(said(500, Some(0)), "");
        assert_eq!(said(500, Some(3)), " · 3 more held out, the limit is 500");
        assert_eq!(said(500, None), " · the limit of 500 can hold out more");
        assert_eq!(said(499, None), "");
    }

    /// A read keeps the cursor on its change, also when it goes to another
    /// group; when it is gone the cursor keeps its place.
    #[test]
    fn a_read_keeps_the_cursor_on_its_change() {
        let mut f = tab(rows());
        assert!(f.show("ORG/Billing", 1204));
        let chosen = |f: &Following| f.chosen().map(|r| (r.repo.clone(), r.number()));
        let billing = Some(("org/billing".to_owned(), 1204));
        assert_eq!(chosen(&f), billing);
        let mut next = rows();
        next[1].standing = at(Stage::Released, Track::On, 0);
        f.set(view(next.clone()));
        assert_eq!(chosen(&f), billing);
        next.remove(1);
        f.set(view(next));
        assert_eq!(chosen(&f), Some(("org/infra".to_owned(), 311)));
        // A PR that nobody follows moves nothing.
        assert!(!f.show("org/none", 1));
        assert_eq!(chosen(&f), Some(("org/infra".to_owned(), 311)));
        f.set_scope(&scope("repo:org/none"));
        assert_eq!(chosen(&f), None);
    }

    /// Review of #827: `F` on a change that the filter hides clears the
    /// filter, but not when only a filter that asks for its repo brought it
    /// into the scope. Then the filter and the cursor stay.
    #[test]
    fn show_keeps_a_filter_that_widened_the_scope() {
        let mut f = Following::new(view(rows()), &scope("repo:org/web-app"));
        f.toggle("repo:org/billing");
        f.toggle("-is:off");
        let text = |f: &Following| f.query().map(|q| q.text().to_owned());
        let asked = Some("repo:org/billing -is:off".to_owned());
        assert_eq!(text(&f), asked);
        let chosen = |f: &Following| f.chosen().map(|r| (r.repo.clone(), r.number()));
        let before = chosen(&f);
        assert!(!f.show("org/billing", 1204));
        assert_eq!(text(&f), asked);
        assert_eq!(chosen(&f), before);
        // In the scope, the filter goes.
        let mut f = Following::new(view(rows()), &scope("repo:org/web-app"));
        f.toggle("-is:off");
        assert!(f.show("org/web-app", 9921));
        assert_eq!(text(&f), None);
    }

    /// A row that a read put off track is marked until it is chosen; the
    /// first read marks nothing, and one that is on track again loses it.
    #[test]
    fn what_went_off_track_is_marked_until_it_is_chosen() {
        let t = Theme::new(IconSet::Unicode, false);
        let marked = |f: &Following| -> Vec<u64> {
            let c = Columns::of(f.widest(NOW, &t), 100);
            (f.layout.iter())
                .filter_map(|p| match *p {
                    Place::Row(i) => Some((i, f.line(*p, c, NOW, &t))),
                    Place::Head(..) => None,
                })
                .filter(|(_, l)| l.spans[0].content == t.icons.mark)
                .map(|(i, _)| f.view.rows[i].number())
                .collect()
        };
        let mut none = (*view(Vec::new())).clone();
        none.read_at_ms = None;
        let mut f = Following::new(Arc::new(none), &Active::Off);
        f.set(view(rows()));
        assert!(marked(&f).is_empty());
        let mut next = rows();
        next[0].standing = off(Stage::Unreleased, Off::MainFailing, 0);
        next[4].standing = off(Stage::Review, Off::Conflict, 0);
        f.set(view(next.clone()));
        assert_eq!(marked(&f), [2210, 4801]);
        f.set(view(next.clone()));
        assert_eq!(marked(&f), [2210, 4801]);
        f.show("org/mobile-ios", 2210);
        f.chosen_is_seen();
        assert_eq!(marked(&f), [4801]);
        next[4].standing = at(Stage::Queue, Track::On, 0);
        f.set(view(next));
        assert!(marked(&f).is_empty());
    }

    /// An issue says its fix, with its repo when that is another one and
    /// `?` when another PR can come first, at each width. What was not
    /// read is never "no PR", and nothing says "no fix" (issues.md).
    #[test]
    fn an_issue_says_its_fix() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |row: &FollowedRow, cols| words(row, &ReadyPrs::default(), cols, NOW, &t);
        let queue = || at(Stage::Queue, Track::On, MIN);
        let one = || fix("org/api-gateway", 4812, PrState::Open);
        let row = issue(1, fixes(vec![one()], 1), None, queue());
        assert_eq!(said(&row, 44), "fix #4812 · in the merge queue");
        assert_eq!(said(&row, 28), "fix #4812 · in queue");
        assert_eq!(said(&row, 18), "fix · in queue");
        assert_eq!(said(&row, 10), "fix · in ⋯");
        let row = issue(
            1,
            fixes(vec![fix("org/web-app", 4812, PrState::Open)], 3),
            None,
            queue(),
        );
        assert_eq!(
            said(&row, 60),
            "fix ? org/web-app#4812+2 · in the merge queue"
        );
        assert_eq!(row.pr(), Some(("org/web-app", 4812)));
        // A fix whose standing is not known.
        let row = issue(1, fixes(vec![one()], 1), None, None);
        assert_eq!(said(&row, 44), "fix #4812 · not read yet");
        assert_eq!(
            text(&Line::from(cells(&row, NOW, &t).expect("cells"))),
            "????"
        );
        assert!(row.not_known());
        // No PR closes it: no path, and no unknown.
        let row = issue(1, fixes(vec![], 0), None, None);
        let none = "no PR that GitHub links as closing it was read";
        assert_eq!(said(&row, 60), none);
        assert_eq!(said(&row, 18), "no linked PR read");
        assert_eq!(cells(&row, NOW, &t), None);
        assert!(!row.not_known());
        assert_eq!((row.pr(), no_fix(&row)), (None, Some(none)));
        let row = issue(1, fixes(vec![], 0), Some(StateReason::NotPlanned), None);
        assert_eq!(said(&row, 18), "not planned");
        // Not read is another thing.
        for (fixes, long) in [
            (None, "its closing PRs were not read"),
            (fixes(vec![], 2), "the PRs that close it were not read"),
        ] {
            let row = issue(1, fixes, None, None);
            assert_eq!(said(&row, 44), long);
            assert_eq!(said(&row, 18), "fixes not read");
            assert_eq!(
                text(&Line::from(cells(&row, NOW, &t).expect("cells"))),
                "????"
            );
            assert!(row.not_known());
            assert_eq!(no_fix(&row), Some(long));
        }
        let row = FollowedRow {
            what: What::Issue(
                IssueId {
                    host: Host::github_com(),
                    repo_db_id: 1,
                    number: 1,
                },
                None,
            ),
            ..row_of_issue()
        };
        assert_eq!(said(&row, 18), "issue not read");
        assert!(row.not_known() && row.title().is_none());
        for row in rows() {
            for cols in 1..60 {
                assert!(!said(&row, cols).contains("no fix"), "{cols}");
            }
        }
    }

    /// The row of a PR with one approval, GitHub's `decision`, and as many
    /// approvals by bots as `bots`.
    fn details(decision: gic_proto::ReviewDecision, bots: u64) -> gic_core::cache::PrDetailsView {
        use gic_core::review::{Bots, Opinions};
        gic_core::cache::PrDetailsView {
            review_decision: Some(decision),
            review_known: true,
            opinions: Some(Opinions {
                approved: 1,
                changes_requested: 0,
                bots: Some(Bots {
                    approved: bots,
                    changes_requested: 0,
                }),
            }),
            runs: None,
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            ci_state: None,
            head_sha: None,
            fetched_at_ms: NOW,
            ci_known: true,
            ci_at_ms: NOW,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: None,
            retention: Default::default(),
            size: None,
            mergeable: None,
            areas: None,
            auto_merge: None,
        }
    }

    /// The queue knows a PR ready to merge: its words and its time, for
    /// that head, while the queue's facts are fresh, and with no other
    /// reason whose time it could be. Bots' approvals alone stay said.
    #[test]
    fn the_queue_says_since_when_a_pr_is_ready() {
        use gic_core::next::{NextRow, Reason, STALE_MS};
        use gic_proto::ReviewDecision::Approved;
        let t = Theme::new(IconSet::Unicode, false);
        let review = at(Stage::Review, Track::On, 5 * HOUR);
        let mut row = pr(4801, "api-gateway", "Fix", review);
        let What::Pr(_, Some(stored)) = &mut row.what else {
            unreachable!("a stored PR")
        };
        stored.details = Some(gic_core::cache::PrDetailsView {
            head_sha: Some("aaa".into()),
            ..details(Approved, 0)
        });
        let stored = (**stored).clone();
        let queue = || NextRow {
            pr: stored.clone(),
            reasons: vec![Reason::ReadyToMerge],
            facts_at_ms: Some(NOW - MIN),
            not_seen_since_ms: None,
            gates: Vec::new(),
            looked: None,
            stale: false,
            reply_mark: None,
            ask_mark: None,
            unsent_mark: None,
            off_mark: None,
            move_since_ms: Some(NOW - HOUR),
            standing: None,
            approvals: Default::default(),
        };
        let said = |queue: NextRow, row: &FollowedRow, now_ms| {
            let ready = ReadyPrs::of(std::iter::once(&queue));
            (
                words(row, &ready, 60, now_ms, &t),
                since(row, &ready, now_ms),
            )
        };
        let ready = |at: Option<i64>| ("ready to merge".to_owned(), at);
        let approved = ("approved, not merged yet".to_owned(), None);
        assert_eq!(said(queue(), &row, NOW), ready(Some(NOW - HOUR)));

        let mut other_head = queue();
        other_head.pr.details.as_mut().unwrap().head_sha = Some("bbb".into());
        assert_eq!(said(other_head, &row, NOW), approved);
        let gone = NextRow {
            not_seen_since_ms: Some(NOW - HOUR),
            ..queue()
        };
        assert_eq!(said(gone, &row, NOW), approved);
        let old = NextRow {
            facts_at_ms: Some(NOW - STALE_MS - 1),
            ..queue()
        };
        assert_eq!(said(old, &row, NOW), approved);
        let also = NextRow {
            reasons: vec![Reason::ReadyToMerge, Reason::CiFailedOnMine],
            ..queue()
        };
        assert_eq!(said(also, &row, NOW), ready(None));

        let What::Pr(_, Some(stored)) = &mut row.what else {
            unreachable!("a stored PR")
        };
        stored.details = Some(gic_core::cache::PrDetailsView {
            head_sha: Some("aaa".into()),
            ..details(Approved, 1)
        });
        let bots = ("approved by bots only".to_owned(), None);
        assert_eq!(said(queue(), &row, NOW), bots);
    }

    /// Review of NEX-449: an issue says of its fix what the fix's own
    /// stored row says, which its standing rests on. The decision in the
    /// read of the closing PRs is from another time.
    #[test]
    fn an_issues_fix_is_approved_only_by_its_own_row() {
        use gic_proto::ReviewDecision::{Approved, ReviewRequired};
        let t = Theme::new(IconSet::Unicode, false);
        let said = |listed, own: Option<(gic_proto::ReviewDecision, u64)>| {
            let mut link = fix("org/api-gateway", 4801, PrState::Open);
            link.review_decision = Some(listed);
            let review = at(Stage::Review, Track::On, HOUR);
            let mut row = issue(1, fixes(vec![link], 1), None, review.clone());
            row.fix_row = own.map(|(decision, bots)| {
                let What::Pr(_, Some(mut pr)) = pr(4801, "api-gateway", "Fix", review).what else {
                    unreachable!("a stored PR")
                };
                pr.details = Some(details(decision, bots));
                pr
            });
            (
                words(&row, &ReadyPrs::default(), 60, NOW, &t),
                since(&row, &ReadyPrs::default(), NOW),
            )
        };
        let review = ("fix #4801 · in review".to_owned(), Some(NOW - HOUR));
        assert_eq!(said(Approved, Some((ReviewRequired, 0))), review);
        assert_eq!(said(Approved, None), review);
        let approved = |w: &str| (format!("fix #4801 · {w}"), None);
        assert_eq!(
            said(ReviewRequired, Some((Approved, 0))),
            approved("approved, not merged yet")
        );
        assert_eq!(
            said(Approved, Some((Approved, 1))),
            approved("approved by bots only")
        );
    }

    /// #900: an issue whose closing PRs were read longer ago than their
    /// limit says the age of that read, also with no fix, in the words of
    /// other old facts: the age is cut last. A fresh read says none.
    #[test]
    fn an_old_read_of_an_issues_fixes_says_its_age() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |row: &FollowedRow, cols| words(row, &ReadyPrs::default(), cols, NOW, &t);
        let read_at = |at: i64| {
            let mut row = issue(1, fixes(vec![], 0), None, None);
            if let What::Issue(_, Some(i)) = &mut row.what {
                i.fixes_at_ms = Some(at);
            }
            row
        };
        let none = "no PR that GitHub links as closing it was read";
        let old = read_at(NOW - 3 * HOUR);
        assert_eq!(old.fixes_old_at(NOW), Some(NOW - 3 * HOUR));
        assert_eq!(said(&old, 80), format!("{none} · as of 3h ago"));
        assert_eq!(said(&old, 26), "no linked PR read (3h ago)");
        assert_eq!(said(&old, 8), "(3h ago)");
        let fresh = read_at(NOW - MIN);
        assert_eq!(fresh.fixes_old_at(NOW), None);
        assert_eq!(said(&fresh, 80), none);
        // An issue that ended says how it was closed, with no age.
        let mut ended = issue(1, fixes(vec![], 0), Some(StateReason::NotPlanned), None);
        if let What::Issue(_, Some(i)) = &mut ended.what {
            i.fixes_at_ms = Some(NOW - 3 * HOUR);
        }
        assert!(!said(&ended, 80).contains("ago"), "{}", said(&ended, 80));
    }

    fn row_of_issue() -> FollowedRow {
        issue(1, None, None, None)
    }

    /// An issue that is closed with no fix on its way has arrived, and
    /// says how it was closed; one that a fix can still close has not.
    #[test]
    fn a_closed_issue_with_no_open_fix_has_ended() {
        let t = Theme::new(IconSet::Unicode, false);
        let with = |state| fixes(vec![fix("org/api-gateway", 7, state)], 1);
        let (gone, done) = (Some(StateReason::NotPlanned), Some(StateReason::Completed));
        let dup = Some(StateReason::Duplicate);
        for (fixes, closed, ended, says) in [
            (fixes(vec![], 0), gone, true, "closed as not planned"),
            (fixes(vec![], 0), dup, true, "closed as a duplicate"),
            (fixes(vec![], 0), done, true, "closed as done"),
            (fixes(vec![], 0), None, false, "no PR that GitHub"),
            (with(PrState::Closed), gone, true, "closed as not planned"),
            (with(PrState::Closed), None, false, "fix #7 · "),
            (with(PrState::Open), gone, false, "fix #7 · "),
            (with(PrState::Merged), done, false, "fix #7 · "),
            // Not read: only a close for good ends it.
            (None, gone, true, "closed as not planned"),
            (None, done, false, "its closing PRs were not read"),
        ] {
            let row = issue(1, fixes, closed, None);
            let what = format!("{closed:?} {:?}", row.fix());
            assert_eq!(row.ended(), ended, "{what}");
            assert!(!(ended && row.not_known()), "{what}");
            let said = words(&row, &ReadyPrs::default(), 60, NOW, &t);
            assert!(said.starts_with(says), "{what}: {said}");
            let want = if ended {
                Group::Arrived
            } else {
                Group::OnTheWay
            };
            assert_eq!(group(&row), want, "{what}");
        }
        // It follows its fix until the fix's end; a fix that fixes nothing
        // ends it only when it is closed itself.
        let on = |closed, stage| {
            let row = issue(1, with(PrState::Closed), closed, at(stage, Track::On, 0));
            (
                row.ended(),
                group(&row),
                words(&row, &ReadyPrs::default(), 60, NOW, &t),
            )
        };
        for closed in [None, done] {
            assert_eq!(on(closed, Stage::Unreleased).1, Group::OnTheWay);
            assert_eq!(on(closed, Stage::Released).1, Group::Arrived);
        }
        for (stage, says) in [
            (Stage::Closed, "fix #7 · closed without a merge"),
            (
                Stage::MergedElsewhere,
                "fix #7 · merged into another branch",
            ),
        ] {
            let open = on(None, stage);
            assert_eq!(open, (false, Group::OnTheWay, says.to_owned()));
            assert_eq!(on(done, stage).1, Group::Arrived);
        }
    }

    /// The title keeps 20 cells from 80 columns on, with any words and any
    /// reference; below, the words keep their short form. The words are
    /// cut last.
    #[test]
    fn the_title_comes_first() {
        for (reference, said) in [(9, 18), (24, 60), (60, 400), (9, 400), (60, 15)] {
            for longest in [5, 60, 400] {
                let of = |cols| Columns::of((reference, said, longest), cols);
                for cols in 78..260 {
                    let c = of(cols);
                    assert!(c.title >= TITLE, "{cols}: {c:?}");
                    assert!(c.title <= longest.max(TITLE_GOOD), "{cols}: {c:?}");
                    assert!(c.words >= said.min(WORDS_MIN), "{cols}: {c:?}");
                }
                for cols in 50..78 {
                    let c = of(cols);
                    assert!(c.words >= said.min(WORDS_MIN), "{cols}: {c:?}");
                }
            }
        }
        // Room for all: the long words.
        assert_eq!(Columns::of((18, 33, 60), 130).words, 33);
    }

    /// No row passes the width, at any width; host texts are cleaned.
    #[test]
    fn no_row_passes_its_width() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut rows = rows();
        let long = Off::LeftQueue(Some("a reason ".repeat(20)));
        rows.push(pr(
            5,
            "a-repo-with-a-very-long-name-that-goes-on\u{202e}",
            "evil\u{1b}[31m title \u{202e}with a long text that goes on and on",
            off(Stage::Review, long, 90 * 24 * HOUR),
        ));
        let f = tab(rows);
        for cols in 42..160 {
            for l in lines(&f, cols, &t) {
                assert!(line_width(&l) <= cols, "{cols}: {l:?}");
                let text = text(&l);
                assert!(!text.contains(['\u{202e}', '\u{1b}']), "{text:?}");
            }
        }
    }

    /// NEX-451: on a wide screen the path stands beside the longest title,
    /// and a time that no fact says is `?`.
    #[test]
    fn the_path_stands_beside_the_longest_title() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut rows = rows();
        let s = rows.iter_mut().find_map(|r| r.standing.as_mut());
        s.expect("a standing").since_ms = None;
        let f = tab(rows);
        let widest = f.widest(NOW, &t);
        let c = Columns::of(widest, 300);
        assert_eq!(c.title, widest.2.max(TITLE_GOOD));
        // What is left shows long words whole.
        assert_eq!(Columns::of((18, 90, 60), 300).words, 90);
        let mut unsure = 0;
        for p in &f.layout {
            let Place::Row(i) = *p else { continue };
            let line = f.line(*p, c, NOW, &t);
            let since = line.spans.last().unwrap().content.trim().to_owned();
            let row = &f.view.rows[i];
            let at = super::since(row, &ReadyPrs::default(), NOW);
            assert_eq!(since == "?", at.is_none() && row.has_path(), "{line}");
            assert_eq!(since.is_empty(), !row.has_path(), "{line}");
            unsure += usize::from(since == "?");
        }
        assert!(unsure > 0);
        // A followed PR that no read reached yet: `?`, never a blank.
        let f = tab(vec![pr(1, "a", "One", None)]);
        let row = f.layout.iter().find(|p| matches!(p, Place::Row(_)));
        let line = f.line(*row.unwrap(), c, NOW, &t);
        assert_eq!(line.spans.last().unwrap().content.trim(), "?", "{line}");
    }

    /// The columns are measured again after a read and after a scope.
    #[test]
    fn a_read_measures_the_columns_again() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut f = tab(vec![pr(1, "a", "One", None)]);
        let before = f.widest(NOW, &t);
        f.set(view(rows()));
        let read = f.widest(NOW, &t);
        assert!(
            read.0 > before.0 && read.1 > before.1,
            "{before:?} {read:?}"
        );
        f.set_scope(&scope("repo:org/docs"));
        assert!(f.widest(NOW, &t).0 < read.0);
    }
}
