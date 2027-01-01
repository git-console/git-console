//! What changed in a section between two reads (NEX-255): the rows the
//! list marks and tints after a sync. Only stored facts on both sides
//! count: a row read for the first time, a fact not read before, or a
//! first load is no change. A healthy change (CI turned green, approved)
//! changes the glyph only and is no change here.

use crate::cache::{CheckKind, CheckRecord, PrDetailView, PrDetailsView, PrSummary, ReviewRecord};
use crate::checks::Outcome;
use crate::ci::{CiNow, Why};
use crate::review::ReviewNow;
use gic_proto::{CiState, Mergeable, PrId, PrState, ReviewDecision};

/// How a row changed, the most urgent first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Change {
    /// CI turned red, changes were requested, or the PR now conflicts.
    Escalation,
    /// A new push, a new comment, or a row new to the section.
    Update,
}

/// The last known conflict answer of each PR, for its head (NEX-412).
/// GitHub answers `mergeable: UNKNOWN` while it checks a moved base, so
/// a new conflict reads MERGEABLE, UNKNOWN, CONFLICTING, and the read
/// before the conflict knows nothing. A view keeps one of these across
/// its reads: a read that does not know the answer compares with the
/// last one known for the same head. A new head starts fresh: a push
/// changes the answer. Only rows of the latest read are kept.
#[derive(Debug, Default)]
pub struct Merges(std::collections::HashMap<PrId, (String, bool)>);

impl Merges {
    /// Keep `conflict` for the PR's head, when both are known.
    fn note(&mut self, id: &PrId, head: Option<&String>, conflict: Option<bool>) {
        if let (Some(head), Some(c)) = (head, conflict) {
            match self.0.get_mut(id) {
                Some(kept) => *kept = (head.clone(), c),
                None => {
                    self.0.insert(id.clone(), (head.clone(), c));
                }
            }
        }
    }

    /// The last known answer for this head.
    fn was(&self, id: &PrId, head: Option<&String>) -> Option<bool> {
        let (kept, c) = self.0.get(id)?;
        (Some(kept) == head).then_some(*c)
    }

    /// Record a read the view does not compare (a first read, another
    /// section, a search not synced yet): its known answers stay true
    /// for the next read that is compared (review of #596).
    pub fn keep<'a>(&mut self, rows: impl IntoIterator<Item = &'a PrSummary>) {
        let mut listed = std::collections::HashSet::new();
        for p in rows {
            listed.insert(&p.id);
            self.note(&p.id, head(p), conflict(p));
        }
        self.0.retain(|id, _| listed.contains(id));
    }

    /// Forget every PR: another account (NEX-279).
    pub fn clear(&mut self) {
        self.0.clear();
    }
}

/// The rows of `new` that changed since `old`, a read of the same
/// section, in `new`'s order. `now_ms` decides the CI shown, as the
/// list does. `merges` holds the last known conflict answers across the
/// view's reads (NEX-412). By reference: a view's rows are never cloned
/// for it.
pub fn of<'a>(
    old: impl IntoIterator<Item = &'a PrSummary>,
    new: impl IntoIterator<Item = &'a PrSummary>,
    now_ms: i64,
    merges: &mut Merges,
) -> Vec<(PrId, Change)> {
    let before: std::collections::HashMap<&PrId, &PrSummary> =
        old.into_iter().map(|p| (&p.id, p)).collect();
    let mut listed = std::collections::HashSet::new();
    let out = new
        .into_iter()
        .filter_map(|p| {
            listed.insert(&p.id);
            let change = match before.get(&p.id) {
                None => Some(Change::Update),
                Some(o) => {
                    merges.note(&o.id, head(o), conflict(o));
                    row(o, p, now_ms, merges)
                }
            };
            merges.note(&p.id, head(p), conflict(p));
            change.map(|c| (p.id.clone(), c))
        })
        .collect();
    merges.0.retain(|id, _| listed.contains(id));
    out
}

fn row(old: &PrSummary, new: &PrSummary, now_ms: i64, merges: &Merges) -> Option<Change> {
    let (Some(a), Some(b)) = (&old.details, &new.details) else {
        // Not read before, or not now: nothing to compare.
        return (new.comments_count > old.comments_count).then_some(Change::Update);
    };
    // The read before, else the last answer known for this head.
    let was = conflict(old).or_else(|| merges.was(&new.id, head(new)));
    let conflicts = was == Some(false) && conflict(new) == Some(true);
    if turned_red(a, b, now_ms) || changes_asked(a, b) || conflicts {
        return Some(Change::Escalation);
    }
    (pushed(a, b) || new.comments_count > old.comments_count).then_some(Change::Update)
}

/// How a count moved between two reads (NEX-268).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Count {
    Up,
    Down,
}

/// How a count moved. `None`: it did not, or one of the reads does not
/// know it.
pub fn count(was: Option<u64>, now: Option<u64>) -> Option<Count> {
    match now?.cmp(&was?) {
        std::cmp::Ordering::Greater => Some(Count::Up),
        std::cmp::Ordering::Less => Some(Count::Down),
        std::cmp::Ordering::Equal => None,
    }
}

