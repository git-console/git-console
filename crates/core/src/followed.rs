//! What is followed, as the Following tab shows it (NEX-438,
//! `docs/specs/follow.md`, section 2). Types alone: the pass that fills
//! them comes with the log.

use gic_proto::{IssueId, PrId};

use crate::cache::{PrSummary, StoredIssue};
use crate::issues::{self, Fix, FixPr, FixState};
use crate::scope::{People, Scope, Who};
use crate::standing::{Follow, Standing};

/// At most this many changes are followed.
pub const LIMIT: usize = 500;

/// Everything followed, as of the last good read of the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedView {
    /// Muted rows too, so that a view can wake one. In no order.
    pub rows: Vec<FollowedRow>,
    /// When the last whole pass ended: no age of the facts, which the rows
    /// hold (`Standing::as_of_ms`). `None`: no pass has ended yet, so
    /// `rows` may miss some.
    pub read_at_ms: Option<i64>,
    /// How many changes the limit holds out. `None`: not known, never 0.
    pub held_out: Option<u64>,
    /// Why the last read or pass failed: the rest is then that of the last
    /// good one. `None`: it did not fail. Can hold host text: clean it.
    pub problem: Option<String>,
}

impl FollowedView {
    /// The rows that are followed: a muted change is not.
    pub fn followed(&self) -> impl Iterator<Item = &FollowedRow> {
        (self.rows.iter()).filter(|r| r.follow != Follow::Muted)
    }

    /// What is off track of the followed changes that `scope` holds: the
    /// top line's count, by the marks of `gic status` (#911). `None`: no
    /// pass has ended, so it is not known.
    pub fn off_track(&self, scope: Option<&Scope>) -> Option<OffTrack> {
        self.read_at_ms?;
        let held = || (self.followed()).filter(|r| scope.is_none_or(|s| r.in_scope(s)));
        let standings = || (held().filter(|r| r.off())).filter_map(|r| r.standing.as_ref());
        Some(OffTrack {
            count: held().filter(|r| r.off()).count(),
            floor: self.problem.is_some()
                || self.held_out != Some(0)
                || held().any(FollowedRow::not_known),
            as_of_ms: standings().filter_map(|s| s.as_of_ms).max(),
            old_after_ms: standings().filter_map(|s| s.old_after_ms).max(),
        })
    }
}

/// A count of what is off track (`FollowedView::off_track`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OffTrack {
    pub count: usize,
    /// At least that many: the follow file was not read, the limit held
    /// some out, or where some stand is not known.
    pub floor: bool,
    /// When the newest of the changes it counts was read.
    pub as_of_ms: Option<i64>,
    /// When the last of them is old (`Standing::old_after_ms`).
    pub old_after_ms: Option<i64>,
}

impl OffTrack {
    /// When the newest of it was read, once all of it is old by the rule
    /// of Following's `as of` (`Standing::old_at`).
    pub fn old_at(&self, now_ms: i64) -> Option<i64> {
        self.as_of_ms
            .filter(|_| self.old_after_ms.is_some_and(|at| now_ms > at))
    }
}

/// The PRs of a whole set by repo name and number, for a row that names
/// its PR so (landed, activity, a commit in search).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Refs(std::collections::HashMap<u64, Vec<Ref>>);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Ref {
    /// Matched in any case.
    repo: String,
    id: PrId,
    muted: bool,
}

impl Refs {
    /// `None` while the set is not whole: no pass ended, the limit held
    /// some out, or the follow file was not read. A change it does not
    /// list may then be followed, so nothing says that it is not.
    pub fn of(view: &FollowedView) -> Option<Self> {
        if view.problem.is_some() || view.read_at_ms.is_none() || view.held_out != Some(0) {
            return None;
        }
        let mut out = Self::default();
        for row in &view.rows {
            if let What::Pr(id, _) = &row.what {
                // By number first: a lookup allocates nothing.
                out.0.entry(id.number).or_default().push(Ref {
                    repo: row.repo.clone(),
                    id: id.clone(),
                    muted: row.follow == Follow::Muted,
                });
            }
        }
        Some(out)
    }

