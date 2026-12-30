//! Terminal alerts (NEX-132): tell a user who is away that something
//! needs them. On by default (founder, 2026-10-01): a new review request,
//! CI failing on one of my PRs, a default branch of my world turning red;
//! and of what I follow (NEX-438, founder 2026-11-24): main is red since
//! it landed, it left the merge queue, it was reverted, it was released.
//!
//! An alert of the first three is a change between two complete reads of
//! the same cache by this process: the first read after start, or after an
//! account switch, is only the baseline. One of what I follow is an event
//! of the log (`of_log`), which a restart neither repeats nor loses. A
//! snoozed PR never alerts. Unknown CI is not
//! failing. The text holds only gic's words and refs, never titles: lock
//! screens and notification centres show it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use gic_proto::PrRef;

use crate::followed::{FollowedRow, FollowedView, What};
use crate::name::BRAND;
use crate::standing::{Off, Stage, Standing, Track};

/// What can alert. An alert names its first item in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    /// A change I follow: main is red since it landed.
    MainFailed,
    Reverted,
    LeftQueue,
    ReviewRequested,
    CiFailedOnMine,
    MainRed,
    Released,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::ReviewRequested,
        Kind::CiFailedOnMine,
        Kind::MainRed,
        Kind::MainFailed,
        Kind::LeftQueue,
        Kind::Reverted,
        Kind::Released,
    ];

    /// Its name in `[alerts] on`, as `gic next` names the reason, or the
    /// log its event.
    pub fn name(self) -> &'static str {
        match self {
            Kind::ReviewRequested => "review_requested",
            Kind::CiFailedOnMine => "ci_failed_on_mine",
            Kind::MainRed => "main_red",
            Kind::MainFailed => "main_failed",
            Kind::LeftQueue => "left_queue",
            Kind::Reverted => "reverted",
            Kind::Released => "released",
        }
    }

    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// What it says of `name`: a ref, or the repo of a default branch.
    fn say(self, name: &str) -> String {
        match self {
            Kind::ReviewRequested => format!("review requested on {name}"),
            Kind::CiFailedOnMine => format!("CI failed on {name}"),
            Kind::MainRed => format!("default branch turned red in {name}"),
            Kind::MainFailed => format!("{name}: CI on main fails since it landed"),
            Kind::LeftQueue => format!("{name}: left the merge queue"),
            Kind::Reverted => format!("{name}: reverted"),
            Kind::Released => format!("{name}: released"),
        }
    }

    /// Whether this kind needs `:next`'s searches.
    pub fn reads_next(self) -> bool {
        matches!(self, Kind::ReviewRequested | Kind::CiFailedOnMine)
    }

    /// Whether this kind needs my world's sync: the default branches, and
    /// where each change I follow stands.
    pub fn reads_world(self) -> bool {
        self == Kind::MainRed || self.of_log()
    }

    /// Whether the log of what I follow tells it (NEX-438).
    pub fn of_log(self) -> bool {
        matches!(
            self,
            Kind::MainFailed | Kind::LeftQueue | Kind::Reverted | Kind::Released
        )
    }
}

/// Alerts keep the syncs they need going while the user is away, up to
/// this long without a key; then gic waits for the user (the founder's
/// cap, 2026-10-01).
pub const STOP: Duration = Duration::from_secs(8 * 60 * 60);

/// `:next`'s searches sync this often for alerts: the away cadence.
pub const EVERY: Duration = crate::session::schedule::AWAY;

/// What one read of `:next` holds for alerts: per reason and stable PR
/// ID (never the ref: a renamed repo is no news), the ref to name.
pub type Prs = BTreeMap<(Kind, String), String>;

/// The PRs that wait on me for an alert's reason, from one read of
/// `:next`. Snoozed PRs count too: they never alert while snoozed, and
/// one that wakes is not new (NEX-139).
pub fn of_queue(shown: &crate::next::Shown, on: &[Kind]) -> Prs {
    use crate::next::Reason;
    shown
        .queue
        .rows
        .iter()
        .chain(&shown.snoozed)
        .flat_map(|row| {
            row.reasons.iter().filter_map(move |r| {
                let kind = match r {
                    Reason::ReviewRequested => Kind::ReviewRequested,
                    Reason::CiFailedOnMine => Kind::CiFailedOnMine,
                    _ => return None,
                };
                on.contains(&kind)
                    .then(|| ((kind, row.pr.id.to_string()), row.pr.pr_ref.to_string()))
            })
        })
        .collect()
}

