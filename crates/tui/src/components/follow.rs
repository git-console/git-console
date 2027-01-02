//! How a followed change shows (NEX-438, `docs/specs/follow.md`, section
//! 4): the star, the four cells of its path and its words. Every view
//! draws them through these functions, so they are the same everywhere.

use std::collections::HashMap;

use gic_core::cache::PrSummary;
use gic_core::journey;
use gic_core::merge::Verdict;
use gic_core::next::NextRow;
use gic_core::standing::{Follow, MainCi, Off, Stage, Standing, Track, Unknown, Via};
use gic_proto::{IssueId, PrId, ReviewDecision};
use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::status::count;
use super::text::{clean, fit, width};
use crate::format::ago;
use crate::theme::Theme;

/// A cell of the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Done,
    Now,
    Off,
    Later,
    Unknown,
}

/// Cells of a path: PR (its review and its CI), merge, CI on main, release.
pub const CELLS: usize = 4;

/// Cells a star takes in a row: its glyph and a space.
pub const STAR_W: usize = 2;

/// The path of a change. With no known standing each cell is not known:
/// never a guess.
pub fn cells(standing: Option<&Standing>) -> [Cell; CELLS] {
    let Some(s) = standing else {
        return [Cell::Unknown; CELLS];
    };
    let now = match s.stage {
        // Ended: nothing is now.
        Stage::Closed => return [Cell::Later; CELLS],
        Stage::MergedElsewhere => return [Cell::Done, Cell::Done, Cell::Later, Cell::Later],
        Stage::Draft | Stage::Review => 0,
        Stage::Queue => 1,
        Stage::MainCi => 2,
        // An end with no release: the release is later, for good. A
        // prerelease is a stop on the way: the release is now (#904).
        Stage::Unreleased | Stage::Landed | Stage::Prereleased => 3,
        Stage::Released => CELLS,
    };
    let off = match &s.track {
        // Not mergeable yet: that is the review's end, also with
        // auto-merge on.
        Track::Off(
            Off::ChecksFail(_) | Off::ChangesRequested | Off::Conflict | Off::Blocked(_),
        ) => Some(0),
        Track::Off(Off::LeftQueue(_)) => Some(1),
        Track::Off(Off::MainRedSince | Off::MainFailing) => Some(2),
        // Where it stands: a released change ends at its release.
        Track::Off(Off::Reverted(_)) => Some(now.min(CELLS - 1)),
        Track::On | Track::Unknown(_) => None,
    };
    // Past its stage, the main CI cell is how CI ended, whatever the track
    // says: a change can be released and on track with CI that failed.
    let ci = (now > 2).then_some(match s.ci {
        MainCi::Passed | MainCi::NoChecks => Cell::Done,
        MainCi::Failed => Cell::Off,
        MainCi::NotKnown => Cell::Unknown,
    });
    // Old facts keep the last standing; their age is in the words.
    let unknown = matches!(s.track, Track::Unknown(_));
    // A release with no name that is not known is no release.
    let now = match (s.stage, &s.release) {
        (Stage::Released, None) if unknown => CELLS - 1,
        _ => now,
    };
    std::array::from_fn(|i| match (off, ci) {
        (Some(off), _) if i == off => Cell::Off,
        _ if s.stage == Stage::Landed && i == 3 => Cell::Later,
        (_, Some(ci)) if i == 2 => ci,
        // A release that came first stays.
        (Some(off), _) if i > off && i >= now => Cell::Later,
        _ if i < now => Cell::Done,
        _ if unknown => Cell::Unknown,
        _ if i == now => Cell::Now,
        _ => Cell::Later,
    })
}

/// The path's cells as drawn at `now_ms`, one cell each.
pub fn path(standing: Option<&Standing>, now_ms: i64, t: &Theme) -> [Span<'static>; CELLS] {
    let p = t.icons.path();
    // Old facts (review of #887): the cells in the muted tone, so an old
    // read does not look fresh; the words say its age. Old as of the
    // frame, not of the read (#899): no new read may come.
    let old = standing.is_some_and(|s| s.old_at(now_ms).is_some());
    cells(standing).map(|c| {
        let (glyph, tone) = match c {
            Cell::Done => (p.done, t.good),
            Cell::Now => (p.now, t.pending),
            Cell::Off => (p.off, t.alert),
            Cell::Later => (p.later, t.faint),
            Cell::Unknown => (p.unknown, t.muted),
        };
        Span::styled(glyph, if old { t.muted } else { tone })
    })
}

/// Whether an open PR that is on its path waits only to be merged
/// (NEX-449). Its standing has no such stage: it stays in review until it
/// merges. The views say it from the PR's row and detail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    /// Not approved, or not known.
    None,
    /// GitHub's decision is approved.
    Approved,
    /// GitHub's decision is approved, and every approval is a bot's
    /// (NEX-248).
    Bots,
    /// GitHub says it can merge, with an approval or with none asked.
    Ready,
}

/// The approval of the open PR `row`; `merge` is what GitHub says of its
/// merge (`merge::of`), where the view has read the detail that says it.
/// An approval by bots alone is said also when it can merge: no person
/// looked at it.
pub fn approval(row: &PrSummary, merge: Option<&Verdict>) -> Approval {
    use gic_core::review::ReviewNow;
    if (row.details.as_ref()).is_some_and(|d| d.approved_by_bots_alone()) {
        return Approval::Bots;
    }
    if merge == Some(&Verdict::Ready) {
        return Approval::Ready;
    }
    match row.details.as_ref().map(|d| d.review_now()) {
        Some(ReviewNow::Decision(ReviewDecision::Approved)) => Approval::Approved,
        _ => Approval::None,
    }
}

/// My PRs that the queue says are ready to merge, and since when: the
/// other tabs say it with the same words and the same time. Following and
/// Shipped read no detail, and the queue has read it.
#[derive(Debug, Default)]
pub struct ReadyPrs(HashMap<PrId, Ready>);

#[derive(Debug)]
struct Ready {
    /// The head that is ready.
    head: Option<String>,
    since_ms: Option<i64>,
    /// When the facts behind it are too old to say it.
    old_from_ms: Option<i64>,
}

impl ReadyPrs {
    pub fn of<'a>(rows: impl Iterator<Item = &'a NextRow>) -> Self {
        let head = |pr: &PrSummary| pr.details.as_ref().and_then(|d| d.head_sha.clone());
        Self(
            rows.filter_map(|r| {
                let ready = Ready {
                    head: head(&r.pr),
                    since_ms: r.ready_since()?,
                    old_from_ms: r.facts_old_at_ms(),
                };
                Some((r.pr.id.clone(), ready))
            })
            .collect(),
        )
    }

    /// The approval of the open PR `row`, and since when it is ready to
    /// merge, when the queue knows that of this head.
    pub fn approval(&self, row: Option<&PrSummary>, now_ms: i64) -> (Approval, Option<i64>) {
        let Some(row) = row else {
            return (Approval::None, None);
        };
        let head = row.details.as_ref().and_then(|d| d.head_sha.as_ref());
        let ready = (self.0.get(&row.id))
            .filter(|r| head.is_some() && r.head.as_ref() == head)
            .filter(|r| r.old_from_ms.is_none_or(|at| now_ms <= at));
        match approval(row, ready.map(|_| &Verdict::Ready)) {
            Approval::Ready => (Approval::Ready, ready.and_then(|r| r.since_ms)),
            other => (other, None),
        }
    }
}