/// The rows of `new` whose comment count moved since `old`, a read of the
/// same section. A row new to the section has no count to compare.
pub fn comments<'a>(
    old: impl IntoIterator<Item = &'a PrSummary>,
    new: impl IntoIterator<Item = &'a PrSummary>,
) -> Vec<(PrId, Count)> {
    let before: std::collections::HashMap<&PrId, u64> =
        old.into_iter().map(|p| (&p.id, p.comments_count)).collect();
    new.into_iter()
        .filter_map(|p| {
            let moved = count(before.get(&p.id).copied(), Some(p.comments_count))?;
            Some((p.id.clone(), moved))
        })
        .collect()
}

fn head(p: &PrSummary) -> Option<&String> {
    p.details.as_ref()?.head_sha.as_ref()
}

/// CI known and not red before, red now. A head not checked for
/// workflows that wait has a rollup that is not red (#658).
fn turned_red(a: &PrDetailsView, b: &PrDetailsView, now_ms: i64) -> bool {
    let red = |ci: CiNow| matches!(ci, CiNow::Known(Some(CiState::Failure | CiState::Error)));
    let (ci_a, ci_b) = (a.ci(now_ms), b.ci(now_ms));
    let known = matches!(
        ci_a,
        CiNow::Known(_) | CiNow::Unknown(Why::NotChecked | Why::NotCounted)
    );
    known && !red(ci_a) && red(ci_b)
}

/// No change requested before, by a known review state; one now.
fn changes_asked(a: &PrDetailsView, b: &PrDetailsView) -> bool {
    let changes = |r: ReviewNow| match r {
        ReviewNow::Decision(ReviewDecision::ChangesRequested) => Some(true),
        ReviewNow::NoDecision(o) => Some(o.changes_requested > 0),
        ReviewNow::Decision(_) => Some(false),
        ReviewNow::Unknown => None,
    };
    changes(a.review_now()) == Some(false) && changes(b.review_now()) == Some(true)
}

/// Whether the row's PR conflicts: `None` when not known (not read, or
/// GitHub's UNKNOWN). Only an open PR conflicts.
fn conflict(p: &PrSummary) -> Option<bool> {
    match p.details.as_ref().and_then(|d| d.mergeable) {
        _ if p.state != PrState::Open => Some(false),
        Some((Mergeable::Conflicting, _)) => Some(true),
        Some((Mergeable::Mergeable, _)) => Some(false),
        _ => None,
    }
}

/// Both heads known, and another now.
fn pushed(a: &PrDetailsView, b: &PrDetailsView) -> bool {
    matches!((&a.head_sha, &b.head_sha), (Some(x), Some(y)) if x != y)
}

/// A check by what makes runs the same check (`checks::same`), owned:
/// a re-run or a new push keeps it, as the checks view keeps its row.
pub type CheckId = (
    CheckKind,
    String,
    Option<String>,
    Option<String>,
    Option<u64>,
);

pub fn check_id(c: &CheckRecord) -> CheckId {
    let (kind, name, workflow, event, app) = crate::checks::same(c);
    (
        kind,
        name.to_owned(),
        workflow.map(str::to_owned),
        event.map(str::to_owned),
        app,
    )
}

/// `id` as a check stored before gic read apps holds it (NEX-396).
pub fn without_app(id: &CheckId) -> CheckId {
    (id.0, id.1.clone(), id.2.clone(), id.3.clone(), None)
}

/// The checks of `new` that changed, against `seen`: each check read
/// since the view opened, by `check_id`, with its outcome at its latest
/// read (NEX-409). A new head lists its checks over time, and a check
/// can leave a read and come back: only a check never seen is new (an
/// update). One that failed since a known state escalates. While no
/// check was seen, a read marks nothing, as a first read. `seen` takes
/// in `new`. A check seen with no app (stored before gic read apps,
/// NEX-396) is the same check as the read that brings its app.
pub fn checks(
    seen: &mut std::collections::HashMap<CheckId, Outcome>,
    new: &[(Outcome, &CheckRecord)],
) -> Vec<(CheckId, Change)> {
    let first = seen.is_empty();
    let mut out = Vec::new();
    for (o, c) in new {
        let id = check_id(c);
        if id.4.is_some()
            && !seen.contains_key(&id)
            && let Some(was) = seen.remove(&without_app(&id))
        {
            seen.insert(id.clone(), was);
        }
        let change = match seen.get(&id) {
            None => Some(Change::Update),
            Some(Outcome::Failed | Outcome::Unknown) => None,
            Some(_) if *o == Outcome::Failed => Some(Change::Escalation),
            Some(_) => None,
        };
        seen.insert(id.clone(), *o);
        if let Some(change) = change.filter(|_| !first) {
            out.push((id, change));
        }
    }
    out
}

/// A fact of the PR view (NEX-409), by what it is, never by its row.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Fact {
    /// The PR's line, which names the head.
    Head,
    Merge,
    Base,
    Review,
    Ci,
    Journey,
    /// The threads' counts.
    Threads,
    /// A reviewer's row, by login.
    Reviewer(String),
    /// A conversation comment, by its database ID.
    Comment(u64),
}

/// One read of a PR, as the PR view shows it.
#[derive(Clone, Copy)]
pub struct PrRead<'a> {
    pub pr: &'a PrSummary,
    pub detail: Option<&'a PrDetailView>,
    pub landing: Option<&'a crate::landed::PrLanding>,
}