/// The kinds whose search this read of `:next` got whole: complete, or
/// missing only PRs an organization hides from the token (NEX-140). For
/// those, a PR that is not in the read left the search.
pub fn complete_kinds(shown: &crate::next::Shown, on: &[Kind]) -> Vec<Kind> {
    use crate::next::Source;
    let whole = |src: Source| {
        shown.queue.sources.iter().any(|(s, st)| {
            *s == src
                && st
                    .as_ref()
                    .is_some_and(crate::cache::SyncStatus::complete_for_token)
        })
    };
    on.iter()
        .copied()
        .filter(|k| match k {
            Kind::ReviewRequested => whole(Source::ReviewRequested),
            Kind::CiFailedOnMine => whole(Source::Mine),
            // No search gives them.
            _ => false,
        })
        .collect()
}

/// The PRs of a read of `:next` that only a label term keeps out of the
/// scope (NEX-320), by stable ID: [`Seen`] holds them out, as a label can
/// go under the same scope. Not a snoozed PR: one that wakes is not new.
pub fn held_out(shown: &crate::next::Shown, scope: &crate::scope::Scope) -> BTreeSet<String> {
    let rows = shown.queue.rows.iter();
    rows.filter(|row| scope.only_labels_hide(&row.pr))
        .map(|row| row.pr.id.to_string())
        .collect()
}

/// The alert items a scope holds (NEX-320, NEX-321): a branch by its
/// repo, a PR by its repo, its author and its labels, from the read of
/// `:next` it came from. A people or a label term never hides a red
/// branch. A PR that was held out and is snoozed now does not alert.
pub fn held(
    mut items: Vec<(Kind, String)>,
    scope: &crate::scope::Scope,
    shown: Option<&crate::next::Shown>,
) -> Vec<(Kind, String)> {
    let out = |s: &crate::next::Shown| {
        let waits = s.queue.rows.iter().filter(|row| !scope.holds_pr(&row.pr));
        let rows = waits.chain(&s.snoozed);
        rows.map(|row| row.pr.pr_ref.to_string())
            .collect::<BTreeSet<_>>()
    };
    let hidden = shown.map(out).unwrap_or_default();
    items.retain(|(kind, name)| match kind {
        Kind::MainRed => scope.holds(name),
        Kind::ReviewRequested | Kind::CiFailedOnMine => !hidden.contains(name),
        // `of_log` asked the scope.
        Kind::MainFailed | Kind::LeftQueue | Kind::Reverted | Kind::Released => true,
    });
    items
}

/// One alert of a change I follow: the PR it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub kind: Kind,
    pub pr: PrRef,
}

/// What the log's news alerts (NEX-438, `docs/specs/config.md`): each
/// event whose kind is `on`, of a change that `view` says is followed, in
/// `scope`, not muted and not snoozed, and whose standing in `view` says
/// now what the event said, from facts that are not old. So a change that
/// is on its path again, or whose standing is not known, never alerts. An
/// issue's event is its fix's, while that PR is its fix. One PR once, also
/// when I follow it and its issue.
pub fn of_log(
    news: &[crate::follow_log::News],
    view: &FollowedView,
    snoozes: &crate::next::snooze::Snoozes,
    scope: Option<&crate::scope::Scope>,
    on: &[Kind],
    now_ms: i64,
) -> Vec<Told> {
    let mut out: Vec<Told> = Vec::new();
    for n in news {
        let Some(kind) = kind_of(n.kind).filter(|k| on.contains(k)) else {
            continue;
        };
        let told = (view.followed())
            .find(|r| r.key() == n.change)
            .filter(|r| scope.is_none_or(|s| r.in_scope(s)))
            .filter(|r| (r.standing.as_ref()).is_some_and(|s| holds_now(kind, s, now_ms)))
            .filter(|r| !snoozed(r, snoozes))
            .and_then(|r| {
                let (repo, number) = match &r.what {
                    What::Pr(id, _) => (&r.repo, id.number),
                    What::Issue(..) => {
                        let fix = r.fix_pr()?;
                        (n.pr.repo_db_id == fix.repo.db_id).then_some(())?;
                        (&fix.repo.full_name, fix.number)
                    }
                };
                (n.pr.number == number && !repo.is_empty()).then(|| Told {
                    kind,
                    pr: PrRef {
                        host: n.pr.host.clone(),
                        full_name: repo.clone(),
                        number,
                    },
                })
            });
        if let Some(told) = told.filter(|t| !out.contains(t)) {
            out.push(told);
        }
    }
    out
}

/// The alert of an event of the log; `None`: one that never alerts.
fn kind_of(event: crate::follow_log::Kind) -> Option<Kind> {
    use crate::follow_log::Kind as Event;
    match event {
        Event::MainFailed => Some(Kind::MainFailed),
        Event::LeftQueue => Some(Kind::LeftQueue),
        Event::Reverted => Some(Kind::Reverted),
        Event::Released => Some(Kind::Released),
        _ => None,
    }
}