/// `approval`, where it changes what a view says at `now_ms`: a change in
/// review that is on its path. `since_ms` is then when it came to review,
/// not when it was approved. Old facts stay as they were read.
pub fn approved_now(standing: Option<&Standing>, approval: Approval, now_ms: i64) -> bool {
    approval != Approval::None
        && standing.is_some_and(|s| {
            s.stage == Stage::Review && s.track == Track::On && s.old_at(now_ms).is_none()
        })
}

/// Since when a change is where its words say: one rule for Following and
/// Shipped, which say the same words. `None`: not known; an
/// approved PR's standing says only when it came to review, and the time of
/// one that is ready to merge comes with its approval (`ReadyPrs`).
pub fn since(
    standing: Option<&Standing>,
    (approval, ready_ms): (Approval, Option<i64>),
    now_ms: i64,
) -> Option<i64> {
    match approved_now(standing, approval, now_ms) {
        true => ready_ms,
        false => standing?.since_ms,
    }
}

/// The tone of a change's words.
pub fn tone(standing: Option<&Standing>, t: &Theme) -> Style {
    match standing.map(|s| &s.track) {
        Some(Track::Off(_)) => t.alert,
        Some(Track::On) => t.body,
        Some(Track::Unknown(_)) | None => t.muted,
    }
}

/// Where a change stands, in the long words when `cols` holds them, else
/// in the short ones, cut. Old facts say their age, which is cut last.
/// Host texts are cleaned.
pub fn words(
    standing: Option<&Standing>,
    approval: Approval,
    cols: usize,
    now_ms: i64,
    t: &Theme,
) -> String {
    let Some(at) = standing.and_then(|s| s.old_at(now_ms)) else {
        return plain(standing, approval, cols, t);
    };
    let (long, short) = both(standing, Approval::None);
    aged(&long, &short, at, cols, now_ms, t)
}

/// Old words with their age (`at`): `<long> · as of <age>` when `cols`
/// holds it, else `<short> (<age>)`, the words cut first and the age
/// last. Also an issue's words of its fix (#900).
pub fn aged(long: &str, short: &str, at: i64, cols: usize, now_ms: i64, t: &Theme) -> String {
    let cut = |s: &str, cols| fit(s, cols, t.icons.ellipsis).trim_end().to_owned();
    let age = ago(now_ms, at);
    let long = format!("{long} · as of {age}");
    if width(&long) <= cols {
        return long;
    }
    let age = format!("({age})");
    match cols.checked_sub(width(&age) + 1) {
        Some(room) if room > 1 => format!("{} {age}", cut(short, room)),
        _ => cut(&age, cols),
    }
}

/// Where a change stands, in the long words, without the age of old
/// facts: WHY of a `:next` row, whose WAIT says that age.
pub fn long(standing: &Standing) -> String {
    both(Some(standing), Approval::None).0
}

/// The words without the age of old facts.
fn plain(standing: Option<&Standing>, approval: Approval, cols: usize, t: &Theme) -> String {
    let (long, short) = both(standing, approval);
    if width(&long) <= cols {
        return long;
    }
    fit(&short, cols, t.icons.ellipsis).trim_end().to_owned()
}

/// The words of a change that waits for a release. The PR view adds how
/// many commits wait (NEX-407).
pub const NOT_RELEASED: &str = "not released";

/// The long words and the short ones, of any age.
fn both(standing: Option<&Standing>, approval: Approval) -> (String, String) {
    let same = |s: &str| (s.to_owned(), s.to_owned());
    let pair = |long: &str, short: &str| (long.to_owned(), short.to_owned());
    let Some(s) = standing else {
        return same(journey::Why::NotRead.words());
    };
    let stage = || match (s.stage, &s.release) {
        (Stage::Draft, _) => same("draft"),
        (Stage::Review, _) => match approval {
            Approval::None => same("in review"),
            Approval::Approved => pair("approved, not merged yet", "approved"),
            // The words of `:next`'s gate.
            Approval::Bots => pair("approved by bots only", "approved by bots"),
            Approval::Ready => same("ready to merge"),
        },
        // A repo with auto-merge can have no merge queue (#758).
        (Stage::Queue, _) if s.via == Some(Via::AutoMerge) => pair("auto-merge on", "auto-merge"),
        (Stage::Queue, _) => pair("in the merge queue", "in queue"),
        (Stage::MainCi, _) => pair("CI on main runs", "main CI"),
        (Stage::Unreleased, _) => same(NOT_RELEASED),
        (Stage::Landed, _) => pair("landed; this repo makes no releases", "landed"),
        // A repo of prereleases only: its prerelease is its release
        // (#904), released, marked (pre) (#949).
        (Stage::Released, Some(_)) if s.pre_release() => {
            let (long, short) = prereleased(s, true);
            (format!("released {long}"), short)
        }
        (Stage::Released, Some(tag)) => {
            let tag = clean(tag);
            let long = format!("released in {tag}");
            // The stop it made on the way (#904).
            let long = match &s.prerelease {
                Some(p) => format!("{long} · first in {}", first_in(p, s.since_ms)),
                None => long,
            };
            pair(&long, &format!("in {tag}"))
        }
        (Stage::Released, None) => same("released"),
        (Stage::Prereleased, _) => prereleased(s, true),
        (Stage::Closed, _) => pair("closed without a merge", "closed"),
        (Stage::MergedElsewhere, _) => pair("merged into another branch", "other branch"),
    };
    match &s.track {
        Track::On => stage(),
        Track::Off(why) => off(why, s, stage()),
        Track::Unknown(why) => {
            let why = match why {
                Unknown::NotRead => same(journey::Why::NotRead.words()),
                Unknown::NotSynced => pair(journey::Why::NotSynced.words(), "main not synced"),
                Unknown::NotLanded => pair(journey::Why::NotLanded.words(), "not in :landed"),
                Unknown::Cut => pair(journey::Why::Cut.words(), "not all read"),
                Unknown::Hidden => pair("hidden from this token", "hidden"),
                Unknown::ReleaseNotKnown => same("release not known"),
                Unknown::RevertNotKnown => pair(
                    "whether it was reverted later is not known",
                    "revert not known",
                ),
                Unknown::CiNotKnown => pair("its CI on main is not known", "main CI unknown"),
                Unknown::Rewritten => pair(journey::Why::Rewritten.words(), "branch rewritten"),
            };
            // A release that is known stays: the rest of it is not. Of a
            // prerelease, its tag: "no stable yet" may not hold (#904).
            match (s.stage, &s.release) {
                (Stage::Released, Some(_)) | (Stage::Prereleased, _) => {
                    let (long, short) = match s.stage {
                        Stage::Prereleased => prereleased(s, false),
                        _ => stage(),
                    };
                    (format!("{long} · {}", why.1), format!("{short} ?"))
                }
                _ => why,
            }
        }
    }
}