    fn named(&self, repo: &str, number: u64) -> impl Iterator<Item = &Ref> {
        (self.0.get(&number).into_iter().flatten())
            .filter(move |r| r.repo.eq_ignore_ascii_case(repo))
    }

    /// The ID of the PR `repo#number` that the set holds, muted too.
    /// `None`: not in the set, or two PRs of that name and number (two
    /// hosts), as the name says nothing of the host: no guess.
    pub fn id_of(&self, repo: &str, number: u64) -> Option<&PrId> {
        let mut named = self.named(repo, number);
        let first = named.next()?;
        named.next().is_none().then_some(&first.id)
    }

    /// Whether I follow the PR `repo#number`: a muted one, I do not.
    /// `None`: two PRs of that name and number.
    pub fn follows(&self, repo: &str, number: u64) -> Option<bool> {
        let mut named = self.named(repo, number);
        match (named.next(), named.next()) {
            (None, _) => Some(false),
            (Some(r), None) => Some(!r.muted),
            (Some(_), Some(_)) => None,
        }
    }
}

/// A followed open PR whose list row is newer than its stored detail
/// (#670).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Behind {
    pub id: PrId,
    pub node_id: String,
    /// The update the detail does not hold.
    pub updated_at_ms: i64,
}

/// One followed, or muted, change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowedRow {
    pub what: What,
    /// `owner/name` of its repo, as last read. Host text.
    pub repo: String,
    pub follow: Follow,
    /// 30 days have passed since its merge or close (an issue: its fix's,
    /// `cache::read::FOLLOWED_AFTER_END_MS`): its path ended, whatever its
    /// stage (`docs/specs/follow.md`, section 2). A chosen row stays in
    /// the view; mine leaves it.
    pub past_end: bool,
    /// Where it stands; for an issue, where its fix stands. `None`: not
    /// known. An issue without a known fix has none.
    pub standing: Option<Standing>,
    /// A PR that is not stored: the title Landed read of it (#897), the
    /// only title such a row has. `None` for every other row: its title is
    /// its stored PR's or issue's. Host text.
    pub title: Option<String>,
    /// How long the thing it waits on usually takes (#669 items 1 and 2,
    /// #903), as the read measured its repo. `None`: it waits on no review,
    /// main CI or release, it is muted, or its path ended.
    pub waits: Option<Waits>,
    /// An issue whose fix is stored: the fix's own row, which its
    /// standing rests on. The closing PRs' read has a review decision
    /// too, from another time (NEX-449). `None` for a PR's row.
    pub fix_row: Option<Box<PrSummary>>,
}

/// How long the thing a followed change waits on usually takes (#669,
/// doc 72 section 3), of the repo it waits in: an issue's fix's. The read
/// measures each repo once for all its rows. A number that is not known
/// stays here with its reason; a view shows only a number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Waits {
    /// At `main_ci`: how long CI on the default branch usually takes,
    /// with `done_by_ms` of the row's own commit, and the branch's name
    /// as stored (host text). The branch is `None` when not stored.
    MainCi {
        expected: Box<crate::main_ci_time::Expected>,
        branch: Option<String>,
    },
    /// While `unreleased`: how often the repo releases.
    Release(crate::release_rhythm::Rhythm),
    /// In review and waiting for one (`review_wait::waits`): how long the
    /// repo's merged PRs into the row's base waited for a first review
    /// (#891 item 5, #903). With no stored base: `Wait::NotRead`, as the
    /// PR view's read says.
    Review(Box<crate::review_wait::Wait>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// As stored. `None`: not in the cache, so its title and its author
    /// are not known.
    Pr(PrId, Option<Box<PrSummary>>),
    /// An issue follows its fix, the PR that `issues::fix_of` shows, which
    /// can change between two reads. As stored, with its own state and its
    /// closing PRs. `None`: not in the cache.
    Issue(IssueId, Option<Box<StoredIssue>>),
}

impl FollowedRow {
    /// Its key in the follow file and in the log.
    pub fn key(&self) -> crate::follows::Key {
        match &self.what {
            What::Pr(id, _) => crate::follows::Key::Pr(id.clone()),
            What::Issue(id, _) => crate::follows::Key::Issue(id.clone()),
        }
    }