/// The standing says now what an event of `kind` said. `MainFailed`: only
/// where it proves that main was green before and is red since. Old facts
/// never alert.
fn holds_now(kind: Kind, s: &Standing, now_ms: i64) -> bool {
    let off = match &s.track {
        Track::Off(why) => Some(why),
        Track::On | Track::Unknown(_) => None,
    };
    s.old_at(now_ms).is_none()
        && match kind {
            Kind::MainFailed => matches!(off, Some(Off::MainRedSince)),
            Kind::LeftQueue => matches!(off, Some(Off::LeftQueue(_))),
            Kind::Reverted => matches!(off, Some(Off::Reverted(_))),
            // A known release; whether a commit reverted it later may not
            // be known. Reverted since: that is what it says.
            Kind::Released => s.stage == Stage::Released && off.is_none(),
            _ => false,
        }
}

/// The user snoozed the change, and it has not changed since: a PR by
/// `:next`'s rule, an issue while the file has its snooze (`:next` drops
/// one that woke).
fn snoozed(r: &FollowedRow, snoozes: &crate::next::snooze::Snoozes) -> bool {
    match &r.what {
        What::Pr(_, Some(pr)) => {
            let off = (r.standing.as_ref()).and_then(crate::next::off_code);
            crate::next::snooze::holds_change(snoozes, pr, off)
        }
        What::Pr(id, None) => snoozes.contains_key(&id.to_string()),
        What::Issue(id, _) => snoozes.contains_key(&id.to_string()),
    }
}

/// One read's alerts: the branches that turned red, and what the log told.
/// Of a branch that a change turned red, only the change (NEX-438).
pub fn join(red: Vec<(Kind, String)>, told: Vec<Told>) -> Vec<(Kind, String)> {
    let named = |repo: &str| {
        (told.iter()).any(|t| t.kind == Kind::MainFailed && t.pr.full_name.as_str() == repo)
    };
    (red.into_iter().filter(|(_, repo)| !named(repo)))
        .chain(told.iter().map(|t| (t.kind, t.pr.to_string())))
        .collect()
}

/// What the last complete reads showed, per account: PRs by reason and
/// stable ID. `None`: no read yet, so the next one is the baseline.
#[derive(Debug, Default)]
pub struct Seen {
    prs: Option<BTreeSet<(Kind, String)>>,
    /// The PRs the scope in use holds out by a label alone (`held_out`)
    /// that were not seen before it did: each alerts when it comes in.
    held: BTreeSet<(Kind, String)>,
    red: Option<BTreeMap<String, RedState>>,
}

/// What the last reads said of one default branch.
#[derive(Debug, Default)]
struct RedState {
    red: bool,
    /// The commit it was last red on.
    on: Option<String>,
}

impl Seen {
    /// The PRs new since the last read. `complete`: the kinds whose
    /// search this read got whole. For those, this read becomes the last;
    /// for the others it only adds to it, so a PR an incomplete read left
    /// out does not alert again when it is back (NEX-134). A search that
    /// is never complete (SSO hides some PRs) still alerts on new ones.
    ///
    /// `out`: the PRs the scope holds out by a label (`held_out`). One not
    /// seen before stays unseen, also in the first read, so it is new in
    /// the read in which it comes in. One seen before stays seen: it
    /// alerts once, however often its labels change.
    pub fn new_prs(
        &mut self,
        now: Prs,
        out: &BTreeSet<String>,
        complete: &[Kind],
    ) -> Vec<(Kind, String)> {
        let first = self.prs.is_none();
        let before = self.prs.get_or_insert_default();
        let mut new = Vec::new();
        let mut seen = Vec::new();
        self.held.retain(|(k, _)| !complete.contains(k));
        for (key, pr_ref) in now {
            let known = before.contains(&key);
            if !known && out.contains(&key.1) {
                self.held.insert(key);
                continue;
            }
            self.held.remove(&key);
            if !known && !first {
                new.push((key.0, pr_ref));
            }
            seen.push(key);
        }
        before.retain(|(k, _)| !complete.contains(k));
        before.extend(seen);
        new
    }

    /// The scope changed or went off: what it held out counts as seen now,
    /// so a PR the new scope shows does not alert for that (NEX-320).
    pub fn scope_changed(&mut self) {
        if let Some(before) = &mut self.prs {
            before.append(&mut self.held);
        }
    }