/// The words of a prerelease (#904): `in v4.2.0-rc.1 (pre) · no stable
/// yet`, short `in rc.1 (pre)`; in a repo of prereleases only, that is
/// its release (#949) and the words say so. `tail`: with those last
/// words; without, for words that say the rest.
fn prereleased(s: &Standing, tail: bool) -> (String, String) {
    let Some(p) = &s.prerelease else {
        return ("in a prerelease".into(), "in a prerelease".into());
    };
    let tag = clean(&p.name);
    let short = match gic_core::landed::pre_part(&p.name) {
        Some(part) => clean(part),
        None => tag.clone(),
    };
    let rest = match p.only {
        true => "this repo publishes only prereleases",
        false => "no stable yet",
    };
    let long = match tail {
        true => format!("in {tag} (pre) · {rest}"),
        false => format!("in {tag} (pre)"),
    };
    (long, format!("in {short} (pre)"))
}

/// `rc.1, 6d before`: a released change's first prerelease, and how long
/// before its stable release (`since_ms`) it came. Its part of the name
/// where it has one; no time where one is not known.
fn first_in(p: &gic_core::standing::Prerelease, stable_ms: Option<i64>) -> String {
    let name = match gic_core::landed::pre_part(&p.name) {
        Some(part) => clean(part),
        None => clean(&p.name),
    };
    match (p.at_ms, stable_ms) {
        (Some(pre), Some(stable)) if stable > pre => {
            let age = gic_core::time::age(stable, pre);
            match age.as_str() {
                "now" => name,
                _ => format!("{name}, {age} before"),
            }
        }
        _ => name,
    }
}

/// The words of a change off its path.
fn off(why: &Off, s: &Standing, stage: (String, String)) -> (String, String) {
    let same = |s: String| (s.clone(), s);
    match why {
        Off::Reverted(by) => {
            let reverted = match by {
                Some(n) => format!("reverted by #{n}"),
                None => "reverted".to_owned(),
            };
            // A release that came first stays, a prerelease too.
            match s.stage {
                Stage::Released => (format!("{} · {reverted}", stage.0), reverted),
                Stage::Prereleased => (
                    format!("{} · {reverted}", prereleased(s, false).0),
                    reverted,
                ),
                _ => same(reverted),
            }
        }
        Off::MainRedSince => (
            "main is red since it landed".into(),
            "main red since".into(),
        ),
        Off::MainFailing => ("its CI on main fails".into(), "main CI fails".into()),
        Off::LeftQueue(None) => ("left the queue".into(), "left queue".into()),
        Off::LeftQueue(Some(reason)) => {
            let reason = clean(reason);
            (format!("left the queue: {reason}"), "left queue".into())
        }
        Off::ChecksFail(Some(n)) => {
            let checks = count(*n, "check", "checks");
            let verb = if *n == 1 { "fails" } else { "fail" };
            (format!("{checks} {verb}"), format!("{n} failing"))
        }
        Off::ChecksFail(None) => ("checks fail".into(), "failing".into()),
        Off::ChangesRequested => ("changes requested".into(), "changes asked".into()),
        Off::Conflict => same("conflicts".into()),
        Off::Blocked(b) => (format!("waits: {}", b.words()), "waits: blocked".into()),
    }
}

/// The short words fit in this.
const SHORT: usize = 18;

/// The names of the cells, in order. The first holds the review and the
/// PR's own CI, so it is not "review" (NEX-449).
const NAMES: [&str; CELLS] = ["PR", "merge", "main CI", "release"];

/// The path with each name at its cell, else the cells alone.
pub fn track(standing: Option<&Standing>, room: usize, now_ms: i64, t: &Theme) -> Line<'static> {
    let cells = path(standing, now_ms, t);
    let names: usize = NAMES.iter().map(|n| width(n)).sum();
    if room < 2 * CELLS + names + 3 * (CELLS - 1) {
        return Line::from(cells.to_vec());
    }
    let mut spans = Vec::new();
    for (i, (cell, name)) in cells.into_iter().zip(NAMES).enumerate() {
        if i > 0 {
            let rule = Span::styled(t.icons.rule, t.faint);
            spans.extend([Span::raw(" "), rule, Span::raw(" ")]);
        }
        spans.extend([cell, Span::raw(" "), Span::styled(name, t.muted)]);
    }
    Line::from(spans)
}

/// Auto-merge is on (#758): an approval can merge the PR.
const AUTO_MERGE: &str = "auto-merge on";

/// The Path block of the PR view, the issue view and the preview: the
/// track, then where it stands and since when. The caller adds the stage
/// times. One row each. While auto-merge is on, the words start with it,
/// also when the PR is off its path (review of NEX-449).
pub fn block(
    standing: Option<&Standing>,
    approval: Approval,
    now_ms: i64,
    room: usize,
    t: &Theme,
) -> [Line<'static>; 2] {
    let whole = room;
    let time = |at: Option<i64>, what: &str| {
        at.map_or(String::new(), |at| format!(" · {what}{}", ago(now_ms, at)))
    };
    // The times stay, the age of old facts last; the words are cut.
    let old = standing.and_then(|s| s.old_at(now_ms));
    let since = match approved_now(standing, approval, now_ms) {
        true => String::new(),
        false => time(standing.and_then(|s| s.since_ms), ""),
    };
    let times = format!("{since}{}", time(old, "as of "));
    let auto = (standing.is_some_and(|s| s.via == Some(Via::AutoMerge)))
        .then(|| format!("{AUTO_MERGE} · "))
        .filter(|_| !both(standing, approval).0.starts_with(AUTO_MERGE))
        // A room too narrow for both keeps the words and the times.
        .filter(|auto| width(auto) + SHORT + width(&times) <= whole)
        .unwrap_or_default();
    let room = room.saturating_sub(width(&auto));
    let (said, since) = if old.is_some() && room < width(&times) + SHORT {
        // Too narrow for both times: the age of old facts.
        (words(standing, approval, room, now_ms, t), String::new())
    } else {
        let approval = if old.is_some() {
            Approval::None
        } else {
            approval
        };
        let room = room.saturating_sub(width(&times));
        (plain(standing, approval, room, t), times)
    };
    let mut words = vec![
        Span::styled(said, tone(standing, t)),
        Span::styled(since, t.muted),
    ];
    if !auto.is_empty() {
        words.insert(0, Span::styled(auto, t.body));
    }
    [track(standing, whole, now_ms, t), Line::from(words)]
}