    /// Its own number: the PR's, or the issue's.
    pub fn number(&self) -> u64 {
        match &self.what {
            What::Pr(id, _) => id.number,
            What::Issue(id, _) => id.number,
        }
    }

    /// Host text. `None`: not known.
    pub fn title(&self) -> Option<&str> {
        match &self.what {
            What::Pr(_, Some(pr)) => Some(pr.title.as_str()),
            What::Pr(_, None) => self.title.as_deref(),
            What::Issue(_, i) => i.as_ref().map(|i| i.record.title.as_str()),
        }
    }

    /// Who wrote it, for the scope. Not known: no people term shows it.
    pub fn who(&self) -> Who<'_> {
        match &self.what {
            What::Pr(_, Some(pr)) => Who::of_pr(pr),
            What::Issue(_, Some(i)) => Who::of_issue(i),
            What::Pr(_, None) | What::Issue(_, None) => {
                Who::author(None, gic_proto::AuthorKind::Unknown)
            }
        }
    }

    /// Whether it is in the scope: its repo, its author and its labels.
    pub fn in_scope(&self, scope: &Scope) -> bool {
        scope.holds(&self.repo) && scope.holds_who(People::PRS, self.who())
    }

    /// An issue's fix; `None` for a PR.
    pub fn fix(&self) -> Option<Fix> {
        match &self.what {
            What::Pr(..) => None,
            What::Issue(_, i) => Some(issues::fix_of(
                i.as_ref().and_then(|i| i.record.fixes.as_ref()),
            )),
        }
    }

    /// The PR that an issue's fix is.
    pub fn fix_pr(&self) -> Option<&FixPr> {
        let (What::Issue(_, Some(i)), Some(Fix::Pr { at, .. })) = (&self.what, self.fix()) else {
            return None;
        };
        i.record.fixes.as_ref()?.prs.get(at)
    }

    /// When an issue's closing PRs were read, once that read is past its
    /// limit (`standing::FIXES_OLD_MS`, #900): what the row says of its
    /// fix is then old, also with no fix, and the words say its age. A
    /// fix's standing holds it already (`Standing::resting_on`). `None`:
    /// a PR, not read, or not old. Decided when a view draws, as
    /// `Standing::old_at`.
    pub fn fixes_old_at(&self, now_ms: i64) -> Option<i64> {
        let What::Issue(_, Some(i)) = &self.what else {
            return None;
        };
        let at = i.fixes_at_ms?;
        (now_ms.saturating_sub(at) > crate::standing::FIXES_OLD_MS).then_some(at)
    }

    /// When the read that an issue's row rests on was made, when no
    /// standing holds it (#900): the read of its closing PRs, for a row
    /// that has not ended. With a standing, `as_of_ms` holds that read
    /// already (`Standing::resting_on`). `None`: a PR, a standing, an
    /// end, or not read.
    pub fn fixes_as_of(&self) -> Option<i64> {
        let What::Issue(_, Some(i)) = &self.what else {
            return None;
        };
        if self.standing.is_some() || self.ended() {
            return None;
        }
        i.fixes_at_ms
    }

    /// The PR to open: itself, or an issue's fix. `None`: none is known.
    pub fn pr(&self) -> Option<(&str, u64)> {
        match &self.what {
            What::Pr(id, _) => Some((&self.repo, id.number)),
            What::Issue(..) => {
                let fix = self.fix_pr()?;
                Some((&fix.repo.full_name, fix.number))
            }
        }
    }

    /// Its path ended. A change where its standing is an end, or 30 days
    /// after its merge or close ([`Self::past_end`]). An issue follows its
    /// fix to a release; with none that can still land, its own close
    /// ends it.
    pub fn ended(&self) -> bool {
        self.ended_at(self.standing.as_ref().map(|s| (s.stage, s.ended())))
    }

    /// `ended`, with the stage of its standing and whether the standing
    /// ended given (`None`: not known): the world sync's read (#871) knows
    /// a PR's stage without keeping its whole standing.
    pub(crate) fn ended_at(&self, standing: Option<(crate::standing::Stage, bool)>) -> bool {
        let What::Issue(_, issue) = &self.what else {
            return self.past_end || standing.is_some_and(|(_, ended)| ended);
        };
        issue_ended(issue.as_deref(), self.past_end, standing)
    }

    /// It went off track: a fact says so. What is not known is not off.
    pub fn off(&self) -> bool {
        use crate::standing::Track;
        (self.standing.as_ref()).is_some_and(|s| matches!(s.track, Track::Off(_)))
    }

    /// Where it stands is not known. An issue that no PR closes is no such
    /// one: its own state says where it stands.
    pub fn not_known(&self) -> bool {
        use crate::standing::Track;
        match &self.standing {
            Some(s) => matches!(s.track, Track::Unknown(_)),
            // No standing, and a path: not known.
            None => self.has_path(),
        }
    }

    /// It has a path, so a view draws its four cells (`has_path`).
    pub fn has_path(&self) -> bool {
        has_path(self.standing.as_ref(), self.fix(), self.ended())
    }
}