impl PrRead<'_> {
    fn journey(&self, now_ms: i64) -> Option<crate::journey::Journey> {
        let life = self.detail?.life.as_ref()?;
        Some(crate::journey::of(&crate::journey::Input {
            created_at_ms: self.pr.created_at_ms,
            state: self.pr.state,
            author: self.pr.author_login.as_deref(),
            life: Some(life),
            landing: self.landing,
            base: self.pr.details.as_ref().and_then(|d| d.base_ref.as_deref()),
            merged_at_ms: None,
            now_ms,
        }))
    }
}

/// The facts of the PR view that changed between two reads of one PR
/// (NEX-409), by the list's rules (`of`): CI turned red, changes
/// requested, a new conflict, a PR newly blocked or a new removal from
/// the merge queue escalate; a push, a stage of the journey that came or
/// moved, a change of the threads' counts, a review or a comment new to
/// the view, and a PR newly in the merge queue are updates. Only facts
/// known on both sides count; a healthy change (CI green, no conflict)
/// changes only the glyph. `merges` holds the last known conflict
/// answer across the view's reads (NEX-412).
pub fn pr(
    old: PrRead<'_>,
    new: PrRead<'_>,
    now_ms: i64,
    merges: &mut Merges,
) -> Vec<(Fact, Change)> {
    let mut out = Vec::new();
    if old.pr.id != new.pr.id {
        return out;
    }
    if let (Some(a), Some(b)) = (&old.pr.details, &new.pr.details) {
        if pushed(a, b) {
            out.push((Fact::Head, Change::Update));
        }
        if turned_red(a, b, now_ms) {
            out.push((Fact::Ci, Change::Escalation));
        }
        if changes_asked(a, b) {
            out.push((Fact::Review, Change::Escalation));
        }
    }
    // The Base line shows `merge::mergeable`: the row's, else the
    // detail's.
    let conflict = |r: PrRead<'_>| match crate::merge::mergeable(r.pr, r.detail) {
        _ if r.pr.state != PrState::Open => Some(false),
        Some((Mergeable::Conflicting, _)) => Some(true),
        Some((Mergeable::Mergeable, _)) => Some(false),
        _ => None,
    };
    // The read before, else the last answer known for this head.
    merges.note(&old.pr.id, head(old.pr), conflict(old));
    let was = conflict(old).or_else(|| merges.was(&new.pr.id, head(new.pr)));
    merges.note(&new.pr.id, head(new.pr), conflict(new));
    if was == Some(false) && conflict(new) == Some(true) {
        out.push((Fact::Base, Change::Escalation));
    }
    out.extend(merge(old, new));
    // The detail's facts: only between two detail reads.
    let (Some(a), Some(b)) = (old.detail, new.detail) else {
        return out;
    };
    if let (Some(x), Some(y)) = (old.journey(now_ms), new.journey(now_ms)) {
        use crate::journey::State;
        let done = |s: &crate::journey::Stage| (s.state == State::Done).then_some(s.at_ms);
        // Only a stage known before: one not known then (not read, or
        // landed data still to come) is no change when it becomes known.
        let known = |s: &crate::journey::Stage| matches!(s.state, State::Done | State::None);
        let moved = y.stages.iter().any(|s| {
            let was = x.stage(s.kind);
            known(was) && done(s).is_some() && done(s) != done(was)
        });
        // A new removal from the merge queue that the Journey line shows
        // as `left the queue … (reason)` in warn (NEX-417), also when the
        // PR is ready again, which the merge line does not escalate. One
        // it does not show (queued again, merged) is only a moved stage.
        let open = new.pr.state == PrState::Open;
        let left = y
            .left_queue(open)
            .is_some_and(|r| x.removals.as_ref().is_some_and(|a| a.last() != Some(r)));
        if left {
            out.push((Fact::Journey, Change::Escalation));
        } else if moved {
            out.push((Fact::Journey, Change::Update));
        }
    }
    let counts = |d: &PrDetailView| {
        let open = d.threads.iter().filter(|t| !t.is_resolved).count();
        let outdated = d.threads.iter().filter(|t| t.is_outdated).count();
        (open, d.threads.len() - open, outdated)
    };
    let new_thread = b
        .threads
        .iter()
        .any(|t| !a.threads.iter().any(|o| o.node_id == t.node_id));
    if counts(a) != counts(b) || new_thread {
        out.push((Fact::Threads, Change::Update));
    }
    let asks = |r: &ReviewRecord| r.state == "CHANGES_REQUESTED";
    let shown = a.reviews_shown();
    for r in b.reviews_shown() {
        let Some(login) = &r.author_login else {
            continue;
        };
        let was = shown
            .iter()
            .find(|o| o.author_login.as_ref() == Some(login));
        let change = match was {
            Some(o) if o.state == r.state && o.submitted_at_ms == r.submitted_at_ms => continue,
            Some(o) if asks(r) && !asks(o) => Change::Escalation,
            None if asks(r) => Change::Escalation,
            _ => Change::Update,
        };
        out.push((Fact::Reviewer(login.clone()), change));
    }
    if let (Some(x), Some(y)) = (&a.conversation, &b.conversation) {
        // A comment older than every one read before was cut, not new.
        let oldest = x.comments.iter().map(|c| c.created_at_ms).min();
        out.extend(
            y.comments
                .iter()
                .filter(|c| {
                    // None read before: new only if GitHub had none.
                    oldest.map_or(x.total == 0, |o| c.created_at_ms >= o)
                        && !x.comments.iter().any(|o| o.db_id == c.db_id)
                })
                .map(|c| (Fact::Comment(c.db_id), Change::Update)),
        );
    }
    out
}