/// A followed change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    pub follow: Follow,
    /// `None`: not known, or no path (`path`).
    pub standing: Option<Standing>,
    /// It has a path (`gic_core::followed::has_path`): false for an
    /// issue that no PR closes.
    pub path: bool,
}

/// What is followed, for every view: a lookup per row, never a search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Follows {
    pub prs: HashMap<PrId, Followed>,
    pub issues: HashMap<IssueId, Followed>,
    /// Each PR by its repo and number, for rows that name it so (landed,
    /// activity, a commit in search).
    refs: gic_core::followed::Refs,
}

impl Follows {
    /// What the session sent, once it says the whole set: a pass ended,
    /// the limit held nothing out, and the follow file was read (review of
    /// #863: with a problem the choices are not known). Before that a
    /// change it does not list may be followed, so no view may say that it
    /// is not (`None`).
    pub fn of(view: &gic_core::followed::FollowedView) -> Option<Self> {
        let mut out = Self {
            refs: gic_core::followed::Refs::of(view)?,
            ..Self::default()
        };
        for row in &view.rows {
            let followed = Followed {
                follow: row.follow,
                standing: row.standing.clone(),
                path: row.has_path(),
            };
            match &row.what {
                gic_core::followed::What::Pr(id, _) => {
                    out.prs.insert(id.clone(), followed);
                }
                gic_core::followed::What::Issue(id, _) => {
                    out.issues.insert(id.clone(), followed);
                }
            }
        }
        Some(out)
    }

    /// How the set holds this PR, muted too; `None`: not in it.
    pub fn how(&self, id: &PrId) -> Option<Follow> {
        self.prs.get(id).map(|f| f.follow)
    }

    /// The PR `repo#number` is followed, not muted.
    pub fn follows_ref(&self, repo: &str, number: u64) -> bool {
        self.by_ref(repo, number).is_some()
    }

    /// The followed PR `repo#number`; `None`: not followed, or muted.
    pub fn by_ref(&self, repo: &str, number: u64) -> Option<&Followed> {
        self.id_of(repo, number).and_then(|id| self.pr(id))
    }

    /// The ID of the PR `repo#number` that the set holds, muted too
    /// (#889): what `*` acts on for a row that names its PR so
    /// (`Refs::id_of`).
    pub fn id_of(&self, repo: &str, number: u64) -> Option<&PrId> {
        self.refs.id_of(repo, number)
    }

    /// The followed PR; `None`: not followed, or muted.
    pub fn pr(&self, id: &PrId) -> Option<&Followed> {
        self.prs.get(id).filter(|f| f.follow != Follow::Muted)
    }

    pub fn issue(&self, id: &IssueId) -> Option<&Followed> {
        self.issues.get(id).filter(|f| f.follow != Follow::Muted)
    }
}

/// Cells of a row's mark in a list: the star, the four cells of its path
/// and a space (follow.md section 4: in lists both show for followed rows
/// only, from one function; in `:next` the cells show on every row).
pub const MARK_W: usize = STAR_W + CELLS + 1;

/// The heading over a path's cells, in each list that draws them.
pub const PATH_HEAD: &str = "PATH";

/// The heading over a row's mark, at most `MARK_W` cells: blank over the
/// star, then `PATH_HEAD` over the cells. A list draws it only with the
/// column.
pub const MARK_HEAD: &str = "  PATH";

/// A list row's mark: a followed change's star and the cells of its path
/// as of `now_ms`; else, muted or not followed, its blank. Always `MARK_W`
/// cells.
pub fn mark(followed: Option<&Followed>, now_ms: i64, t: &Theme) -> Vec<Span<'static>> {
    match followed {
        Some(f) if f.follow != Follow::Muted => {
            let mut out = vec![star(Some(f), t)];
            out.extend(path_cells(f.path, f.standing.as_ref(), now_ms, t));
            out
        }
        _ => vec![Span::raw(" ".repeat(MARK_W))],
    }
}

/// A `:next` row's mark (follow.md section 4, #962): every row has the
/// cells of its path, and a followed row its star too. A row that the set
/// holds (`held`) has `mark`'s mark, from what is followed: a muted row
/// has its blank, as in Following. Another row has the star's blank and
/// the cells of `standing`, the queue's read (`None`: not known, four
/// `?`); with no path (`path` false: an issue that no PR closes), blanks.
/// Always `MARK_W` cells.
pub fn queue_mark(
    held: Option<&Followed>,
    standing: Option<&Standing>,
    path: bool,
    now_ms: i64,
    t: &Theme,
) -> Vec<Span<'static>> {
    if held.is_some() {
        return mark(held, now_ms, t);
    }
    let mut out = vec![star(None, t)];
    out.extend(path_cells(path, standing, now_ms, t));
    out
}

/// The cells of `standing`'s path and the space after them, `CELLS + 1`
/// cells; with no path (`gic_core::followed::has_path` false), blanks.
fn path_cells(
    has_path: bool,
    standing: Option<&Standing>,
    now_ms: i64,
    t: &Theme,
) -> Vec<Span<'static>> {
    if !has_path {
        return vec![Span::raw(" ".repeat(CELLS + 1))];
    }
    let mut out = Vec::from(path(standing, now_ms, t));
    out.push(Span::raw(" "));
    out
}

/// `mark` of a row named by its repo and number.
pub fn mark_of_ref(
    follows: &Follows,
    repo: &str,
    number: Option<u64>,
    now_ms: i64,
    t: &Theme,
) -> Vec<Span<'static>> {
    mark(number.and_then(|n| follows.by_ref(repo, n)), now_ms, t)
}