    /// The repos whose default branch went from green to red. A repo this
    /// read does not settle keeps its last state.
    ///
    /// `now`: the commit that says each branch, and whether it is red. A
    /// branch that is red again on the same commit (its CI ran again, and
    /// an older commit's green stood for the branch meanwhile) is no new
    /// red (#662). That commit's own green is: a re-run passed, and then
    /// failed.
    pub fn new_red(&mut self, now: crate::ci::MainStates) -> Vec<(Kind, String)> {
        let first = self.red.is_none();
        let before = self.red.get_or_insert_default();
        let mut new = Vec::new();
        for (repo, (oid, red)) in now {
            let known = before.contains_key(&repo);
            let was = before.entry(repo.clone()).or_default();
            let same = was.on.as_deref() == Some(oid.as_str());
            if !red {
                was.red = false;
                was.on.take_if(|_| same);
                continue;
            }
            if !first && known && !was.red && !same {
                new.push((Kind::MainRed, repo));
            }
            *was = RedState {
                red: true,
                on: Some(oid),
            };
        }
        new
    }
}

/// How the terminal is told: OSC 9 shows a desktop notification in the
/// terminals that read it; elsewhere BEL rings or marks the tab. tmux
/// drops OSC 9 unless `allow-passthrough on`, but passes BEL on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Osc9,
    Bel,
}

impl Method {
    /// From the environment, as Codex chooses (`env` reads a variable).
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Method {
        let set = |k: &str| env(k).is_some_and(|v| !v.is_empty());
        if set("TMUX") {
            return Method::Bel;
        }
        let program = env("TERM_PROGRAM").unwrap_or_default();
        let kitty = set("KITTY_WINDOW_ID") || env("TERM").is_some_and(|t| t == "xterm-kitty");
        if kitty || matches!(program.as_str(), "ghostty" | "iTerm.app" | "WezTerm") {
            Method::Osc9
        } else {
            Method::Bel
        }
    }

    /// What goes to the terminal for `text` (from `text`: plain ASCII).
    pub fn bytes(self, text: &str) -> String {
        match self {
            Method::Osc9 => format!("\x1b]9;{text}\x07"),
            Method::Bel => "\x07".into(),
        }
    }
}