/// The merge line (`merge::of`): blocked now, from a known verdict that
/// was not, escalates; in the merge queue now, from one that was not, is
/// an update.
fn merge(old: PrRead<'_>, new: PrRead<'_>) -> Option<(Fact, Change)> {
    use crate::merge::Verdict;
    let (was, _) = crate::merge::of(old.pr, old.detail);
    let (now, _) = crate::merge::of(new.pr, new.detail);
    let known = |v: &Verdict| matches!(v, Verdict::Ready | Verdict::Blocked | Verdict::InQueue(_));
    if !known(&was) {
        return None;
    }
    match (&was, &now) {
        (Verdict::Blocked, _) | (Verdict::InQueue(_), Verdict::InQueue(_)) => None,
        (_, Verdict::Blocked) => Some((Fact::Merge, Change::Escalation)),
        (_, Verdict::InQueue(_)) => Some((Fact::Merge, Change::Update)),
        _ => None,
    }
}

/// The landed commits of `new` that changed since `old`, a read of the
/// same window (NEX-255, NEX-262), by `(repo, oid)`: a commit new to
/// the window is an update; one whose CI failed since is an escalation.
/// CI that was not known before is no change.
pub fn landed(
    old: &[crate::landed::LandedRow],
    new: &[crate::landed::LandedRow],
    now_ms: i64,
) -> Vec<((String, String), Change)> {
    use crate::landed::Ci;
    let before: std::collections::HashMap<(&str, &str), Ci> = old
        .iter()
        .map(|r| ((r.repo.as_str(), r.oid.as_str()), r.ci_at(now_ms)))
        .collect();
    // The oldest row read before: a commit older than it was not new,
    // only out of the rows read (an older read, `m`).
    let oldest = old.iter().map(|r| r.landed_at_ms).min();
    new.iter()
        .filter_map(|r| {
            let ci = r.ci_at(now_ms);
            let change = match before.get(&(r.repo.as_str(), r.oid.as_str())) {
                None if oldest.is_some_and(|o| r.landed_at_ms >= o) => Change::Update,
                None => return None,
                Some(was) => match (was, ci) {
                    (
                        Ci::Pass
                        | Ci::Running
                        | Ci::Waiting
                        | Ci::Pending
                        | Ci::Cancelled
                        | Ci::NoRuns,
                        Ci::Fail,
                    ) => Change::Escalation,
                    _ => return None,
                },
            };
            Some(((r.repo.clone(), r.oid.clone()), change))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlap::tests::summary;

    const NOW: i64 = 1_790_000_000_000;

    fn details(ci: Option<CiState>, review: Option<ReviewDecision>, head: &str) -> PrDetailsView {
        PrDetailsView {
            runs: None,
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: review,
            ci_state: ci,
            head_sha: Some(head.repeat(40)),
            fetched_at_ms: NOW,
            ci_known: true,
            ci_at_ms: NOW,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW),
            retention: crate::ci::Retention::default(),
            review_known: true,
            opinions: None,
            size: None,
            mergeable: Some((Mergeable::Mergeable, NOW)),
            areas: None,
            auto_merge: None,
        }
    }

    fn pr(n: u64, d: Option<PrDetailsView>) -> PrSummary {
        let mut p = summary(1, n, NOW);
        p.details = d;
        p
    }

    /// NEX-268: a count moved only between two reads that know it.
    #[test]
    fn a_count_moves_between_two_known_reads() {
        assert_eq!(count(Some(3), Some(4)), Some(Count::Up));
        assert_eq!(count(Some(4), Some(3)), Some(Count::Down));
        assert_eq!(count(Some(0), Some(1)), Some(Count::Up));
        for same in [(Some(3), Some(3)), (None, Some(3)), (Some(3), None)] {
            assert_eq!(count(same.0, same.1), None, "{same:?}");
        }
    }

    /// NEX-268: comment counts compare by the PR's ID, not by its place: a
    /// row that is new, gone or in another place has no count that moved.
    #[test]
    fn comment_counts_compare_by_id() {
        let with = |n: u64, comments: u64| {
            let mut p = pr(n, None);
            p.comments_count = comments;
            p
        };
        let old = [with(1, 3), with(2, 5), with(3, 0), with(4, 9)];
        let new = [with(9, 7), with(3, 2), with(2, 4), with(1, 3)];
        assert_eq!(
            comments(&old, &new),
            [(with(3, 0).id, Count::Up), (with(2, 0).id, Count::Down),]
        );
        assert_eq!(comments([], &new), []);
    }

    /// NEX-255: escalations (CI turned red, changes requested, a new
    /// conflict) and updates (a push, a comment, a new row); a healthy
    /// change, a first read and an unchanged row are none.
    #[test]
    fn changes_are_escalations_updates_or_none() {
        use CiState::{Failure, Pending, Success};
        let base = || details(Some(Pending), Some(ReviewDecision::ReviewRequired), "a");
        let mut conflict = base();
        conflict.mergeable = Some((Mergeable::Conflicting, NOW));
        let old = vec![
            pr(1, Some(base())),
            pr(2, Some(base())),
            pr(3, Some(base())),
            pr(4, Some(base())),
            pr(5, Some(base())),
            pr(6, Some(base())),
            pr(7, None),
            pr(8, Some(base())),
        ];
        let mut commented = pr(6, Some(base()));
        commented.comments_count = 2;
        let new = vec![
            pr(
                1,
                Some(details(
                    Some(Failure),
                    Some(ReviewDecision::ReviewRequired),
                    "a",
                )),
            ),
            pr(
                2,
                Some(details(
                    Some(Pending),
                    Some(ReviewDecision::ChangesRequested),
                    "a",
                )),
            ),
            pr(3, Some(conflict)),
            pr(
                4,
                Some(details(Some(Success), Some(ReviewDecision::Approved), "a")),
            ),
            pr(
                5,
                Some(details(
                    Some(Pending),
                    Some(ReviewDecision::ReviewRequired),
                    "b",
                )),
            ),
            commented,
            pr(7, Some(details(Some(Failure), None, "a"))),
            pr(8, Some(base())),
            pr(9, Some(base())),
        ];
        let got: Vec<(u64, Change)> = of(&old, &new, NOW, &mut Merges::default())
            .into_iter()
            .map(|(id, c)| (id.number, c))
            .collect();
        assert_eq!(
            got,
            [
                (1, Change::Escalation),
                (2, Change::Escalation),
                (3, Change::Escalation),
                (5, Change::Update),
                (6, Change::Update),
                (9, Change::Update),
            ]
        );
    }

    fn row(n: u64, at: i64, ci: crate::landed::Ci) -> crate::landed::LandedRow {
        use crate::landed::{LandedRow, PrLink, Release, RevertLink};
        LandedRow {
            closes: Vec::new(),
            followed: None,
            reverted_at_ms: None,
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            rewritten: false,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: "o/r".into(),
            oid: format!("{n:0>40}"),
            headline: format!("commit {n}"),
            author_login: None,
            landed_at_ms: at,
            kind: "pr_merge".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::Pr(n),
            ci,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverts_also: Vec::new(),
            reverted_by: RevertLink::None,
            revert: crate::landed::RevertState::None,
            retention: crate::ci::Retention { days: Some(90) },
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            retry_not_known: false,
            timing: Default::default(),
            failed_checks: Vec::new(),
            stable: None,
        }
    }

    /// NEX-255: a landing new to the window is an update; CI that failed
    /// since is an escalation; an older row read by `m`, CI not known
    /// before, a first read and a healthy change are none.
    #[test]
    fn landed_changes_are_new_landings_and_new_failures() {
        use crate::landed::Ci;
        let h = 3_600_000;
        let old = vec![
            row(2, NOW - h, Ci::Running),
            row(3, NOW - 2 * h, Ci::Unknown),
            row(4, NOW - 3 * h, Ci::Running),
            // #870: CI that waited, or had not finished, and fails now.
            row(6, NOW - 4 * h, Ci::Waiting),
            row(7, NOW - 5 * h, Ci::Pending),
        ];
        let new = vec![
            row(1, NOW, Ci::Running),
            row(2, NOW - h, Ci::Fail),
            row(3, NOW - 2 * h, Ci::Fail),
            row(4, NOW - 3 * h, Ci::Pass),
            row(6, NOW - 4 * h, Ci::Fail),
            row(7, NOW - 5 * h, Ci::Fail),
            row(5, NOW - 9 * h, Ci::Pass),
        ];
        let got: Vec<(String, Change)> = landed(&old, &new, NOW)
            .into_iter()
            .map(|((_, oid), c)| (oid.trim_start_matches('0').to_owned(), c))
            .collect();
        assert_eq!(
            got,
            [
                ("1".into(), Change::Update),
                ("2".into(), Change::Escalation),
                ("6".into(), Change::Escalation),
                ("7".into(), Change::Escalation),
            ]
        );
        assert!(landed(&[], &new, NOW).is_empty(), "a first read");
    }

    fn check(name: &str, status: &str, conclusion: Option<&str>) -> CheckRecord {
        CheckRecord {
            app_id: None,
            is_required: None,
            key: format!("run:{}", name.len()),
            kind: CheckKind::Run,
            name: name.into(),
            workflow: Some("ci".into()),
            event: Some("pull_request".into()),
            status: Some(status.into()),
            conclusion: conclusion.map(str::to_owned),
            started_at_ms: None,
            completed_at_ms: None,
            url: None,
            attempt: None,
            description: None,
        }
    }

    /// NEX-409: a check that failed since a known state escalates, a
    /// check never seen is an update, by what makes it the same check: a
    /// re-run with a new key is the same row. Passing, running again, a
    /// failure from a state not known, a check that comes back, and
    /// reads before any check was seen are none.
    #[test]
    fn check_changes_are_new_failures_and_new_checks() {
        fn ran(c: &[CheckRecord]) -> Vec<(Outcome, CheckRecord)> {
            c.iter()
                .map(|c| (crate::checks::outcome(c), c.clone()))
                .collect()
        }
        fn refs(v: &[(Outcome, CheckRecord)]) -> Vec<(Outcome, &CheckRecord)> {
            v.iter().map(|(o, c)| (*o, c)).collect()
        }
        let names = |got: Vec<(CheckId, Change)>| -> Vec<(String, Change)> {
            got.into_iter()
                .map(|((_, name, ..), c)| (name, c))
                .collect()
        };
        let mut seen = std::collections::HashMap::new();
        assert!(checks(&mut seen, &[]).is_empty(), "no checks yet");
        let old = ran(&[
            check("build", "IN_PROGRESS", None),
            check("lint", "COMPLETED", Some("FAILURE")),
            check("test", "IN_PROGRESS", None),
            check("odd", "COMPLETED", Some("SOMETHING_NEW")),
            check("deploy", "IN_PROGRESS", None),
        ]);
        assert!(checks(&mut seen, &refs(&old)).is_empty(), "a first list");
        // `deploy` leaves a read and comes back: not new.
        assert!(checks(&mut seen, &refs(&old[..4])).is_empty());
        let mut rerun = check("build", "COMPLETED", Some("FAILURE"));
        rerun.key = "run:99".into();
        let new = ran(&[
            rerun,
            check("lint", "IN_PROGRESS", None),
            check("test", "COMPLETED", Some("SUCCESS")),
            check("odd", "COMPLETED", Some("FAILURE")),
            check("docs", "QUEUED", None),
            check("deploy", "IN_PROGRESS", None),
        ]);
        assert_eq!(
            names(checks(&mut seen, &refs(&new))),
            [
                ("build".into(), Change::Escalation),
                ("docs".into(), Change::Update)
            ]
        );
    }

    fn detail_read() -> PrDetailView {
        PrDetailView {
            pending_review: None,
            asks: None,
            base_oid: None,
            fetched_at_ms: NOW,
            pr_updated_at_ms: None,
            checks_at_ms: NOW,
            head_sha: Some("a".repeat(40)),
            ci_state: None,
            checks: Vec::new(),
            check_medians: Vec::new(),
            run_again: Vec::new(),
            checks_total: 0,
            events_known: true,
            merge: Some(crate::merge::MergeFacts {
                auto_merge: Default::default(),
                state: Some("CLEAN".into()),
                mergeable: Some("MERGEABLE".into()),
                queue: None,
                rules: None,
                below: None,
            }),
            reviews: Vec::new(),
            opinions: None,
            requested_reviewers: Vec::new(),
            requested_total: 0,
            threads: Vec::new(),
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            stack_layers: None,
            conversation: Some(crate::cache::Conversation {
                comments: vec![comment(1, NOW - 10)],
                total: 1,
                reviews: None,
            }),
            life: Some(crate::life::Life {
                merged_at_ms: None,
                closed_at_ms: None,
                reviews: Vec::new(),
                reviews_total: 0,
                journey: Some(crate::life::JourneyFacts::default()),
            }),
        }
    }

    fn comment(db_id: u64, at: i64) -> crate::cache::ConversationComment {
        crate::cache::ConversationComment {
            db_id,
            author_login: Some("sam".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            body: String::new(),
            created_at_ms: at,
            minimized: false,
            minimized_reason: None,
        }
    }

    fn review(who: &str, state: &str, at: i64) -> ReviewRecord {
        ReviewRecord {
            author_login: Some(who.into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: state.into(),
            submitted_at_ms: Some(at),
            body: None,
            commit: None,
        }
    }

    fn thread(id: &str, resolved: bool) -> crate::cache::ThreadRecord {
        crate::cache::ThreadRecord {
            node_id: id.into(),
            path: "a.rs".into(),
            line: Some(1),
            original_line: Some(1),
            start_line: None,
            diff_side: None,
            is_resolved: resolved,
            is_outdated: false,
            comments: Vec::new(),
            comments_total: 0,
            viewer_can_resolve: None,
            viewer_can_unresolve: None,
        }
    }

    fn facts(
        old: (&PrSummary, &PrDetailView),
        new: (&PrSummary, &PrDetailView),
    ) -> Vec<(Fact, Change)> {
        fn read<'a>((pr, d): (&'a PrSummary, &'a PrDetailView)) -> PrRead<'a> {
            PrRead {
                pr,
                detail: Some(d),
                landing: None,
            }
        }
        let mut got = super::pr(read(old), read(new), NOW, &mut Merges::default());
        got.sort_by_key(|(f, _)| format!("{f:?}"));
        got
    }

    /// NEX-409: the PR view's facts change by the list's rules. A push,
    /// a stage that came, a new thread, a review and a comment new to
    /// the view are updates; red CI, changes requested, a conflict and a
    /// PR newly blocked escalate. The same read, a healthy change and
    /// another PR are none.
    #[test]
    fn pr_facts_change_by_the_lists_rules() {
        use CiState::{Failure, Pending, Success};
        let base = || details(Some(Pending), Some(ReviewDecision::ReviewRequired), "a");
        let (p0, d0) = (pr(1, Some(base())), detail_read());
        assert!(facts((&p0, &d0), (&p0, &d0)).is_empty(), "the same read");

        // Healthy: CI green, approved. The glyph changes; no tint.
        let p1 = pr(
            1,
            Some(details(Some(Success), Some(ReviewDecision::Approved), "a")),
        );
        assert!(facts((&p0, &d0), (&p1, &d0)).is_empty(), "healthy");

        // Escalations from the row: red CI, changes requested, conflict.
        let mut bad = details(Some(Failure), Some(ReviewDecision::ChangesRequested), "a");
        bad.mergeable = Some((Mergeable::Conflicting, NOW));
        let p2 = pr(1, Some(bad));
        let mut d2 = detail_read();
        d2.merge.as_mut().unwrap().state = Some("DIRTY".into());
        assert_eq!(
            facts((&p0, &d0), (&p2, &d2)),
            [
                (Fact::Base, Change::Escalation),
                (Fact::Ci, Change::Escalation),
                (Fact::Merge, Change::Escalation),
                (Fact::Review, Change::Escalation),
            ]
        );

        // Updates from the detail: a stage that came (approved), a new
        // thread, a new review and a new comment; a push.
        let p3 = pr(
            1,
            Some(details(
                Some(Pending),
                Some(ReviewDecision::ReviewRequired),
                "b",
            )),
        );
        let mut d3 = detail_read();
        d3.head_sha = Some("b".repeat(40));
        d3.life
            .as_mut()
            .unwrap()
            .journey
            .as_mut()
            .unwrap()
            .approvals = vec![review("lena", "APPROVED", NOW - 5)];
        d3.threads = vec![thread("T1", false)];
        d3.threads_total = 1;
        d3.reviews = vec![
            review("lena", "APPROVED", NOW - 5),
            review("kim", "CHANGES_REQUESTED", NOW - 4),
        ];
        d3.conversation
            .as_mut()
            .unwrap()
            .comments
            .push(comment(2, NOW - 1));
        // A comment older than every one read before was cut, not new.
        d3.conversation
            .as_mut()
            .unwrap()
            .comments
            .push(comment(3, NOW - 99));
        assert_eq!(
            facts((&p0, &d0), (&p3, &d3)),
            [
                (Fact::Comment(2), Change::Update),
                (Fact::Head, Change::Update),
                (Fact::Journey, Change::Update),
                (Fact::Reviewer("kim".into()), Change::Escalation),
                (Fact::Reviewer("lena".into()), Change::Update),
                (Fact::Threads, Change::Update),
            ]
        );
        // A thread resolved changes the counts.
        let mut d4 = d3.clone();
        d4.threads = vec![thread("T1", true)];
        assert_eq!(
            facts((&p3, &d3), (&p3, &d4)),
            [(Fact::Threads, Change::Update)]
        );

        // Another PR, and a first detail read, change nothing.
        let other = pr(2, Some(bad_ci()));
        assert!(facts((&p0, &d0), (&other, &d0)).is_empty(), "another PR");
        let first = super::pr(
            PrRead {
                pr: &p0,
                detail: None,
                landing: None,
            },
            PrRead {
                pr: &p0,
                detail: Some(&d3),
                landing: None,
            },
            NOW,
            &mut Merges::default(),
        );
        assert!(first.is_empty(), "a first detail read: {first:?}");
    }

    /// Review of #584: a stage that was not known is no change when it
    /// becomes known (a detail stored before the journey was read, or
    /// landed data that comes later); the first comment on a PR with
    /// none is new.
    #[test]
    fn a_stage_not_known_before_is_no_change_and_a_first_comment_is() {
        let p = pr(1, Some(details(Some(CiState::Pending), None, "a")));
        let mut was = detail_read();
        was.life.as_mut().unwrap().journey = None;
        was.conversation = Some(crate::cache::Conversation {
            comments: Vec::new(),
            total: 0,
            reviews: None,
        });
        let mut now = detail_read();
        now.life
            .as_mut()
            .unwrap()
            .journey
            .as_mut()
            .unwrap()
            .approvals = vec![review("lena", "APPROVED", NOW - 5)];
        now.conversation = Some(crate::cache::Conversation {
            comments: vec![comment(7, NOW - 1)],
            total: 1,
            reviews: None,
        });
        assert_eq!(
            facts((&p, &was), (&p, &now)),
            [(Fact::Comment(7), Change::Update)]
        );
    }

    /// NEX-417: a PR taken out of the merge queue escalates the Journey
    /// line, which says `left the queue … (reason)`, also when its
    /// merge line turns Ready (no Blocked to escalate). The same
    /// removal read again, and a removal not known before, are none. A
    /// removal the line does not show (the PR was queued again, or then
    /// merged) is only the stage that moved: an update (review of #595).
    #[test]
    fn a_new_removal_from_the_queue_escalates_the_journey() {
        use crate::life::{Item, ItemKind};
        let p = pr(1, Some(details(Some(CiState::Success), None, "a")));
        let with = |items: Vec<Item>| {
            let mut d = detail_read();
            let j = d.life.as_mut().unwrap().journey.as_mut().unwrap();
            j.items_total = items.len() as u64;
            j.items = items;
            d
        };
        let queued = Item {
            kind: ItemKind::Queued,
            at_ms: NOW - 50,
        };
        let removed = |at_ms| Item {
            kind: ItemKind::Unqueued {
                reason: Some("CI_FAILED".into()),
            },
            at_ms,
        };
        let mut in_queue = with(vec![queued.clone()]);
        in_queue.merge.as_mut().unwrap().queue = Some(crate::merge::QueueEntry {
            position: 1,
            state: "QUEUED".into(),
            eta_secs: None,
        });
        // Out of the queue and ready (`CLEAN`) again.
        let left = with(vec![queued.clone(), removed(NOW - 10)]);
        assert_eq!(
            facts((&p, &in_queue), (&p, &left)),
            [(Fact::Journey, Change::Escalation)]
        );
        assert!(facts((&p, &left), (&p, &left)).is_empty(), "the same one");
        // A second removal later is new again.
        let again = with(vec![
            queued.clone(),
            removed(NOW - 10),
            queued.clone(),
            removed(NOW - 5),
        ]);
        assert_eq!(
            facts((&p, &left), (&p, &again)),
            [(Fact::Journey, Change::Escalation)]
        );
        // Removed and queued again between two reads: in the queue now,
        // so the line says `queued`; its newer entry moved the stage.
        let queued_again = Item {
            kind: ItemKind::Queued,
            at_ms: NOW - 5,
        };
        let mut back = with(vec![
            queued.clone(),
            removed(NOW - 10),
            queued_again.clone(),
        ]);
        back.merge = in_queue.merge.clone();
        assert_eq!(
            facts((&p, &in_queue), (&p, &back)),
            [(Fact::Journey, Change::Update)]
        );
        // Then merged from the queue: no longer open.
        let mut merged = with(vec![
            queued.clone(),
            removed(NOW - 10),
            queued_again,
            Item {
                kind: ItemKind::Unqueued {
                    reason: Some("MERGED".into()),
                },
                at_ms: NOW - 1,
            },
        ]);
        merged.life.as_mut().unwrap().merged_at_ms = Some(NOW - 1);
        let mut p_merged = p.clone();
        p_merged.state = PrState::Merged;
        assert_eq!(
            facts((&p, &in_queue), (&p_merged, &merged)),
            [(Fact::Journey, Change::Update)]
        );
        // Removals not known before (the events were cut): no change.
        let mut cut = with(vec![queued]);
        cut.life
            .as_mut()
            .unwrap()
            .journey
            .as_mut()
            .unwrap()
            .items_total = 9;
        assert!(facts((&p, &cut), (&p, &left)).is_empty(), "not known");
    }

    /// NEX-412: GitHub answers UNKNOWN while it checks a moved base. For
    /// one head, MERGEABLE, UNKNOWN, CONFLICTING escalates at the
    /// conflict, in the list (`of`) and in the PR view (`pr`). With a
    /// push in between, the new head starts fresh: no escalation. A
    /// view's memory keeps only the rows of its latest read.
    #[test]
    fn a_conflict_after_unknown_escalates_for_one_head() {
        let row = |head: &str, m| {
            let mut d = details(Some(CiState::Pending), None, head);
            d.mergeable = Some((m, NOW));
            pr(1, Some(d))
        };
        let (ok, unknown, conflict) = (
            Mergeable::Mergeable,
            Mergeable::Unknown,
            Mergeable::Conflicting,
        );
        // The list.
        let reads = |middle: &str| {
            let mut merges = Merges::default();
            let reads = [row("a", ok), row(middle, unknown), row(middle, conflict)];
            let mut got = Vec::new();
            for w in reads.windows(2) {
                got.push(of(&w[..1], &w[1..], NOW, &mut merges));
            }
            got
        };
        let id = || pr(1, None).id;
        assert_eq!(
            reads("a"),
            [vec![], vec![(id(), Change::Escalation)]],
            "one head"
        );
        assert_eq!(
            reads("b"),
            [vec![(id(), Change::Update)], vec![]],
            "a push in between: only the push"
        );
        // A row that left the read is forgotten.
        let mut merges = Merges::default();
        of(&[row("a", ok)], &[row("a", unknown)], NOW, &mut merges);
        of(&[row("a", unknown)], &[pr(2, None)], NOW, &mut merges);
        assert!(merges.0.is_empty(), "{merges:?}");

        // The PR view.
        let d = detail_read();
        let view = |middle: &str| {
            let mut merges = Merges::default();
            let reads = [row("a", ok), row(middle, unknown), row(middle, conflict)];
            let read = |p| PrRead {
                pr: p,
                detail: Some(&d),
                landing: None,
            };
            let mut base = Vec::new();
            for w in reads.windows(2) {
                let got = super::pr(read(&w[0]), read(&w[1]), NOW, &mut merges);
                base.push(got.contains(&(Fact::Base, Change::Escalation)));
            }
            base
        };
        assert_eq!(view("a"), [false, true], "one head");
        assert_eq!(view("b"), [false, false], "a push in between");
    }

    fn bad_ci() -> PrDetailsView {
        details(Some(CiState::Failure), None, "a")
    }

    /// CI that was not known turning red is no escalation: it was not
    /// read before, so nothing changed that gic saw.
    #[test]
    fn unknown_ci_turning_red_is_no_escalation() {
        let mut was = details(None, None, "a");
        was.ci_known = false;
        let old = vec![pr(1, Some(was))];
        let new = vec![pr(1, Some(details(Some(CiState::Failure), None, "a")))];
        assert!(of(&old, &new, NOW, &mut Merges::default()).is_empty());
    }

    /// #658: a head not checked for workflows that wait has a rollup that
    /// is not red, so red after it is an escalation, as after passing.
    #[test]
    fn a_head_not_checked_turning_red_is_an_escalation() {
        let mut was = details(Some(CiState::Success), None, "a");
        was.waiting_not_known = Some(Why::NotChecked);
        let old = vec![pr(1, Some(was))];
        let new = vec![pr(1, Some(bad_ci()))];
        let got = of(&old, &new, NOW, &mut Merges::default());
        assert_eq!(got, [(pr(1, None).id, Change::Escalation)]);
    }
}