/// The star of a row, or its blank: it always takes `STAR_W` cells, so no
/// column moves. The one function for the star.
pub fn star(followed: Option<&Followed>, t: &Theme) -> Span<'static> {
    match followed {
        Some(f) if f.follow != Follow::Muted => {
            Span::styled(format!("{} ", t.icons.star), t.accent)
        }
        _ => Span::raw(" ".repeat(STAR_W)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic_core::config::IconSet;
    use gic_core::merge::Blocker;

    const NOW: i64 = 1_800_000_000_000;

    fn at(stage: Stage, track: Track) -> Standing {
        Standing {
            stage,
            track,
            ci: MainCi::Passed,
            ci_unknown: None,
            since_ms: None,
            as_of_ms: Some(NOW - 2 * 3_600_000),
            old_ms: None,
            old_after_ms: None,
            release: (stage == Stage::Released).then(|| "v6.14.0".into()),
            via: (stage == Stage::Queue).then_some(Via::MergeQueue),
            prerelease: (stage == Stage::Prereleased).then(|| rc(false)),
        }
    }

    /// The first prerelease of v6.14.0, 6 days before it (#904).
    fn rc(only: bool) -> gic_core::standing::Prerelease {
        gic_core::standing::Prerelease {
            name: "v6.14.0-rc.1".into(),
            at_ms: Some(NOW - 8 * DAY),
            only,
        }
    }

    const DAY: i64 = 86_400_000;

    /// #949: in a repo that has only ever published prereleases, the
    /// prerelease is the release. The path ends there, and the words say
    /// released, marked (pre), with why; short, the tag as a prerelease.
    #[test]
    fn a_repo_of_prereleases_only_is_released_marked_pre() {
        let only = Standing {
            release: Some("v6.14.0-rc.1".into()),
            prerelease: Some(rc(true)),
            ..at(Stage::Released, Track::On)
        };
        assert!(only.ended());
        assert_eq!(cells(Some(&only)), [Cell::Done; CELLS]);
        assert_eq!(
            both(Some(&only), Approval::None),
            (
                "released in v6.14.0-rc.1 (pre) · this repo publishes only prereleases".to_owned(),
                "in rc.1 (pre)".to_owned()
            )
        );
        // Reverted after it: the release stays, then the revert.
        let reverted = Standing {
            track: Track::Off(Off::Reverted(Some(4830))),
            ..only
        };
        assert_eq!(
            both(Some(&reverted), Approval::None).0,
            "released in v6.14.0-rc.1 (pre) · this repo publishes only prereleases · reverted by #4830"
        );
    }

    /// #758: at `queue` by auto-merge the words say so, never "merge
    /// queue": a repo with auto-merge can have none.
    #[test]
    fn auto_merge_is_no_merge_queue() {
        let via = |via| Standing {
            via: Some(via),
            ..at(Stage::Queue, Track::On)
        };
        let words = |s: &Standing| both(Some(s), Approval::None);
        assert_eq!(
            words(&via(Via::AutoMerge)),
            ("auto-merge on".to_owned(), "auto-merge".to_owned())
        );
        assert_eq!(
            words(&via(Via::MergeQueue)),
            ("in the merge queue".to_owned(), "in queue".to_owned())
        );
    }

    /// Review of NEX-449: a PR that auto-merge can merge and that is off
    /// its path says auto-merge first, whole, and what fails after it, in
    /// the room.
    #[test]
    fn auto_merge_comes_first_also_off_the_path() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |s: &Standing, room| {
            let [_, words] = block(Some(s), Approval::None, NOW, room, &t);
            words.spans.iter().map(|s| &*s.content).collect::<String>()
        };
        let auto = |track| Standing {
            via: Some(Via::AutoMerge),
            ..at(Stage::Queue, track)
        };
        assert_eq!(said(&auto(Track::On), 60), "auto-merge on");
        let fails = auto(Track::Off(Off::ChecksFail(Some(2))));
        assert_eq!(said(&fails, 60), "auto-merge on · 2 checks fail");
        assert_eq!(said(&fails, 28), "2 checks fail");
        for room in 13..60 {
            assert!(width(&said(&fails, room)) <= room, "{room}");
        }
    }

    /// NEX-449: approved is no stage of the standing. Its words say it for
    /// a change in review that is on its path, never for one that is off
    /// it, elsewhere or old.
    #[test]
    fn an_approved_change_waits_for_its_merge() {
        let t = Theme::new(IconSet::Unicode, false);
        let said = |s: &Standing, a, cols| words(Some(s), a, cols, NOW, &t);
        let review = at(Stage::Review, Track::On);
        assert_eq!(said(&review, Approval::None, 60), "in review");
        assert_eq!(
            said(&review, Approval::Approved, 60),
            "approved, not merged yet"
        );
        assert_eq!(said(&review, Approval::Approved, SHORT), "approved");
        assert_eq!(said(&review, Approval::Ready, SHORT), "ready to merge");
        assert_eq!(said(&review, Approval::Bots, 60), "approved by bots only");
        assert_eq!(said(&review, Approval::Bots, SHORT), "approved by bots");
        let mut old = review.clone();
        old.old_ms = Some(NOW - 2 * 3_600_000);
        for s in [
            old,
            at(Stage::Review, Track::Off(Off::ChecksFail(Some(1)))),
            at(Stage::Queue, Track::On),
            at(Stage::Unreleased, Track::On),
        ] {
            assert!(!approved_now(Some(&s), Approval::Ready, NOW), "{s:?}");
            assert_eq!(
                said(&s, Approval::Ready, 60),
                said(&s, Approval::None, 60),
                "{s:?}"
            );
        }
        assert!(approved_now(Some(&review), Approval::Approved, NOW));
    }

    /// Each stage on its path, each reason off it and each one not known.
    fn every() -> Vec<Standing> {
        let off = |stage, why| at(stage, Track::Off(why));
        let unknown = |stage, why| at(stage, Track::Unknown(why));
        let mut all: Vec<Standing> = Stage::ALL.map(|s| at(s, Track::On)).into();
        all.extend([
            off(Stage::Unreleased, Off::Reverted(Some(4830))),
            off(Stage::MainCi, Off::Reverted(None)),
            off(Stage::Released, Off::Reverted(Some(4830))),
            off(Stage::Released, Off::MainFailing),
            off(Stage::Unreleased, Off::MainRedSince),
            off(Stage::Unreleased, Off::MainFailing),
            off(Stage::Review, Off::LeftQueue(Some("failed checks".into()))),
            off(Stage::Review, Off::LeftQueue(None)),
            off(Stage::Review, Off::ChecksFail(Some(1))),
            off(Stage::Review, Off::ChecksFail(Some(2))),
            off(Stage::Review, Off::ChecksFail(None)),
            off(Stage::Landed, Off::MainRedSince),
            unknown(Stage::Released, Unknown::RevertNotKnown),
            unknown(Stage::MainCi, Unknown::CiNotKnown),
            off(Stage::Review, Off::ChangesRequested),
            off(Stage::Review, Off::Conflict),
            off(Stage::Queue, Off::Blocked(Blocker::BehindBase)),
            Standing {
                via: Some(Via::AutoMerge),
                ..at(Stage::Queue, Track::On)
            },
            Standing {
                via: Some(Via::AutoMerge),
                ..off(Stage::Queue, Off::Blocked(Blocker::ReviewRequired(Some(1))))
            },
            unknown(Stage::Review, Unknown::NotRead),
            Standing {
                old_ms: Some(NOW - 2 * 3_600_000),
                ..at(Stage::Queue, Track::On)
            },
            Standing {
                old_ms: Some(NOW - 2 * 3_600_000),
                ..off(Stage::Unreleased, Off::Reverted(None))
            },
            unknown(Stage::MainCi, Unknown::NotSynced),
            unknown(Stage::MainCi, Unknown::NotLanded),
            unknown(Stage::Review, Unknown::Cut),
            unknown(Stage::Review, Unknown::Hidden),
            unknown(Stage::Unreleased, Unknown::ReleaseNotKnown),
            unknown(Stage::Released, Unknown::ReleaseNotKnown),
            Standing {
                release: None,
                ..unknown(Stage::Released, Unknown::ReleaseNotKnown)
            },
        ]);
        // #904: a prerelease is a stop on the way; in a repo of
        // prereleases only it is the release, marked (pre) (#949).
        all.extend([
            Standing {
                release: Some("v6.14.0-rc.1".into()),
                prerelease: Some(rc(true)),
                ..at(Stage::Released, Track::On)
            },
            Standing {
                prerelease: Some(gic_core::standing::Prerelease {
                    name: "v6.14.0".into(),
                    ..rc(false)
                }),
                ..at(Stage::Prereleased, Track::On)
            },
            unknown(Stage::Prereleased, Unknown::ReleaseNotKnown),
            off(Stage::Prereleased, Off::Reverted(Some(4830))),
            Standing {
                prerelease: Some(rc(false)),
                since_ms: Some(NOW - 2 * DAY),
                ..at(Stage::Released, Track::On)
            },
            Standing {
                prerelease: Some(rc(false)),
                since_ms: None,
                ..at(Stage::Released, Track::On)
            },
        ]);
        for stage in [Stage::Unreleased, Stage::Released] {
            for ci in [MainCi::Failed, MainCi::NoChecks, MainCi::NotKnown] {
                all.push(Standing {
                    ci,
                    ..at(stage, Track::On)
                });
            }
        }
        all.push(Standing {
            ci: MainCi::NotKnown,
            ci_unknown: None,
            ..off(Stage::Unreleased, Off::Reverted(Some(4830)))
        });
        all
    }

    fn table(set: IconSet) -> String {
        let t = Theme::new(set, false);
        let row = |s: Option<&Standing>| {
            let cells: String = path(s, NOW, &t)
                .iter()
                .map(|c| c.content.as_ref())
                .collect();
            let name = s.map_or_else(
                || "no standing".to_owned(),
                |s| {
                    let why = match &s.track {
                        Track::On => "on",
                        Track::Off(why) => why.as_str(),
                        Track::Unknown(why) => why.as_str(),
                    };
                    let ci = match (s.stage, s.ci) {
                        (Stage::Unreleased | Stage::Released, MainCi::Passed) => "",
                        (Stage::Unreleased | Stage::Released, ci) => ci.as_str(),
                        _ => "",
                    };
                    let old = if s.old_ms.is_some() { "old" } else { "" };
                    let old = match &s.prerelease {
                        Some(p) if p.only => format!("{old}only"),
                        Some(_) if s.stage == Stage::Released => format!("{old}pre"),
                        _ => old.to_owned(),
                    };
                    let auto = match s.via {
                        Some(Via::AutoMerge) => " auto-merge",
                        _ => "",
                    };
                    format!("{}{auto} {why} {ci}{old}", s.stage.as_str())
                },
            );
            format!(
                "{name:<36}{cells}  {:<42}{}\n",
                words(s, Approval::None, 60, NOW, &t),
                words(s, Approval::None, SHORT, NOW, &t)
            )
        };
        every()
            .iter()
            .map(|s| row(Some(s)))
            .chain([row(None)])
            .collect()
    }

    /// The age of old facts is cut last: it shows in each room that holds
    /// it and one word's start.
    #[test]
    fn the_age_of_old_facts_is_cut_last() {
        let t = Theme::new(IconSet::Unicode, false);
        for mut s in every() {
            s.old_ms = Some(NOW - 2 * 3_600_000);
            for cols in 12..60 {
                let said = words(Some(&s), Approval::None, cols, NOW, &t);
                assert!(width(&said) <= cols, "{cols}: {said}");
                let age = said.ends_with("(2h ago)") || said.ends_with("as of 2h ago");
                assert!(age, "{cols}: {said}");
            }
        }
    }

    /// Every standing: its cells, its long words and its short ones.
    #[test]
    fn every_standing_unicode() {
        insta::assert_snapshot!(table(IconSet::Unicode));
    }

    #[test]
    fn every_standing_ascii() {
        insta::assert_snapshot!(table(IconSet::Ascii));
    }

    /// The short words of gic's own texts fit a narrow column uncut.
    #[test]
    fn the_short_words_fit_a_narrow_column() {
        let t = Theme::new(IconSet::Unicode, false);
        for s in every() {
            let w = words(Some(&s), Approval::None, SHORT, NOW, &t);
            assert!(!w.contains(t.icons.ellipsis), "{s:?}: {w:?}");
        }
    }

    /// A cell never says more than the standing does.
    #[test]
    fn a_cell_is_never_a_guess() {
        use Cell::{Done, Later, Now, Off as Out, Unknown as Not};
        let of = |stage, why| cells(Some(&at(stage, Track::Off(why))));
        // Past its stage, the cell is how CI ended, on track or off it.
        for (ci, cell) in [
            (MainCi::Passed, Done),
            (MainCi::NoChecks, Done),
            (MainCi::Failed, Out),
            (MainCi::NotKnown, Not),
        ] {
            let with = |stage, track| {
                cells(Some(&Standing {
                    ci,
                    ..at(stage, track)
                }))
            };
            let reverted = || Track::Off(Off::Reverted(None));
            assert_eq!(
                with(Stage::Unreleased, Track::On),
                [Done, Done, cell, Now],
                "{ci:?}"
            );
            assert_eq!(
                with(Stage::Released, Track::On),
                [Done, Done, cell, Done],
                "{ci:?}"
            );
            for stage in [Stage::Unreleased, Stage::Released] {
                assert_eq!(with(stage, reverted()), [Done, Done, cell, Out], "{ci:?}");
            }
            let unknown = Track::Unknown(Unknown::ReleaseNotKnown);
            assert_eq!(
                with(Stage::Unreleased, unknown),
                [Done, Done, cell, Not],
                "{ci:?}"
            );
            // Before that stage it has no meaning.
            assert_eq!(
                with(Stage::MainCi, Track::On),
                [Done, Done, Now, Later],
                "{ci:?}"
            );
        }
        assert_eq!(
            of(Stage::MainCi, Off::Reverted(None)),
            [Done, Done, Out, Later]
        );
        // Its release stays; with none, it is later.
        let failing = Off::MainFailing;
        assert_eq!(of(Stage::Released, failing), [Done, Done, Out, Done]);
        let failing = Off::MainFailing;
        assert_eq!(of(Stage::Unreleased, failing), [Done, Done, Out, Later]);
        // Auto-merge can be on before the approval.
        let blocked = Off::Blocked(Blocker::ReviewRequired(Some(1)));
        assert_eq!(of(Stage::Queue, blocked), [Out, Later, Later, Later]);
        assert_eq!(
            of(Stage::Review, Off::LeftQueue(None)),
            [Now, Out, Later, Later]
        );
        assert_eq!(cells(None), [Not; CELLS]);
    }

    /// The Path block at three rooms: the PR view's at 80 columns, its
    /// facts column at 160, and a narrow preview.
    #[test]
    fn the_path_block() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut red = at(Stage::Unreleased, Track::Off(Off::MainRedSince));
        red.since_ms = Some(NOW - 14 * 60_000);
        let on = at(Stage::Queue, Track::On);
        let mut out = String::new();
        for room in [71, 49, 30] {
            for s in [Some(&red), Some(&on), None] {
                for line in block(s, Approval::None, NOW, room, &t) {
                    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
                    out.push_str(&format!("{room:>2} |{text}\n"));
                }
            }
        }
        insta::assert_snapshot!(out);
    }

    /// Each row of the block keeps to its room, at every width and in
    /// every set; the track shows its four cells from four columns on.
    #[test]
    fn the_path_block_keeps_to_its_room() {
        for set in [IconSet::Unicode, IconSet::Ascii] {
            let t = Theme::new(set, false);
            for mut s in every() {
                s.since_ms = Some(NOW - 90 * 86_400_000);
                for room in CELLS..80 {
                    for line in block(Some(&s), Approval::None, NOW, room, &t) {
                        // The age alone can be wider than a tiny room.
                        let w = super::super::text::line_width(&line);
                        assert!(w <= room.max(12), "{room}: {line:?}");
                    }
                    // Old facts say so in each room that holds it.
                    let [_, said] = block(Some(&s), Approval::None, NOW, room, &t);
                    let said: String = (said.spans.iter()).map(|s| s.content.as_ref()).collect();
                    let old = s.old_ms.is_some() && room >= 14;
                    assert!(!old || said.contains("2h ago"), "{room}: {said}");
                    let track = track(Some(&s), room, NOW, &t);
                    // One shape at every width that holds it.
                    let named = track.spans.iter().any(|s| s.content == "main CI");
                    assert_eq!(named, room >= 38, "{room}");
                    let of = |c: &Span<'_>| {
                        path(Some(&s), NOW, &t)
                            .iter()
                            .any(|p| p.content == c.content)
                    };
                    assert!(track.spans.iter().filter(|c| of(c)).count() >= CELLS);
                }
            }
        }
    }

    /// The cells say what is known, in every set: each takes one cell, and
    /// each of the five differs without colour.
    #[test]
    fn the_cells_differ_without_colour() {
        for set in [IconSet::Unicode, IconSet::Nerd, IconSet::Ascii] {
            let t = Theme::new(set, false);
            let p = t.icons.path();
            let all = [p.done, p.now, p.off, p.later, p.unknown];
            for (i, a) in all.iter().enumerate() {
                assert_eq!(width(a), 1, "{set:?} {a:?}");
                assert!(!all[..i].contains(a), "{set:?} {a:?}");
            }
            let drawn = path(None, NOW, &t);
            assert_eq!(drawn.len(), CELLS);
            assert!(drawn.iter().all(|c| c.content == p.unknown), "{set:?}");
        }
    }

    /// The star and its blank take the same cells. A muted change has
    /// none.
    #[test]
    fn the_star_keeps_its_place() {
        let t = Theme::new(IconSet::Unicode, true);
        let of = |follow| Followed {
            follow,
            standing: None,
            path: true,
        };
        for (f, shown) in [
            (Some(of(Follow::Auto)), true),
            (Some(of(Follow::Chosen)), true),
            (Some(of(Follow::Muted)), false),
            (None, false),
        ] {
            let s = star(f.as_ref(), &t);
            assert_eq!(width(&s.content), STAR_W, "{f:?}");
            assert_eq!(s.content.contains(t.icons.star), shown, "{f:?}");
        }
    }

    /// Words never pass their room, and a host's text is cleaned: at each
    /// width the long words or the short ones.
    #[test]
    fn words_keep_to_their_room() {
        let t = Theme::new(IconSet::Unicode, false);
        let mut all = every();
        all.push(at(
            Stage::Review,
            Track::Off(Off::LeftQueue(Some("evil\u{202e}\u{1b}[31m text".into()))),
        ));
        let mut tag = at(Stage::Released, Track::On);
        tag.release = Some("v1\u{202e}\u{1b}]0;x".into());
        all.push(tag);
        for s in &all {
            let long = words(Some(s), Approval::None, 1_000, NOW, &t);
            assert!(!long.contains(['\u{202e}', '\u{1b}']), "{long:?}");
            for cols in 0..60 {
                let w = words(Some(s), Approval::None, cols, NOW, &t);
                assert!(width(&w) <= cols, "{cols}: {w:?}");
                assert!(cols < width(&long) || w == long, "{cols}: {w:?}");
            }
        }
    }

    /// A muted change is not followed, for the views.
    #[test]
    fn a_muted_change_is_no_followed_one() {
        let id = |number| PrId {
            host: gic_proto::Host::github_com(),
            repo_db_id: 1,
            number,
        };
        let mut f = Follows::default();
        for (n, follow) in [(1, Follow::Auto), (2, Follow::Muted)] {
            let standing = None;
            f.prs.insert(
                id(n),
                Followed {
                    follow,
                    standing,
                    path: true,
                },
            );
        }
        assert!(f.pr(&id(1)).is_some());
        assert!(f.pr(&id(2)).is_none());
        assert!(f.pr(&id(3)).is_none());
    }
}