/// One alert for a read: the first item and how many more. `None`: none.
pub fn text(items: &[(Kind, String)]) -> Option<String> {
    let mut items = items.to_vec();
    items.sort();
    let (kind, name) = items.first()?;
    let more = match items.len() - 1 {
        0 => String::new(),
        n => format!(", and {n} more"),
    };
    let text = format!("{BRAND}: {}{more}", kind.say(&crate::text::clean(name)));
    // Plain ASCII only: the terminal gets it inside an escape sequence.
    Some(
        text.chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '?'
                }
            })
            .take(200)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kim's PR o/r1#7 with these labels, waiting for my review.
    fn waiting(labels: &[&str], whole: bool) -> crate::next::NextRow {
        let mut pr = crate::overlap::tests::summary(1, 7, 1);
        pr.author_login = Some("kim".into());
        let label = |name: &&str| crate::cache::Label {
            name: (*name).into(),
            color: "ededed".into(),
        };
        pr.labels = labels.iter().map(label).collect();
        pr.labels_whole = whole;
        crate::next::NextRow {
            pr,
            reasons: vec![crate::next::Reason::ReviewRequested],
            facts_at_ms: None,
            not_seen_since_ms: None,
            gates: vec![],
            looked: None,
            stale: false,
            reply_mark: None,
            ask_mark: None,
            unsent_mark: None,
            off_mark: None,
            move_since_ms: None,
            standing: None,
            approvals: Default::default(),
        }
    }

    /// A read of `:next` with these rows.
    fn queue(rows: Vec<crate::next::NextRow>) -> crate::next::Shown {
        let mut shown = crate::next::Shown::default();
        shown.queue.rows = rows;
        shown
    }

    /// NEX-320, part 4 (review of #990): a PR that only a label keeps out
    /// alerts when it comes in, once. A new scope, or none, alerts nothing
    /// for what the old one held out.
    #[test]
    fn a_pr_that_a_label_held_out_alerts_when_it_comes_in() {
        use crate::scope::Scope;
        let scope = |line: &str| Scope::parse(None, line).unwrap();
        // One read, as the session judges it.
        let read = |seen: &mut Seen,
                    shown: &crate::next::Shown,
                    scope: Option<&Scope>,
                    complete: &[Kind]| {
            let out = scope.map(|s| held_out(shown, s)).unwrap_or_default();
            let new = seen.new_prs(of_queue(shown, &Kind::ALL), &out, complete);
            match scope {
                Some(s) => held(new, s, Some(shown)),
                None => new,
            }
        };
        let all = Kind::ALL;
        let with = |labels: &[&str]| queue(vec![waiting(labels, true)]);
        let one = [(Kind::ReviewRequested, "o/r1#7".to_owned())];
        let quiet = scope("-label:wip");
        // Asked with `wip`, then `wip` goes: once, also when it comes back.
        let mut seen = Seen::default();
        let mut next = |labels: &[&str]| read(&mut seen, &with(labels), Some(&quiet), &all);
        assert!(next(&["wip"]).is_empty(), "in the baseline");
        assert!(next(&["wip"]).is_empty());
        assert_eq!(next(&["ui"]), one, "it came in");
        assert!(next(&["ui"]).is_empty());
        assert!(next(&["wip"]).is_empty());
        assert!(next(&["ui"]).is_empty(), "known: it alerted before");
        // The same for one asked after the baseline.
        let mut seen = Seen::default();
        assert!(read(&mut seen, &queue(vec![]), Some(&quiet), &all).is_empty());
        assert!(read(&mut seen, &with(&["wip"]), Some(&quiet), &all).is_empty());
        assert_eq!(read(&mut seen, &with(&[]), Some(&quiet), &all), one);
        // A list not read whole: a show does not claim the PR and holds it
        // out; a hide does not hide it, so it alerts at once.
        let cut = |labels: &[&str]| queue(vec![waiting(labels, false)]);
        let bugs = scope("label:bug");
        let mut seen = Seen::default();
        assert!(read(&mut seen, &cut(&["ui"]), Some(&bugs), &all).is_empty());
        assert_eq!(
            read(&mut seen, &with(&["ui", "bug"]), Some(&bugs), &all),
            one
        );
        let mut seen = Seen::default();
        assert!(read(&mut seen, &queue(vec![]), Some(&quiet), &all).is_empty());
        assert_eq!(read(&mut seen, &cut(&["ui"]), Some(&quiet), &all), one);
        // The scope goes off, or another shows the PR: no news, also when
        // the read before the change left the PR out.
        let wip = scope("label:wip");
        for (after, whole) in [(None, true), (Some(&wip), true), (None, false)] {
            let mut seen = Seen::default();
            assert!(read(&mut seen, &with(&["wip"]), Some(&quiet), &all).is_empty());
            if !whole {
                assert!(read(&mut seen, &queue(vec![]), Some(&quiet), &[]).is_empty());
            }
            seen.scope_changed();
            assert!(read(&mut seen, &with(&["wip"]), after, &all).is_empty());
        }
        // Controls: with nothing held out, the label that goes says
        // nothing; with no mark at the change, the PR is news.
        let asks = |labels: &[&str]| of_queue(&with(labels), &Kind::ALL);
        let mut seen = Seen::default();
        seen.new_prs(asks(&["wip"]), &BTreeSet::new(), &all);
        let new = seen.new_prs(asks(&[]), &BTreeSet::new(), &all);
        assert!(new.is_empty(), "held out is what makes it alert");
        let mut seen = Seen::default();
        assert!(read(&mut seen, &with(&["wip"]), Some(&quiet), &all).is_empty());
        let burst = read(&mut seen, &with(&["wip"]), None, &all);
        assert_eq!(burst, one, "the mark is what keeps it quiet");
        // Its author keeps it out too: seen, as before labels.
        let both = scope("-@kim -label:wip");
        let mut seen = Seen::default();
        assert!(read(&mut seen, &with(&["wip"]), Some(&both), &all).is_empty());
        assert!(read(&mut seen, &with(&["wip"]), None, &all).is_empty());
        // Snoozed while it was held out: it never alerts.
        let mut seen = Seen::default();
        assert!(read(&mut seen, &with(&["wip"]), Some(&quiet), &all).is_empty());
        let mut asleep = queue(vec![]);
        asleep.snoozed.push(waiting(&[], true));
        assert!(read(&mut seen, &asleep, Some(&quiet), &all).is_empty());
    }

    /// NEX-321: the scope judges an alert by its repo. NEX-320: a PR
    /// alerts only when its author and its labels are in the scope too; a
    /// red branch alerts whatever the people and the labels are.
    #[test]
    fn a_people_term_hides_a_pr_and_never_a_red_main() {
        let shown = queue(vec![waiting(&["wip"], true)]);
        let items = || {
            vec![
                (Kind::ReviewRequested, "o/r1#7".to_owned()),
                (Kind::MainRed, "o/r1".to_owned()),
            ]
        };
        let held = |line: &str| {
            let scope = crate::scope::Scope::parse(None, line).unwrap();
            let kinds = held(items(), &scope, Some(&shown));
            kinds.into_iter().map(|(k, _)| k).collect::<Vec<_>>()
        };
        assert_eq!(held("@kim"), [Kind::ReviewRequested, Kind::MainRed]);
        assert_eq!(held("-@kim"), [Kind::MainRed]);
        assert_eq!(held("@lena"), [Kind::MainRed]);
        // NEX-320, part 4: its labels too.
        assert_eq!(held("label:wip"), [Kind::ReviewRequested, Kind::MainRed]);
        assert_eq!(held("-label:wip"), [Kind::MainRed]);
        assert!(held("acme").is_empty(), "a repo term hides both");
        // On GitHub Enterprise Server the ref starts with the host.
        let mut ghe = shown.clone();
        ghe.queue.rows[0].pr.pr_ref.host = gic_proto::Host::parse("ghe.example.com").unwrap();
        let name = ghe.queue.rows[0].pr.pr_ref.to_string();
        assert_eq!(name, "ghe.example.com/o/r1#7");
        for (line, n) in [("o/r1", 1), ("-o/r1", 0)] {
            let scope = crate::scope::Scope::parse(None, line).unwrap();
            let items = vec![(Kind::ReviewRequested, name.clone())];
            assert_eq!(super::held(items, &scope, Some(&ghe)).len(), n, "{line}");
        }
    }

    use crate::follow_log::{Kind as Event, News};
    use crate::followed::tests::{MIN, NOW, off, view};
    use crate::next::snooze::Snoozes;

    /// The news that the PR of `row` is about, of `kind`.
    fn news(row: &FollowedRow, kind: Event) -> News {
        let What::Pr(id, _) = &row.what else {
            unreachable!()
        };
        News {
            change: row.key(),
            pr: id.clone(),
            kind,
        }
    }

    fn told(row: &FollowedRow, kind: Event, snoozes: &Snoozes, scope: &str) -> Vec<String> {
        let scope = (!scope.is_empty()).then(|| crate::scope::Scope::parse(None, scope).unwrap());
        let items = of_log(
            &[news(row, kind)],
            &view(vec![row.clone()]),
            snoozes,
            scope.as_ref(),
            &Kind::ALL,
            NOW,
        );
        items
            .iter()
            .map(|t| t.kind.say(&t.pr.to_string()))
            .collect()
    }

    /// NEX-438: each event of the log that alerts, in gic's words with
    /// the ref alone, while the standing says the same now.
    #[test]
    fn what_i_follow_alerts_by_where_it_stands_now() {
        let none = Snoozes::new();
        let released = |track| {
            let mut r = off(7, Off::MainFailing);
            let s = r.standing.as_mut().unwrap();
            (s.stage, s.track, s.release) = (Stage::Released, track, Some("v1".into()));
            r
        };
        let not_known = || Track::Unknown(crate::standing::Unknown::RevertNotKnown);
        let reverted = || Track::Off(Off::Reverted(None));
        for (row, event, says) in [
            (
                off(7, Off::MainRedSince),
                Event::MainFailed,
                "o/r1#7: CI on main fails since it landed",
            ),
            (
                off(7, Off::LeftQueue(None)),
                Event::LeftQueue,
                "o/r1#7: left the merge queue",
            ),
            (
                off(7, Off::Reverted(Some(9))),
                Event::Reverted,
                "o/r1#7: reverted",
            ),
            (released(Track::On), Event::Released, "o/r1#7: released"),
            // The release is known; a later revert is not.
            (released(not_known()), Event::Released, "o/r1#7: released"),
            (released(reverted()), Event::Reverted, "o/r1#7: reverted"),
        ] {
            assert_eq!(told(&row, event, &none, ""), [says]);
        }
        let mut unknown = off(7, Off::MainRedSince);
        unknown.standing.as_mut().unwrap().track = not_known();
        let mut nothing = off(7, Off::MainRedSince);
        nothing.standing = None;
        for (row, event, why) in [
            (
                off(7, Off::MainFailing),
                Event::MainFailed,
                "main before it is not known, or was red",
            ),
            (
                off(7, Off::Reverted(None)),
                Event::MainFailed,
                "since reverted",
            ),
            (
                off(7, Off::Conflict),
                Event::LeftQueue,
                "queued again, since",
            ),
            (released(reverted()), Event::Released, "since reverted"),
            (
                off(7, Off::MainRedSince),
                Event::Merged,
                "no alert of its own",
            ),
            (unknown, Event::MainFailed, "not known"),
            (nothing, Event::MainFailed, "not read"),
        ] {
            assert!(told(&row, event, &none, "").is_empty(), "{why}");
        }
    }

    /// NEX-438: a muted or snoozed change, one no longer followed, one
    /// outside the scope (its repo, its author) and old facts never
    /// alert; a snooze that its new state broke does not hold it. Nor
    /// does a kind that the config leaves out.
    #[test]
    fn a_change_the_user_does_not_want_never_alerts() {
        let red = || off(7, Off::MainRedSince);
        let none = Snoozes::new();
        let says = |row: &FollowedRow, snoozes: &Snoozes, scope: &str| {
            told(row, Event::MainFailed, snoozes, scope).len()
        };
        assert_eq!(says(&red(), &none, "@kim"), 1, "in the scope");
        assert_eq!(says(&red(), &none, "-@kim"), 0);
        assert_eq!(says(&red(), &none, "acme"), 0);
        let mut muted = red();
        muted.follow = crate::standing::Follow::Muted;
        assert_eq!(says(&muted, &none, ""), 0);
        let mut old = red();
        old.standing.as_mut().unwrap().old_after_ms = Some(NOW - MIN);
        assert_eq!(says(&old, &none, ""), 0, "old facts");
        // Snoozed as it is off track now, and for another reason.
        let row = red();
        let What::Pr(id, Some(pr)) = &row.what else {
            unreachable!()
        };
        let at = |off: &str| {
            let at = format!("{}|off={off}", crate::next::fingerprint(pr));
            Snoozes::from([(id.to_string(), at)])
        };
        assert_eq!(says(&row, &at("main_red_since"), ""), 0);
        assert_eq!(says(&row, &at("-"), ""), 1, "it changed since");
        let event = [news(&row, Event::MainFailed)];
        let of = |v: &FollowedView, on: &[Kind]| of_log(&event, v, &none, None, on, NOW).len();
        assert_eq!(of(&view(vec![red()]), &[Kind::MainFailed]), 1);
        assert_eq!(of(&view(vec![red()]), &[Kind::MainRed, Kind::Released]), 0);
        assert_eq!(of(&view(vec![]), &Kind::ALL), 0, "unfollowed");
    }

    /// NEX-438: a branch that a followed change turned red alerts once,
    /// as the change. Another branch keeps its own.
    #[test]
    fn a_red_branch_and_its_change_are_one_alert() {
        let row = off(7, Off::MainRedSince);
        let told = of_log(
            // The same PR by two changes (itself, and an issue it fixes).
            &[news(&row, Event::MainFailed), news(&row, Event::MainFailed)],
            &view(vec![row]),
            &Snoozes::new(),
            None,
            &Kind::ALL,
            NOW,
        );
        assert_eq!(told.len(), 1);
        let red = |repo: &str| (Kind::MainRed, repo.to_owned());
        let items = join(vec![red("o/r1")], told.clone());
        assert_eq!(
            text(&items).unwrap(),
            "Git Console: o/r1#7: CI on main fails since it landed"
        );
        let items = join(vec![red("o/r1"), red("o/r2")], told);
        assert_eq!(
            text(&items).unwrap(),
            "Git Console: o/r1#7: CI on main fails since it landed, and 1 more"
        );
        assert_eq!(join(vec![red("o/r1")], vec![]), [red("o/r1")]);
    }

    /// A read whose stable IDs are the refs.
    fn set(items: &[(Kind, &str)]) -> Prs {
        items
            .iter()
            .map(|(k, s)| ((*k, (*s).to_owned()), (*s).to_owned()))
            .collect()
    }

    /// The first read is the baseline; later reads alert on what is new.
    #[test]
    fn only_new_prs_alert_after_the_first_read() {
        let mut seen = Seen::default();
        let all = Kind::ALL;
        let a = (Kind::ReviewRequested, "o/r#1");
        let b = (Kind::CiFailedOnMine, "o/r#2");
        assert!(
            seen.new_prs(set(&[a]), &BTreeSet::new(), &all).is_empty(),
            "the baseline"
        );
        assert!(
            seen.new_prs(set(&[a]), &BTreeSet::new(), &all).is_empty(),
            "no change"
        );
        assert_eq!(
            seen.new_prs(set(&[a, b]), &BTreeSet::new(), &all),
            [(b.0, b.1.to_owned())]
        );
        assert!(
            seen.new_prs(set(&[b]), &BTreeSet::new(), &all).is_empty(),
            "one gone"
        );
        // Back again after a complete read without it: a new request.
        assert_eq!(
            seen.new_prs(set(&[a, b]), &BTreeSet::new(), &all),
            [(a.0, a.1.to_owned())]
        );
    }

    /// NEX-134: an incomplete read alerts on what is new, and forgets
    /// nothing: a PR it left out does not alert when it is back.
    #[test]
    fn an_incomplete_read_adds_and_never_forgets() {
        let mut seen = Seen::default();
        let a = (Kind::ReviewRequested, "o/r#1");
        let b = (Kind::ReviewRequested, "o/r#2");
        let none: [Kind; 0] = [];
        assert!(
            seen.new_prs(set(&[a]), &BTreeSet::new(), &none).is_empty(),
            "the baseline"
        );
        assert!(
            seen.new_prs(set(&[]), &BTreeSet::new(), &none).is_empty(),
            "a left out"
        );
        assert_eq!(
            seen.new_prs(set(&[b]), &BTreeSet::new(), &none),
            [(b.0, b.1.to_owned())]
        );
        assert!(
            seen.new_prs(set(&[a, b]), &BTreeSet::new(), &none)
                .is_empty(),
            "a is back: not new"
        );
    }

    /// Reviews of #707: red, running, red again on the same commit is one
    /// alert, whatever an older commit's green said meanwhile. A re-run
    /// that passed and then failed is a new red, and so is another commit.
    /// The baseline's red counts too.
    #[test]
    fn red_again_on_the_same_commit_alerts_once() {
        let now = |oid: &str, red: bool| -> crate::ci::MainStates {
            [("o/a".to_owned(), (oid.to_owned(), red))].into()
        };
        let one = [(Kind::MainRed, "o/a".to_owned())];
        let mut seen = Seen::default();
        assert!(seen.new_red(now("a", false)).is_empty(), "the baseline");
        assert_eq!(seen.new_red(now("b", true)), one);
        assert!(seen.new_red(now("a", false)).is_empty(), "b runs again");
        assert!(seen.new_red(now("b", true)).is_empty(), "the same commit");
        assert!(seen.new_red(now("b", false)).is_empty(), "a re-run passed");
        assert_eq!(seen.new_red(now("b", true)), one, "and then failed");
        assert!(seen.new_red(now("a", false)).is_empty());
        assert_eq!(seen.new_red(now("c", true)), one, "another commit");
        let mut seen = Seen::default();
        assert!(seen.new_red(now("b", true)).is_empty(), "the baseline");
        assert!(seen.new_red(now("a", false)).is_empty());
        assert!(seen.new_red(now("b", true)).is_empty(), "the same commit");
    }

    /// Green to red alerts; red to red, unknown to red, or a repo the read
    /// does not settle, do not.
    #[test]
    fn only_green_to_red_alerts() {
        let mut seen = Seen::default();
        // A repo is red on one commit and green on another.
        let red = |pairs: &[(&str, bool)]| -> crate::ci::MainStates {
            let on = |r: &str, v: bool| (format!("{r}@{v}"), v);
            pairs
                .iter()
                .map(|(r, v)| ((*r).to_owned(), on(r, *v)))
                .collect()
        };
        assert!(
            seen.new_red(red(&[("o/a", false), ("o/b", true)]))
                .is_empty()
        );
        assert_eq!(
            seen.new_red(red(&[("o/a", true), ("o/b", true), ("o/c", true)])),
            [(Kind::MainRed, "o/a".to_owned())]
        );
        assert!(seen.new_red(red(&[])).is_empty(), "nothing settled");
        assert!(seen.new_red(red(&[("o/a", true)])).is_empty(), "still red");
    }

    #[test]
    fn the_method_follows_the_terminal() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            Method::from_env(env(&[("TERM_PROGRAM", "ghostty")])),
            Method::Osc9
        );
        assert_eq!(
            Method::from_env(env(&[("TERM", "xterm-kitty")])),
            Method::Osc9
        );
        assert_eq!(
            Method::from_env(env(&[("TERM_PROGRAM", "Apple_Terminal")])),
            Method::Bel
        );
        assert_eq!(
            Method::from_env(env(&[
                ("TERM_PROGRAM", "iTerm.app"),
                ("TMUX", "/tmp/x,1,0")
            ])),
            Method::Bel,
            "tmux drops OSC 9"
        );
        assert_eq!(
            Method::Osc9.bytes("Git Console: x"),
            "\x1b]9;Git Console: x\x07"
        );
        assert_eq!(Method::Bel.bytes("Git Console: x"), "\x07");
    }

    #[test]
    fn the_text_names_the_first_and_counts_the_rest() {
        assert_eq!(text(&[]), None);
        let one = [(Kind::CiFailedOnMine, "cli/cli#7".to_owned())];
        assert_eq!(text(&one).unwrap(), "Git Console: CI failed on cli/cli#7");
        let three = [
            (Kind::MainRed, "cli/cli".to_owned()),
            (Kind::ReviewRequested, "o/r#\u{7}1".to_owned()),
            (Kind::CiFailedOnMine, "o/r#2".to_owned()),
        ];
        let t = text(&three).unwrap();
        assert!(
            t.starts_with("Git Console: review requested on o/r#"),
            "{t}"
        );
        assert!(t.ends_with(", and 2 more"), "{t}");
        assert!(t.bytes().all(|b| (0x20..0x7f).contains(&b)), "{t:?}");
    }
}