/// Whether a change has a path, so a view draws its four cells
/// (`docs/specs/follow.md`, section 4; review of #887): a standing, or
/// one that is not known yet (four `?`). An issue that no PR closes
/// (`fix` is `Fix::None`) has none, and a row that ended with no
/// standing has none: its cells are blank, never four `?`. `fix`: `None`
/// for a PR. The one rule for every view: a followed row
/// (`FollowedRow::has_path`) and a `:next` issue row (`issue_has_path`).
pub fn has_path(standing: Option<&Standing>, fix: Option<Fix>, ended: bool) -> bool {
    standing.is_some() || (!ended && fix != Some(Fix::None))
}

/// `has_path` of an issue that is no followed row (`:next`'s YOUR ISSUES,
/// #962), with `standing`, its fix's standing.
pub fn issue_has_path(standing: Option<&Standing>, issue: &StoredIssue) -> bool {
    let at = standing.map(|s| (s.stage, s.ended()));
    let ended = issue_ended(Some(issue), false, at);
    let fix = issues::fix_of(issue.record.fixes.as_ref());
    has_path(standing, Some(fix), ended)
}

/// Whether an issue's row ended (`FollowedRow::ended_at`), with its fix's
/// stage and whether that standing ended (`None`: not known), and
/// whether the fix is 30 days past its end (`past_end`). `issue`: `None`
/// when it is not stored. The one rule of Following and of `:next`'s
/// issue rows (#962).
pub(crate) fn issue_ended(
    issue: Option<&StoredIssue>,
    past_end: bool,
    standing: Option<(crate::standing::Stage, bool)>,
) -> bool {
    use crate::standing::Stage;
    use issues::Standing as Is;
    // A fix that did not land where the issue needs it fixes nothing.
    let lost = matches!(standing, Some((Stage::Closed | Stage::MergedElsewhere, _)));
    if let (Some((_, ended)), false) = (standing, lost) {
        return past_end || ended;
    }
    let Some(i) = issue else {
        return false;
    };
    // Closed for good, whatever was not read; else a fix that was not
    // read can still be on its way.
    let given_up = matches!(i.standing(), Is::NotPlanned | Is::Duplicate);
    let closed = given_up || matches!(i.standing(), Is::Done | Is::Closed);
    match issues::fix_of(i.record.fixes.as_ref()) {
        _ if lost => closed,
        Fix::None => closed,
        Fix::NotRead | Fix::Unread { .. } => given_up,
        Fix::Pr { state, .. } => closed && state == FixState::Closed,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::demo::world::{self, Time};
    use crate::standing::{Off, Stage, Track};

    pub(crate) const NOW: i64 = 1_800_000_000_000;
    pub(crate) const MIN: i64 = 60_000;

    /// A merged PR `o/r1#number` that I chose, off its path for `why`
    /// since 20 minutes, from facts read a minute ago.
    pub(crate) fn off(number: u64, why: Off) -> FollowedRow {
        let mut pr = crate::overlap::tests::summary(1, number, 1);
        pr.author_login = Some("kim".into());
        if !matches!(why, Off::LeftQueue(_)) {
            pr.state = gic_proto::PrState::Merged;
        }
        let known = world::pr_view(Time::live(NOW - MIN), 4790).standing;
        FollowedRow {
            what: What::Pr(pr.id.clone(), Some(Box::new(pr))),
            repo: "o/r1".into(),
            follow: Follow::Chosen,
            past_end: false,
            standing: Some(Standing {
                stage: Stage::Unreleased,
                track: Track::Off(why),
                since_ms: Some(NOW - 20 * MIN),
                ..known.expect("the demo's merged PR stands")
            }),
            title: None,
            waits: None,
            fix_row: None,
        }
    }

    /// The whole set, as a pass found it.
    pub(crate) fn view(rows: Vec<FollowedRow>) -> FollowedView {
        FollowedView {
            rows,
            read_at_ms: Some(NOW),
            held_out: Some(0),
            problem: None,
        }
    }

    /// #670: the top line's count: off track, not muted, in the scope. One
    /// whose track is not known does not count, and makes the count a
    /// floor, as in `gic status`; so does a set that is not whole. With no
    /// pass it is not known. It is old once all that it counts is old.
    #[test]
    fn the_count_of_what_is_off_track_is_of_known_facts() {
        let mut muted = off(3, Off::MainFailing);
        muted.follow = Follow::Muted;
        let mut v = view(vec![
            off(1, Off::MainRedSince),
            off(2, Off::Conflict),
            muted,
        ]);
        let scope = |line: &str| Scope::parse(None, line).unwrap();
        let said = |v: &FollowedView, scope: Option<&Scope>| {
            v.off_track(scope).map(|o| (o.count, o.floor))
        };
        assert_eq!(said(&v, None), Some((2, false)));
        assert_eq!(said(&v, Some(&scope("@kim"))), Some((2, false)));
        assert_eq!(said(&v, Some(&scope("-@kim"))), Some((0, false)));
        let mut unknown = off(4, Off::MainFailing);
        unknown.standing.as_mut().unwrap().track = Track::Unknown(crate::standing::Unknown::Cut);
        v.rows.push(unknown);
        assert_eq!(said(&v, None), Some((2, true)), "#4 can be off");
        assert_eq!(said(&v, Some(&scope("-@kim"))), Some((0, false)));
        v.rows.pop();
        v.held_out = None;
        assert_eq!(said(&v, None), Some((2, true)), "at least");
        // One of the two is old: the count is of now. Both: it is old.
        let age = |v: &mut FollowedView, i: usize, at: i64| {
            let s = v.rows[i].standing.as_mut().unwrap();
            (s.as_of_ms, s.old_after_ms) = (Some(at), Some(at + 20 * MIN));
        };
        age(&mut v, 0, NOW - 180 * MIN);
        assert_eq!(v.off_track(None).unwrap().old_at(NOW), None);
        age(&mut v, 1, NOW - 120 * MIN);
        let old = v.off_track(None).unwrap().old_at(NOW);
        assert_eq!(old, Some(NOW - 120 * MIN), "its newest read");
        v.read_at_ms = None;
        assert_eq!(said(&v, None), None, "no pass ended");
    }

    /// NEX-438: whether I follow the PR that a row names by its repo and
    /// number: known only of a whole set; a muted one I do not follow.
    #[test]
    fn a_whole_set_says_which_named_prs_i_follow() {
        let mut muted = off(2, Off::MainFailing);
        muted.follow = Follow::Muted;
        let mut v = view(vec![off(1, Off::MainFailing), muted]);
        let refs = Refs::of(&v).unwrap();
        let said = |n| refs.follows("O/R1", n);
        assert_eq!(
            [said(1), said(2), said(3)],
            [Some(true), Some(false), Some(false)]
        );
        assert!(refs.id_of("o/r1", 2).is_some(), "`*` still names it");
        // The same name and number on another host: no guess.
        let mut twin = off(1, Off::MainFailing);
        let What::Pr(id, _) = &mut twin.what else {
            unreachable!()
        };
        id.host = gic_proto::Host::parse("ghe.example.com").unwrap();
        v.rows.push(twin);
        assert_eq!(Refs::of(&v).unwrap().follows("o/r1", 1), None);
        v.problem = Some("cannot read the follow file".into());
        assert_eq!(Refs::of(&v), None);
    }
}