#[cfg(test)]
mod follows_tests {
    use super::*;
    use gic_core::config::IconSet;
    use gic_core::followed::{FollowedRow, FollowedView, What};

    const NOW: i64 = 1_800_000_000_000;
    const HOUR: i64 = 3_600_000;

    fn row(number: u64, follow: Follow) -> FollowedRow {
        let id = PrId {
            host: gic_proto::Host::github_com(),
            repo_db_id: 1,
            number,
        };
        FollowedRow {
            what: What::Pr(id, None),
            repo: "Org/API".into(),
            follow,
            standing: None,
            title: None,
            past_end: false,
            waits: None,
            fix_row: None,
        }
    }

    fn view(read_at_ms: Option<i64>, held_out: Option<u64>) -> FollowedView {
        FollowedView {
            rows: vec![
                row(1, Follow::Chosen),
                row(2, Follow::Muted),
                row(3, Follow::Auto),
            ],
            read_at_ms,
            held_out,
            problem: None,
        }
    }

    /// Review of #887: an issue that no PR closes has no path: its mark is
    /// the star and blanks, never four `?`. Old facts draw muted cells.
    #[test]
    fn no_path_is_blank_and_old_facts_are_muted() {
        let t = Theme::new(IconSet::Unicode, true);
        let text = |spans: Vec<Span<'static>>| {
            spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        let no_path = Followed {
            follow: Follow::Chosen,
            standing: None,
            path: false,
        };
        let drawn = text(mark(Some(&no_path), NOW, &t));
        assert_eq!(drawn, format!("{} {}", t.icons.star, " ".repeat(CELLS + 1)));
        assert_eq!(width(&drawn), MARK_W);
        let not_known = Followed {
            path: true,
            ..no_path
        };
        assert_eq!(
            text(mark(Some(&not_known), NOW, &t)),
            format!("{} ???? ", t.icons.star)
        );
        let mut s = Standing {
            stage: Stage::Queue,
            track: Track::On,
            ci: MainCi::Passed,
            ci_unknown: None,
            since_ms: None,
            as_of_ms: Some(NOW),
            old_ms: None,
            old_after_ms: None,
            release: None,
            via: None,
            prerelease: None,
        };
        assert!(path(Some(&s), NOW, &t).iter().any(|c| c.style != t.muted));
        s.old_ms = Some(NOW);
        assert!(path(Some(&s), NOW, &t).iter().all(|c| c.style == t.muted));
    }

    /// #962: `:next` draws the cells on every row. A row the set does not
    /// hold has the star's blank and its standing's cells (four `?` when
    /// not known); with no path, blanks. A followed row keeps `mark`'s
    /// mark, and a muted one its blank, whatever the queue read.
    #[test]
    fn the_queue_draws_every_rows_path_and_no_muted_one() {
        let t = Theme::new(IconSet::Unicode, true);
        let text = |spans: Vec<Span<'static>>| {
            spans
                .iter()
                .map(|s| s.content.to_string())
                .collect::<String>()
        };
        let s = Standing {
            stage: Stage::Queue,
            track: Track::On,
            ci: MainCi::Passed,
            ci_unknown: None,
            since_ms: None,
            as_of_ms: Some(NOW),
            old_ms: None,
            old_after_ms: None,
            release: None,
            via: None,
            prerelease: None,
        };
        let drawn = |held: Option<&Followed>, standing: Option<&Standing>, path: bool| {
            let spans = queue_mark(held, standing, path, NOW, &t);
            let drawn = text(spans);
            assert_eq!(width(&drawn), MARK_W, "{drawn:?}");
            drawn
        };
        assert_eq!(drawn(None, Some(&s), true), "  ✓◉◦◦ ");
        assert_eq!(drawn(None, None, true), "  ???? ");
        assert_eq!(drawn(None, None, false), " ".repeat(MARK_W));
        let followed = Followed {
            follow: Follow::Chosen,
            standing: None,
            path: true,
        };
        // Following's standing, not the queue's.
        assert_eq!(drawn(Some(&followed), Some(&s), true), "✶ ???? ");
        let muted = Followed {
            follow: Follow::Muted,
            ..followed
        };
        assert_eq!(drawn(Some(&muted), Some(&s), true), " ".repeat(MARK_W));
    }

    /// #899: a standing read while its facts were fresh, and no read
    /// since. Drawn after its first fact passed its limit, its cells are
    /// muted and its words say how old it is, in a list mark, the
    /// Following path and the Path block alike.
    #[test]
    fn facts_that_pass_their_limit_after_the_read_look_old() {
        let t = Theme::new(IconSet::Unicode, true);
        let s = Standing {
            stage: Stage::Queue,
            track: Track::On,
            ci: MainCi::Passed,
            ci_unknown: None,
            since_ms: None,
            as_of_ms: Some(NOW),
            // Read fresh: not old when read.
            old_ms: None,
            old_after_ms: Some(NOW + HOUR),
            release: None,
            via: Some(Via::MergeQueue),
            prerelease: None,
        };
        let followed = Followed {
            follow: Follow::Chosen,
            standing: Some(s.clone()),
            path: true,
        };
        let muted = |spans: &[Span<'_>]| spans.iter().all(|c| c.style == t.muted);
        // At its limit it is not old yet.
        let at = NOW + HOUR;
        assert!(!muted(&path(Some(&s), at, &t)));
        assert!(!muted(&mark(Some(&followed), at, &t)[1..CELLS + 1]));
        assert_eq!(
            words(Some(&s), Approval::None, 60, at, &t),
            "in the merge queue"
        );
        // Past it, with no new read.
        let at = NOW + 2 * HOUR;
        assert!(muted(&path(Some(&s), at, &t)));
        assert!(muted(&mark(Some(&followed), at, &t)[1..CELLS + 1]));
        assert_eq!(
            words(Some(&s), Approval::None, 60, at, &t),
            "in the merge queue · as of 2h ago"
        );
        let [track, said] = block(Some(&s), Approval::None, at, 80, &t);
        assert_eq!(track.spans[0].style, t.muted);
        let said: String = said.spans.iter().map(|c| c.content.as_ref()).collect();
        assert!(said.ends_with("as of 2h ago"), "{said}");
    }

    /// NEX-438: only a whole set says what is not followed: no pass yet, a
    /// limit that held some out, or a count not known, is none. A muted PR
    /// has no star; a PR is found by its repo in any case.
    #[test]
    fn only_a_whole_set_is_a_lookup() {
        assert!(Follows::of(&view(None, Some(0))).is_none());
        assert!(Follows::of(&view(Some(1), Some(2))).is_none());
        assert!(Follows::of(&view(Some(1), None)).is_none());
        let mut failed = view(Some(1), Some(0));
        failed.problem = Some("cannot read the follow file".into());
        assert!(Follows::of(&failed).is_none(), "the choices not known");
        let f = Follows::of(&view(Some(1), Some(0))).expect("whole");
        let id = |n| match row(n, Follow::Auto).what {
            What::Pr(id, _) => id,
            What::Issue(..) => unreachable!(),
        };
        assert!(f.pr(&id(1)).is_some() && f.pr(&id(3)).is_some());
        assert!(f.pr(&id(2)).is_none(), "muted");
        assert_eq!(f.how(&id(2)), Some(Follow::Muted));
        assert!(f.follows_ref("org/api", 1) && !f.follows_ref("org/api", 2));
        assert!(!f.follows_ref("org/api", 4));
    }

    /// #889: a PR that a row names by repo and number is the ID the set
    /// holds, muted too, the repo in any case. Not in the set, or the same
    /// name and number on two hosts: none, never a guess.
    #[test]
    fn a_pr_by_its_number_is_one_id_or_none() {
        let f = Follows::of(&view(Some(1), Some(0))).expect("whole");
        let id = |n| match row(n, Follow::Auto).what {
            What::Pr(id, _) => id,
            What::Issue(..) => unreachable!(),
        };
        assert_eq!(f.id_of("org/api", 1), Some(&id(1)));
        assert_eq!(f.id_of("ORG/Api", 2), Some(&id(2)), "muted too");
        assert_eq!(f.id_of("org/api", 4), None);
        assert_eq!(f.id_of("org/web", 1), None);
        let mut two = view(Some(1), Some(0));
        let mut other = row(1, Follow::Chosen);
        if let What::Pr(id, _) = &mut other.what {
            id.host = gic_proto::Host::parse("ghe.example.com").expect("a host");
        }
        two.rows.push(other);
        let f = Follows::of(&two).expect("whole");
        assert_eq!(f.id_of("org/api", 1), None, "two hosts");
        assert_eq!(f.id_of("org/api", 3), Some(&id(3)));
    }
}
