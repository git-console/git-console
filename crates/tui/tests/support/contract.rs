//! The contract of every view with rows (NEX-441, doc 73 section 2): one
//! table of views, one list of checks, and the breaks known today. A
//! break that is not in `KNOWN` fails the test; a listed break that
//! passes fails it too, so the list can only shrink.
//!
//! Each view gets the same items: item `n` shows `item0NN` in its row.
//! The checks read the rows and the cursor from the drawn cells alone.

use super::*;
use std::sync::Arc;

/// The items a check starts from: more than three screens at 80x24.
const ITEMS: std::ops::Range<u64> = 0..60;

/// Where most checks put the cursor: rows above it and below it are
/// hidden.
const MIDDLE: u64 = 30;

fn items() -> Vec<u64> {
    ITEMS.collect()
}

fn token(n: u64) -> String {
    format!("item{n:03}")
}

/// A view with rows, and how to feed it.
struct View {
    name: &'static str,
    /// The view on top, before its first answer.
    open: fn() -> Harness,
    /// Its answer: these items, in this order, newest first.
    fill: fn(&mut Harness, &[u64]),
    /// `/` with this text, over items `fill` gave; `None`: no `/`.
    narrow: Option<fn(&mut Harness, &str, &[u64])>,
    /// The key of a tab of the same view that keeps only every sixth
    /// item, from 5 on.
    sixth: Option<char>,
    /// Another tab and the way back.
    tabs: Option<Tabs>,
    /// Enter on the middle item opens a view; the answer it needs.
    opens: Option<fn(&mut Harness)>,
    /// What names the middle item in the command Enter sends.
    names: &'static str,
    /// What the view says with no item.
    empty: &'static str,
    /// Its rows name PRs: rule 8.
    prs: bool,
    /// `/` is the view's own filter line: rule 9.
    slash: bool,
    /// Rows that are no item come after the last one: the cursor goes
    /// there when the last item is gone.
    tail: bool,
    /// Blank lines below that hide no row: a row taller than the rest
    /// of the screen, or the blank line between two sections.
    slack: usize,
}

struct Tabs {
    away: KeyCode,
    /// The other tab's answer, when the view asks for one.
    there: fn(&mut Harness),
    back: KeyCode,
}

const VIEWS: &[View] = &[
    View {
        name: "list",
        open: list,
        fill: fill_list,
        narrow: Some(slash),
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('2'),
            there: |h| {
                let prs = (700..760).enumerate().map(|(at, n)| summary(n, at));
                h.app.update(&Update::Section(mine_view(prs.collect())));
            },
            back: KeyCode::Char('1'),
        }),
        opens: Some(nothing),
        names: "1030",
        empty: "No PR in",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "issues",
        open: issues,
        fill: fill_issues,
        narrow: Some(slash),
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('2'),
            there: |h| issue_tab(h, 1, &(700..760).collect::<Vec<_>>()),
            back: KeyCode::Char('1'),
        }),
        opens: Some(nothing),
        names: "1030",
        empty: "No issue in",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "triage",
        open: triage,
        fill: fill_triage,
        narrow: None,
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('1'),
            there: |h| issue_tab(h, 0, &(700..760).collect::<Vec<_>>()),
            back: KeyCode::Char('4'),
        }),
        opens: Some(nothing),
        names: "1030",
        empty: "Nothing waits on you",
        prs: true,
        slash: false,
        tail: false,
        slack: 0,
    },
    View {
        name: "next",
        open: next,
        fill: fill_next,
        narrow: Some(slash),
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('2'),
            there: nothing,
            back: KeyCode::Char('1'),
        }),
        opens: Some(nothing),
        names: "1030",
        empty: "Nothing waits on you",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "following",
        open: following,
        fill: fill_following,
        narrow: None,
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('1'),
            there: nothing,
            back: KeyCode::Char('3'),
        }),
        opens: Some(nothing),
        names: "1030",
        empty: "Nothing is followed",
        prs: true,
        slash: false,
        tail: false,
        slack: 0,
    },
    View {
        name: "landed",
        open: landed,
        fill: fill_landed,
        narrow: Some(slash),
        sixth: Some('2'),
        tabs: Some(Tabs {
            away: KeyCode::Char('2'),
            there: nothing,
            back: KeyCode::Char('1'),
        }),
        opens: Some(found),
        names: "1030",
        empty: "Nothing landed in this window",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "health",
        open: health,
        fill: fill_landed,
        narrow: None,
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('1'),
            there: nothing,
            back: KeyCode::Char('7'),
        }),
        // Enter lists the check's landings on the All tab.
        opens: None,
        names: "1030",
        empty: "Nothing landed in this window",
        prs: false,
        slash: false,
        tail: false,
        slack: 0,
    },
    View {
        name: "activity",
        open: activity,
        fill: fill_activity,
        narrow: Some(slash),
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('2'),
            there: nothing,
            back: KeyCode::Char('1'),
        }),
        opens: Some(found),
        names: "1030",
        empty: "Nothing happened in this window",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "by PR",
        open: by_pr,
        fill: fill_activity,
        narrow: Some(slash),
        sixth: None,
        tabs: Some(Tabs {
            away: KeyCode::Char('1'),
            there: nothing,
            back: KeyCode::Char('2'),
        }),
        opens: Some(found),
        names: "1030",
        empty: "Nothing happened in this window",
        prs: true,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "search",
        open: search,
        fill: fill_search,
        narrow: Some(|h, text, ids| {
            // The query is `item`: the rest of the text makes it longer.
            h.press(KeyCode::Char('/'));
            for c in text.trim_start_matches("item").chars() {
                h.press(KeyCode::Char(c));
            }
            let ids: Vec<u64> = ids
                .iter()
                .copied()
                .filter(|n| token(*n).contains(text))
                .collect();
            fill_search(h, &ids);
        }),
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "1030",
        empty: "No cached PR or landed commit matches",
        prs: true,
        slash: false,
        tail: false,
        slack: 1,
    },
    View {
        name: "ci board",
        open: ci_board,
        fill: fill_ci_board,
        narrow: Some(slash),
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "1030",
        empty: "none failing, running or waiting",
        prs: true,
        slash: true,
        tail: false,
        slack: 1,
    },
    View {
        name: "overlap",
        open: overlap,
        fill: fill_overlap,
        narrow: Some(slash),
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "1030",
        empty: "No two open PRs on one base change the same file",
        prs: true,
        slash: true,
        tail: false,
        slack: 1,
    },
    View {
        name: "path",
        open: path,
        fill: fill_path,
        narrow: Some(slash),
        sixth: None,
        tabs: None,
        opens: Some(found),
        names: "1030",
        empty: "no merged PR touched it in the window",
        prs: true,
        slash: true,
        tail: true,
        slack: 1,
    },
    View {
        name: "compare",
        open: compare,
        fill: fill_compare,
        narrow: None,
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "item030",
        empty: "No file differs between",
        prs: false,
        slash: false,
        tail: false,
        slack: 0,
    },
    View {
        name: "checks",
        open: checks,
        fill: fill_checks,
        narrow: Some(slash),
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "130",
        empty: "No checks to list",
        prs: false,
        slash: true,
        tail: false,
        slack: 0,
    },
    View {
        name: "runs",
        open: runs,
        fill: fill_runs,
        narrow: None,
        sixth: None,
        tabs: None,
        opens: Some(|h| {
            let run_id = commands_of(h)
                .into_iter()
                .find_map(|c| match c {
                    Command::RunJobs { run_id, .. } => Some(run_id),
                    _ => None,
                })
                .expect("Enter asks for the run's jobs");
            h.app.update(&Update::RunJobs {
                repo: "org/web-app".into(),
                run_id,
                attempt: 1,
                list: gic_core::rerun::JobList::Final,
                jobs: Arc::new(vec![gic_core::rerun::JobInfo {
                    id: 1,
                    name: "job".into(),
                    status: "completed".into(),
                    conclusion: Some("failure".into()),
                    started_at_ms: Some(NOW - HOUR),
                    completed_at_ms: Some(NOW - HOUR + MIN),
                }]),
            });
        }),
        names: "130",
        empty: "No workflow ran on this commit",
        prs: false,
        slash: false,
        tail: false,
        slack: 0,
    },
    // A landing's runs with their failing jobs (NEX-304).
    View {
        name: "run jobs",
        open: runs,
        fill: fill_run_jobs,
        narrow: None,
        sixth: None,
        tabs: None,
        opens: Some(nothing),
        names: "530",
        empty: "No workflow ran on this commit",
        prs: false,
        slash: false,
        tail: true,
        slack: 0,
    },
    View {
        name: "x-ray",
        open: xray,
        fill: fill_xray,
        narrow: Some(slash),
        sixth: None,
        tabs: None,
        // Enter unfolds a commit.
        opens: None,
        names: "1030",
        empty: "0 commits",
        prs: false,
        slash: true,
        tail: true,
        slack: 0,
    },
];

// ---- The views, and the items as each takes them.

fn nothing(_: &mut Harness) {}

/// The list under each view.
fn under() -> Harness {
    let mut h = paned(Harness::new(IconSet::Unicode).with(normal()));
    h.app
        .set_time_zone(jiff::tz::TimeZone::fixed(jiff::tz::offset(2)));
    let _ = commands_of(&mut h);
    h
}

fn pressed(mut h: Harness, keys: &str) -> Harness {
    for c in keys.chars() {
        h.press(KeyCode::Char(c));
    }
    h
}

fn bar(mut h: Harness, command: &str) -> Harness {
    h.press(KeyCode::Char(':'));
    type_text(&mut h, command);
    h.press(KeyCode::Enter);
    h
}

fn slash(h: &mut Harness, text: &str, _: &[u64]) {
    h.press(KeyCode::Char('/'));
    type_text(h, text);
}

/// The number a row asked for.
fn number_of(target: &gic_core::grammar::PrTarget) -> u64 {
    match target {
        gic_core::grammar::PrTarget::Ref { number, .. } => *number,
        other => panic!("not by number: {other:?}"),
    }
}

/// The answer to a PR asked for by its number: that PR.
fn found(h: &mut Harness) {
    let target = commands_of(h)
        .into_iter()
        .find_map(|c| match c {
            Command::Find(t) => Some(t),
            _ => None,
        })
        .expect("Enter finds the PR");
    let n = number_of(&target) - 1000;
    h.app.update(&Update::Found {
        target,
        pr: Box::new(summary(n, 0)),
    });
}

fn summary(n: u64, at: usize) -> PrSummary {
    pr(
        "org/app",
        1000 + n,
        &token(n),
        Some("lena-s"),
        (at as i64 + 1) * MIN,
        Some((Some(CiState::Success), Some(ReviewDecision::ReviewRequired))),
    )
}

fn summaries(ids: &[u64]) -> Vec<PrSummary> {
    ids.iter()
        .enumerate()
        .map(|(at, n)| summary(*n, at))
        .collect()
}

fn list() -> Harness {
    paned(Harness::new(IconSet::Unicode))
}

fn fill_list(h: &mut Harness, ids: &[u64]) {
    h.app.update(&Update::Section(SectionView {
        key: gic_core::session::Section::review_queue().key,
        sync: Some(synced(MIN, None)),
        prs: summaries(ids),
    }));
}

fn issues() -> Harness {
    pressed(under(), "I")
}

fn issue_tab(h: &mut Harness, tab: usize, ids: &[u64]) {
    issue_tab_synced(h, tab, ids, synced(MIN, None));
}

fn issue_tab_synced(h: &mut Harness, tab: usize, ids: &[u64], sync: SyncStatus) {
    let issues = ids
        .iter()
        .enumerate()
        .map(|(at, n)| fixed("app", *n, at))
        .collect();
    h.app.update(&Update::IssueTab {
        key: gic_core::issues::Tab::defaults()[tab].key.clone(),
        view: Arc::new(gic_core::cache::IssueTabView {
            sync: Some(sync),
            issues,
        }),
    });
}

/// An issue with a closing PR: 2000 past its number.
fn fixed(repo: &str, n: u64, at: usize) -> gic_core::cache::StoredIssue {
    let mut i = super::issues_view::issue(repo, 1000 + n, &token(n), (at as i64 + 1) * MIN);
    // Two link it; the row shows the open one.
    let mut closed = super::issues_view::fix(repo, 3000 + n, "lena-s");
    closed.state = PrState::Closed;
    i.record.fixes = Some(gic_core::issues::Fixes {
        total: 2,
        prs: vec![closed, super::issues_view::fix(repo, 2000 + n, "lena-s")],
    });
    i
}

fn fill_issues(h: &mut Harness, ids: &[u64]) {
    issue_tab(h, 0, ids);
}

fn triage() -> Harness {
    pressed(under(), "I4")
}

fn triage_queue(ids: &[u64]) -> gic_core::triage::Queue {
    use gic_core::triage::Lane;
    let mut q = super::triage_view::queue(&[]);
    let row = q
        .lanes
        .iter()
        .find(|(l, _)| *l == Lane::New)
        .expect("a lane of new issues")
        .1[0]
        .clone();
    let rows = ids
        .iter()
        .enumerate()
        .map(|(at, n)| {
            let mut r = row.clone();
            // A repo the queue holds.
            r.issue = fixed("infra", *n, at);
            r.similar.clear();
            r.tags.clear();
            r
        })
        .collect();
    q.lanes = vec![(Lane::New, rows)];
    q.on_reporter.clear();
    q.snoozed.clear();
    q
}

fn fill_triage(h: &mut Harness, ids: &[u64]) {
    h.app
        .update(&Update::TriageQueue(Arc::new(triage_queue(ids))));
}

fn next() -> Harness {
    bar(under(), "next")
}

fn next_shown(ids: &[u64]) -> gic_core::next::Shown {
    use gic_core::next::Reason;
    let mut s = super::next_view::shown();
    let row = s.queue.rows[0].clone();
    let of = |n: u64, at: usize, reason: Reason| {
        let mut r = row.clone();
        r.pr = summary(n, at);
        r.gates.clear();
        r.reasons = vec![reason];
        r
    };
    // Two lanes: new items and the first 20 wait on me.
    s.queue.rows = ids
        .iter()
        .enumerate()
        .map(|(at, n)| {
            let mine = (20..100).contains(n);
            of(
                *n,
                at,
                if mine {
                    Reason::ChangesRequestedOnMine
                } else {
                    Reason::ReviewRequested
                },
            )
        })
        .collect();
    s.queue.unknown = Default::default();
    s.snoozed = (700..760)
        .enumerate()
        .map(|(at, n)| of(n, at, Reason::ReviewRequested))
        .collect();
    s
}

fn fill_next(h: &mut Harness, ids: &[u64]) {
    super::next_view::answered(h, next_shown(ids), false, None);
}

fn following() -> Harness {
    let mut h = under();
    super::following_tab::sent(&mut h, Vec::new(), None);
    pressed(h, "F")
}

fn followed(ids: &[u64]) -> Vec<gic_core::followed::FollowedRow> {
    (ids.iter().enumerate())
        .map(|(at, n)| super::following_tab::in_review(1000 + n, &token(*n), at as i64 * MIN))
        .collect()
}

fn fill_following(h: &mut Harness, ids: &[u64]) {
    super::following_tab::sent(h, followed(ids), Some(NOW - 3 * MIN));
}

fn landed() -> Harness {
    pressed(under(), "L")
}

fn landed_feed(ids: &[u64]) -> gic_core::landed::Feed {
    use gic_core::landed::{Ci, PrLink};
    let mut f = super::landed_view::health_feed();
    let row = f.rows[4].clone();
    f.rows = ids
        .iter()
        .enumerate()
        .map(|(at, n)| {
            let mut r = row.clone();
            r.repo = "org/app".into();
            r.oid = format!("{:040x}", 0xabc_0000 + n);
            r.headline = token(*n);
            r.kind = "pr_merge".into();
            r.pr = PrLink::Pr(1000 + n);
            r.ci = if n % 6 == 5 { Ci::Fail } else { Ci::Pass };
            r.release = if n % 10 == 0 {
                gic_core::landed::Release::NotYet
            } else {
                gic_core::landed::Release::NoReleases
            };
            r.landed_at_ms = NOW - (at as i64 + 1) * MIN;
            r
        })
        .collect();
    f.total = ids.len() as u64;
    f.problem = None;
    (f.failing, f.releases_failing) = (0, 0);
    let facts = f.facts.as_mut().expect("the window's facts");
    let check = facts.health.checks[6].clone();
    facts.health = Arc::new(gic_core::landed::health::Health {
        checks: ids
            .iter()
            .map(|n| {
                let mut c = check.clone();
                c.name = token(*n);
                c
            })
            .collect(),
    });
    f
}

/// Landings with no PR number: Enter and `C` open their runs.
fn fill_no_pr(h: &mut Harness, ids: &[u64]) {
    let mut f = landed_feed(ids);
    for r in &mut f.rows {
        r.pr = gic_core::landed::PrLink::None;
        r.ci = gic_core::landed::Ci::Pass;
    }
    h.app.update(&Update::Landed(Box::new(f)));
}

/// Landings whose CI failed: `C` opens their runs.
fn fill_red(h: &mut Harness, ids: &[u64]) {
    let mut f = landed_feed(ids);
    for r in &mut f.rows {
        r.ci = gic_core::landed::Ci::Fail;
    }
    h.app.update(&Update::Landed(Box::new(f)));
}

fn fill_landed(h: &mut Harness, ids: &[u64]) {
    h.app.update(&Update::Landed(Box::new(landed_feed(ids))));
}

fn health() -> Harness {
    let mut h = landed();
    fill_landed(&mut h, &items());
    pressed(h, "7")
}

fn activity() -> Harness {
    pressed(under(), "A")
}

fn activity_feed(ids: &[u64]) -> gic_core::events::Feed {
    let mut f = super::activity_view::feed();
    let row = f.rows[1].clone();
    f.rows = ids
        .iter()
        .enumerate()
        .map(|(at, n)| {
            let mut r = row.clone();
            r.event.key = format!("activity:{n}");
            r.event.git_ref = format!("refs/heads/{}", token(*n));
            r.event.kind = "push".into();
            r.event.occurred_at_ms = NOW - (at as i64 + 1) * MIN;
            r.repo = "org/app".into();
            r.seq = 1000 - at as i64;
            r.pr = Some(1000 + n);
            r.pr_title = Some(token(*n));
            r.pr_branch = true;
            r.commits = None;
            r.new = false;
            r
        })
        .collect();
    f.total = ids.len() as u64;
    f.failing = 0;
    f.hidden = 0;
    f.new_count = 0;
    f
}

fn fill_activity(h: &mut Harness, ids: &[u64]) {
    h.app
        .update(&Update::Activity(Box::new(activity_feed(ids))));
}

fn by_pr() -> Harness {
    let mut h = activity();
    fill_activity(&mut h, &items());
    pressed(h, "2")
}

fn search() -> Harness {
    bar(under(), "search item")
}

fn fill_search(h: &mut Harness, ids: &[u64]) {
    // The newest query's number: the answer a view takes.
    let asked = super::search_view::searches(h);
    let seq = asked.last().map_or(SEQ.get(), |(seq, _)| *seq);
    SEQ.set(seq);
    let f = super::search_view::found();
    let hit = f.hits[2].clone();
    let hits = summaries(ids)
        .into_iter()
        .map(|pr| gic_core::search::Hit { pr, ..hit.clone() })
        .collect();
    super::search_view::answered(
        h,
        seq,
        gic_core::search::Found {
            hits,
            total: ids.len(),
            commits: Vec::new(),
            commits_total: 0,
            ..f
        },
    );
}

thread_local! {
    /// The newest query a check answered.
    static SEQ: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

fn ci_board() -> Harness {
    bar(under(), "ci")
}

fn board(ids: &[u64]) -> gic_core::ci::CiBoard {
    gic_core::ci::CiBoard {
        mine: summaries(ids)
            .into_iter()
            .map(|pr| gic_core::ci::BoardRow {
                pr,
                ci: CiState::Failure,
                detail: None,
            })
            .collect(),
        mine_total: ids.len(),
        mine_sync: Some(synced(MIN, None)),
        landed_synced_at_ms: Some(NOW - MIN),
        ..Default::default()
    }
}

fn fill_ci_board(h: &mut Harness, ids: &[u64]) {
    h.app.update(&Update::CiBoard(Arc::new(board(ids))));
}

fn overlap() -> Harness {
    pressed(under(), "O")
}

fn overlap_map(ids: &[u64]) -> gic_core::overlap::Map {
    let mut m = super::change_areas::map();
    let (group, member) = (m.groups[1].clone(), m.groups[1].prs[0].clone());
    m.groups = summaries(ids)
        .chunks(3)
        .map(|prs| gic_core::overlap::Group {
            prs: prs
                .iter()
                .map(|pr| gic_core::overlap::Member {
                    pr: pr.clone(),
                    ..member.clone()
                })
                .collect(),
            ..group.clone()
        })
        .collect();
    m.not_known.clear();
    m.problems.clear();
    m
}

fn fill_overlap(h: &mut Harness, ids: &[u64]) {
    h.app.update(&Update::Overlap(Arc::new(overlap_map(ids))));
}

fn path() -> Harness {
    use super::xray_path_view::PATH;
    bar(under(), &format!("xray path org/api-gateway {PATH}"))
}

fn fill_path(h: &mut Harness, ids: &[u64]) {
    use super::xray_path_view::{PATH, ask, merged, stored};
    let mut s = stored();
    s.open.clear();
    s.landed.clear();
    s.merged_cut.clear();
    if let Some(w) = s.window.as_mut() {
        w.to_ms = NOW;
    }
    s.merged = ids
        .iter()
        .enumerate()
        .map(|(at, n)| {
            let mut m = merged(1000 + n, (at as i64 + 1) * MIN, &[PATH], 1);
            m.title = token(*n);
            m
        })
        .collect();
    h.app.update(&Update::XrayPath {
        view: Arc::new(gic_core::xray::path::build(&ask(), &s, NOW)),
        reading: false,
    });
}

fn compare() -> Harness {
    super::xray_view::compare::opened(IconSet::Unicode).0
}

fn fill_compare(h: &mut Harness, ids: &[u64]) {
    let mut c = super::xray_view::compare::same_base();
    let file = c.files[3].clone();
    c.files = ids
        .iter()
        .map(|n| {
            let mut f = file.clone();
            f.path = format!("src/{}.rs", token(*n));
            f
        })
        .collect();
    h.app.update(&Update::Compare {
        id: with_detail(MIN).summary.id,
        a: super::xray_view::oid('a'),
        b: super::xray_view::oid('c'),
        compare: Some(Arc::new(c)),
        reading: false,
        counting: false,
        slow: Vec::new(),
        budget_reached: false,
    });
}

fn checks() -> Harness {
    pressed(under(), "C")
}

fn fill_checks(h: &mut Harness, ids: &[u64]) {
    let mut view = super::ci_view::detail();
    let d = view.detail.as_mut().expect("a detail");
    let check = d.checks[0].clone();
    d.checks = ids
        .iter()
        .map(|n| {
            let mut c = check.clone();
            c.key = format!("run:{}", 100 + n);
            c.name = token(*n);
            c
        })
        .collect();
    d.checks_total = ids.len() as u64;
    h.app.update(&Update::Pr(Box::new(view)));
}

fn runs() -> Harness {
    super::runs_view::reading(IconSet::Unicode).no_preview()
}

fn fill_runs(h: &mut Harness, ids: &[u64]) {
    let mut l = (*super::runs_view::red()).clone();
    let run = l.runs[0].clone();
    l.runs = ids
        .iter()
        .map(|n| {
            let mut r = run.clone();
            r.run_id = 100 + n;
            r.workflow_id = 100 + n;
            r.name = token(*n);
            r
        })
        .collect();
    h.app.update(&Update::LandingRuns(Arc::new(l)));
}

/// Each fourth item is a failing run; the items after it are its failing
/// jobs. A run with none says so in a row that is no item.
fn fill_run_jobs(h: &mut Harness, ids: &[u64]) {
    let mut l = (*super::runs_view::red()).clone();
    let run = l.runs[0].clone();
    l.runs.clear();
    for n in ids {
        if n % 4 == 0 || l.runs.is_empty() {
            let mut r = run.clone();
            r.run_id = 100 + n;
            r.workflow_id = 100 + n;
            r.name = token(*n);
            l.jobs.push(gic_core::landed::RunJobs {
                run_id: r.run_id,
                total: 4,
                failed: Vec::new(),
            });
            l.runs.push(r);
        } else if let Some(jobs) = l.jobs.last_mut() {
            jobs.failed.push(gic_core::rerun::JobInfo {
                id: 500 + n,
                name: token(*n),
                status: "completed".into(),
                conclusion: Some("failure".into()),
                started_at_ms: None,
                completed_at_ms: None,
            });
        }
    }
    h.app.update(&Update::LandingRuns(Arc::new(l)));
}

fn xray() -> Harness {
    super::xray_view::tree(IconSet::Unicode)
}

fn fill_xray(h: &mut Harness, ids: &[u64]) {
    let mut s = super::xray_view::stored();
    s.files.clear();
    let list = s.commits.as_mut().expect("commits");
    let commit = list.commits[0].clone();
    list.commits = ids
        .iter()
        .map(|n| {
            let mut c = commit.clone();
            c.oid = format!("{:040x}", 0xabc_0000 + n);
            c.headline = token(*n);
            c
        })
        .collect();
    list.total = ids.len() as u64;
    h.app.update(&Update::Xray {
        id: with_detail(MIN).summary.id,
        stored: Arc::new(s),
        reading: false,
        files_of: None,
    });
}

// ---- What a frame shows.

/// The rows of one frame, from its cells.
#[derive(Debug, PartialEq)]
struct Shot {
    lines: Vec<String>,
    /// The items on screen, top to bottom.
    items: Vec<u64>,
    /// The item in reverse video.
    cursor: Option<u64>,
    /// Some row is in reverse video.
    chosen: bool,
    /// Blank lines under the last row, above the filter line, the
    /// detail lines and the footer.
    gap: usize,
}

fn item_in(line: &str) -> Option<u64> {
    let at = line.find("item")? + 4;
    line.get(at..at + 3)?.parse().ok()
}

fn shot(h: &Harness, w: u16, rows: u16) -> Shot {
    let backend = h.drawn(w, rows);
    let buf = backend.buffer();
    let lines: Vec<String> = (0..rows)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect();
    // The preview beside the rows is not theirs.
    let lines: Vec<String> = lines
        .iter()
        .map(|l| match l.find('│') {
            Some(at) => format!("{}│", &l[..at]),
            None => l.clone(),
        })
        .collect();
    let reversed = (1..rows).find(|&y| {
        (0..w).any(|x| {
            buf[(x, y)]
                .modifier
                .contains(ratatui::style::Modifier::REVERSED)
        })
    });
    let first = lines.iter().position(|l| item_in(l).is_some());
    // The rows end at a rule (the detail of the chosen row), at the
    // filter line, or at the footer.
    let footer = !(w >= 120 && rows >= 35);
    let mut end = lines.len() - usize::from(footer);
    if lines[end - 1].trim_start().starts_with('/') {
        end -= 1;
    }
    if let Some(first) = first {
        let rule = |l: &String| {
            let l = l.trim().trim_end_matches('▾');
            l.len() > 3 && l.chars().all(|c| c == '─')
        };
        if let Some(at) = lines[first..end].iter().position(rule) {
            end = first + at;
        }
    }
    let items = lines[..end].iter().filter_map(|l| item_in(l)).collect();
    let gap = lines[..end]
        .iter()
        .rev()
        .take_while(|l| l.trim_end_matches('│').trim().is_empty())
        .count();
    Shot {
        cursor: reversed.and_then(|y| item_in(&lines[usize::from(y)])),
        chosen: reversed.is_some(),
        items,
        gap,
        lines,
    }
}

impl Shot {
    fn text(&self) -> String {
        self.lines.join("\n")
    }

    fn cursor_on(&self, n: u64) -> Result<(), String> {
        (self.cursor == Some(n)).then_some(()).ok_or_else(|| {
            format!(
                "the cursor is on {:?}, not on {n}\n{}",
                self.cursor,
                self.text()
            )
        })
    }

    /// Rule 3: no blank line below while a row is hidden above; the
    /// cursor is on screen.
    fn no_hole(&self, v: &View, all: &[u64]) -> Result<(), String> {
        let fail = |why: String| Err(format!("{why}\n{}", self.text()));
        let (Some(first), true) = (self.items.first(), self.chosen) else {
            return fail("no item or no cursor on screen".into());
        };
        if Some(first) != all.first() && self.gap > v.slack {
            return fail(format!(
                "{} blank lines below, and rows hidden above item {first}",
                self.gap
            ));
        }
        Ok(())
    }

    /// The rows and the cursor, without the header and the footer.
    fn rows(&self) -> (&[u64], Option<u64>) {
        (&self.items, self.cursor)
    }
}

const W: u16 = 80;
const H: u16 = 24;

thread_local! {
    /// The checks draw at this size, the preview below the rows (#642).
    static PANE: std::cell::Cell<Option<(u16, u16)>> = const { std::cell::Cell::new(None) };
}

/// The size most checks draw at.
fn size() -> (u16, u16) {
    PANE.get().unwrap_or((W, H))
}

/// The preview stays only for the checks with the pane.
fn paned(h: Harness) -> Harness {
    if PANE.get().is_some() {
        h
    } else {
        h.no_preview()
    }
}

fn small(h: &Harness) -> Shot {
    let (w, rows) = size();
    shot(h, w, rows)
}

/// The view with the items, drawn once.
fn filled(v: &View, ids: &[u64]) -> Harness {
    let mut h = (v.open)();
    (v.fill)(&mut h, ids);
    if v.name == "search" {
        h.press(KeyCode::Esc);
    }
    small(&h);
    let _ = commands_of(&mut h);
    h
}

/// A key, then a frame, as the main loop does.
fn key(h: &mut Harness, code: KeyCode) {
    h.press(code);
    let _ = commands_of(h);
    small(h);
}

/// A key, then a frame of another size.
fn key_at(h: &mut Harness, code: KeyCode, (w, rows): (u16, u16)) {
    h.press(code);
    let _ = commands_of(h);
    shot(h, w, rows);
}

/// The cursor on item `n`, row by row from the top.
fn put(h: &mut Harness, n: u64) {
    key(h, KeyCode::Char('g'));
    for _ in 0..200 {
        if small(h).cursor == Some(n) {
            return;
        }
        key(h, KeyCode::Char('j'));
    }
    panic!("no row for item {n}\n{}", small(h).text());
}

/// The cursor on the last item, the rows at their end.
fn end(h: &mut Harness) {
    let last = ITEMS.end - 1;
    key(h, KeyCode::Char('G'));
    for _ in 0..20 {
        if small(h).cursor == Some(last) {
            return;
        }
        key(h, KeyCode::Char('k'));
    }
    panic!("no row for item {last}\n{}", small(h).text());
}

// ---- The checks.

type Check = fn(&View) -> Result<(), String>;

const CHECKS: &[(&str, Check)] = &[
    // Rule 1: new data, and the cursor keeps its item.
    ("1 grows", |v| {
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        let mut more: Vec<u64> = (900..905).collect();
        more.extend(items());
        (v.fill)(&mut h, &more);
        let s = small(&h);
        s.cursor_on(MIDDLE)?;
        s.no_hole(v, &more)
    }),
    ("1 shrinks", |v| {
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        (v.fill)(&mut h, &items()[10..]);
        small(&h).cursor_on(MIDDLE)
    }),
    // Rule 2: the item is gone.
    ("2 gone", |v| {
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        let mut less = items();
        less.retain(|n| *n != MIDDLE);
        (v.fill)(&mut h, &less);
        let s = small(&h);
        s.cursor_on(MIDDLE + 1)?;
        s.no_hole(v, &less)
    }),
    ("2 last gone", |v| {
        let mut h = filled(v, &items());
        end(&mut h);
        (v.fill)(&mut h, &items()[..59]);
        let s = small(&h);
        if !v.tail {
            s.cursor_on(58)?;
        }
        s.no_hole(v, &items()[..59])
    }),
    ("2 typing", |v| {
        let Some(narrow) = v.narrow else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        narrow(&mut h, "item01", &items());
        small(&h).cursor_on(10)
    }),
    // Rule 3: no blank rows below while rows are hidden above.
    ("3 end", |v| {
        let mut h = filled(v, &items());
        end(&mut h);
        small(&h).no_hole(v, &items())
    }),
    ("3 top", |v| {
        let mut h = filled(v, &items());
        key(&mut h, KeyCode::Char('g'));
        let first = small(&h);
        key(&mut h, KeyCode::Char('G'));
        key(&mut h, KeyCode::Char('g'));
        let again = small(&h);
        (first.lines == again.lines).then_some(()).ok_or_else(|| {
            format!(
                "at the top:\n{}\nback at it:\n{}",
                first.text(),
                again.text()
            )
        })
    }),
    // A page leaves no item out.
    ("3 pages", |v| {
        let mut h = filled(v, &items());
        key(&mut h, KeyCode::Char('g'));
        let mut seen: std::collections::BTreeSet<u64> = small(&h).items.into_iter().collect();
        for _ in 0..20 {
            key(&mut h, KeyCode::PageDown);
            seen.extend(small(&h).items);
        }
        let down = small(&h);
        for _ in 0..20 {
            key(&mut h, KeyCode::PageUp);
        }
        let up = small(&h);
        let left: Vec<u64> = ITEMS.filter(|n| !seen.contains(n)).collect();
        if !left.is_empty() {
            return Err(format!("PgDn passed {left:?}"));
        }
        if !down.items.contains(&59) || !up.items.contains(&0) {
            return Err(format!("not at the ends:\n{}\n{}", down.text(), up.text()));
        }
        Ok(())
    }),
    ("3 filter", |v| {
        let Some(narrow) = v.narrow else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        end(&mut h);
        narrow(&mut h, "item05", &items());
        let s = small(&h);
        s.no_hole(v, &items()[50..])?;
        s.cursor_on(59)
    }),
    ("3 tab", |v| {
        let Some(tab) = v.sixth else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        end(&mut h);
        key(&mut h, KeyCode::Char(tab));
        let sixth: Vec<u64> = ITEMS.filter(|n| n % 6 == 5).collect();
        small(&h).no_hole(v, &sixth)
    }),
    ("3 shrinks", |v| {
        let mut h = filled(v, &items());
        end(&mut h);
        (v.fill)(&mut h, &items()[50..]);
        let s = small(&h);
        s.no_hole(v, &items()[50..])?;
        s.cursor_on(59)
    }),
    // Rules 3 and 14 with the preview beside the rows.
    ("3 pane", |v| {
        if !["list", "landed"].contains(&v.name) {
            return Ok(());
        }
        let wide = (200, 50);
        let pane = || {
            let mut h = filled(v, &items());
            shot(&h, wide.0, wide.1);
            key_at(&mut h, KeyCode::Char('p'), wide);
            if !shot(&h, wide.0, wide.1)
                .lines
                .iter()
                .any(|l| l.ends_with('│'))
            {
                return Err("the pane is not on".to_owned());
            }
            Ok(h)
        };
        let mut h = pane()?;
        key_at(&mut h, KeyCode::Char('G'), wide);
        for (w, rows) in [wide, (160, 36), (120, 30), wide] {
            let s = shot(&h, w, rows);
            s.cursor_on(59).map_err(|e| format!("{w}x{rows}: {e}"))?;
            s.no_hole(v, &items())
                .map_err(|e| format!("{w}x{rows}: {e}"))?;
        }
        let Some(narrow) = v.narrow else {
            return Ok(());
        };
        narrow(&mut h, "item05", &items());
        let s = shot(&h, wide.0, wide.1);
        s.no_hole(v, &items()[50..])?;
        s.cursor_on(59)?;
        let mut h = pane()?;
        key_at(&mut h, KeyCode::Char('G'), wide);
        (v.fill)(&mut h, &items()[40..]);
        let s = shot(&h, wide.0, wide.1);
        s.no_hole(v, &items()[40..])?;
        s.cursor_on(59)
    }),
    // Rule 4: Back restores the item and the scroll, and Enter opened
    // the item: what it opened names it.
    ("4 back", |v| {
        let Some(answer) = v.opens else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        end(&mut h);
        put(&mut h, MIDDLE);
        let (before, depth) = (small(&h), h.app.depth());
        h.press(KeyCode::Enter);
        answer(&mut h);
        if h.app.depth() != depth + 1 {
            return Err(format!("Enter opened no view\n{}", small(&h).text()));
        }
        let opened = shot(&h, 200, 50).text();
        // The compare's diff shows its file once it is read; `6 enter`
        // checks the file it asks for.
        if v.name != "compare" && !opened.contains(&token(MIDDLE)) {
            return Err(format!("not item {MIDDLE}\n{opened}"));
        }
        key(&mut h, KeyCode::Esc);
        let after = small(&h);
        (before == after)
            .then_some(())
            .ok_or_else(|| format!("before:\n{}\nafter:\n{}", before.text(), after.text()))
    }),
    // Rule 4 for go to: the key is offered where it leads somewhere, and
    // Esc from what it opened comes back to the same row and scroll.
    ("4 go to", |v| {
        let mut h = filled(v, &items());
        end(&mut h);
        put(&mut h, MIDDLE);
        let before = small(&h);
        let hinted = h.app.hints().iter().any(|(e, _)| e.hint == ".");
        h.press(KeyCode::Char('.'));
        let open = small(&h).text().contains("┌ go to");
        if hinted != open {
            return Err(format!("offered {hinted}, opened {open}"));
        }
        if !open {
            return Ok(());
        }
        if !commands_of(&mut h).is_empty() {
            return Err("building the list asks the session".into());
        }
        let depth = h.app.depth();
        h.press(KeyCode::Enter);
        for c in commands_of(&mut h) {
            if let Command::Find(target) = c {
                let pr = Box::new(summary(number_of(&target) - 1000, 0));
                h.app.update(&Update::Found { target, pr });
            }
        }
        if h.app.depth() != depth + 1 {
            return Err(format!("it opened no view\n{}", small(&h).text()));
        }
        small(&h);
        key(&mut h, KeyCode::Esc);
        let after = small(&h);
        (before == after)
            .then_some(())
            .ok_or_else(|| format!("before:\n{}\nafter:\n{}", before.text(), after.text()))
    }),
    // Rule 5: tab away and back is exact, in both tabs.
    ("5 tabs", |v| {
        let Some(tabs) = &v.tabs else {
            return Ok(());
        };
        let same = |before: &Shot, after: &Shot| {
            (before.rows() == after.rows())
                .then_some(())
                .ok_or_else(|| format!("before:\n{}\nafter:\n{}", before.text(), after.text()))
        };
        let away = |h: &mut Harness| {
            key(h, tabs.away);
            (tabs.there)(h);
        };
        let back = |h: &mut Harness| {
            key(h, tabs.back);
            // A feed and a queue keep their rows; the others read again.
            if !["next", "landed", "health"].contains(&v.name) {
                (v.fill)(h, &items());
            }
        };
        let mut h = filled(v, &items());
        end(&mut h);
        // Not the row a scroll to the cursor would give.
        for _ in 0..5 {
            key(&mut h, KeyCode::Char('k'));
        }
        let here = small(&h);
        away(&mut h);
        for _ in 0..2 {
            key(&mut h, KeyCode::Char('j'));
        }
        let there = small(&h);
        back(&mut h);
        same(&here, &small(&h))?;
        away(&mut h);
        same(&there, &small(&h))?;
        back(&mut h);
        same(&here, &small(&h))
    }),
    // A filter typed in another tab since: the first match, not a place
    // among the rows of before (review of #702).
    ("5 filter since", |v| {
        let (Some(tabs), Some(_)) = (&v.tabs, v.narrow) else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        end(&mut h);
        key(&mut h, tabs.away);
        (tabs.there)(&mut h);
        slash(&mut h, "item01", &items());
        key(&mut h, KeyCode::Enter);
        key(&mut h, tabs.back);
        if v.name != "next" && v.name != "landed" {
            (v.fill)(&mut h, &items());
        }
        small(&h).cursor_on(10)
    }),
    // A sync took the row while another tab was on screen: its place.
    ("5 gone since", |v| {
        let Some(tabs) = &v.tabs else {
            return Ok(());
        };
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        key(&mut h, tabs.away);
        (tabs.there)(&mut h);
        let mut less = items();
        less.retain(|n| *n != MIDDLE);
        (v.fill)(&mut h, &less);
        key(&mut h, tabs.back);
        (v.fill)(&mut h, &less);
        small(&h).cursor_on(MIDDLE + 1)
    }),
    // Landed: the landing the user moved to, across a tab that lists none
    // and one that lists others.
    ("5 moved to", |v| {
        if v.name != "landed" {
            return Ok(());
        }
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        for (tab, on) in [
            ('3', None),
            ('2', Some(5)),
            ('6', Some(MIDDLE)),
            ('1', Some(MIDDLE)),
        ] {
            key(&mut h, KeyCode::Char(tab));
            let s = small(&h);
            if s.cursor != on {
                return Err(format!("{tab}: {:?}, not {on:?}\n{}", s.cursor, s.text()));
            }
        }
        Ok(())
    }),
    // On a tab's first visit: the same item, else the first one it lists.
    ("5 first visit", |v| {
        let Some(tab) = v.sixth else {
            return Ok(());
        };
        for (from, to) in [(35, 35), (MIDDLE, 5)] {
            let mut h = filled(v, &items());
            put(&mut h, from);
            key(&mut h, KeyCode::Char(tab));
            small(&h).cursor_on(to)?;
        }
        Ok(())
    }),
    // Rule 6: Enter opens the main thing, in gic: a command names it, and
    // none goes to the browser.
    ("6 enter", |v| {
        if v.opens.is_none() {
            return Ok(());
        }
        let mut h = filled(v, &items());
        put(&mut h, MIDDLE);
        h.press(KeyCode::Enter);
        let sent = commands_of(&mut h);
        if sent.iter().any(|c| matches!(c, Command::Browse(_))) {
            return Err(format!("Enter opens the browser: {sent:?}"));
        }
        format!("{sent:?}")
            .contains(v.names)
            .then_some(())
            .ok_or_else(|| format!("no command names {}: {sent:?}", v.names))
    }),
    // Rule 8: the row verbs on every row with a PR.
    ("8 d C T", |v| {
        if !v.prs {
            return Ok(());
        }
        // An issue row's PR is the fix it shows.
        let number = if ["issues", "triage"].contains(&v.name) {
            2000 + MIDDLE
        } else {
            1000 + MIDDLE
        };
        for (letter, label, view) in [
            ('d', "diff", gic_tui::components::diff::NAME),
            ('C', "checks", gic_tui::components::ci::NAME),
            ('T', "x-ray", gic_tui::components::xray::NAME),
        ] {
            let mut h = filled(v, &items());
            end(&mut h);
            put(&mut h, MIDDLE);
            if !offered(&h)
                .iter()
                .any(|(c, l)| *c == letter && l.contains(label))
            {
                return Err(format!("{letter} is not {label}"));
            }
            let before = small(&h);
            h.press(KeyCode::Char(letter));
            let sent = commands_of(&mut h);
            for c in &sent {
                if let Command::Find(target) = c {
                    let pr = summary(number_of(target) - 1000, 0);
                    h.app.update(&Update::Found {
                        target: target.clone(),
                        pr: Box::new(pr),
                    });
                }
            }
            let top = shot(&h, 200, 50).lines[0].clone();
            if h.app.view_name() != view || !top.contains(&format!("#{number}")) {
                return Err(format!(
                    "{letter} opened {:?}, not {view:?} of #{number}\n{top}\n{sent:?}",
                    h.app.view_name()
                ));
            }
            key(&mut h, KeyCode::Esc);
            let after = small(&h);
            if before != after {
                return Err(format!(
                    "{letter}, then Esc:\n{}\n{}",
                    before.text(),
                    after.text()
                ));
            }
        }
        Ok(())
    }),
    // Rule 9: `/` is the last line above the footer.
    ("9 slash", |v| {
        if !v.slash {
            return Ok(());
        }
        let mut h = filled(v, &items());
        slash(&mut h, "item0", &items());
        for (w, rows) in [size(), (120, 35)] {
            let s = shot(&h, w, rows);
            // The large header takes the footer's keys.
            let last = usize::from(rows) - if rows < 35 { 2 } else { 1 };
            if !s.lines[last].trim_start().starts_with('/') {
                return Err(format!("`/` is not at the bottom\n{}", s.text()));
            }
        }
        // Applied too, with its count.
        key(&mut h, KeyCode::Enter);
        let s = small(&h);
        if !s.lines[usize::from(size().1) - 2]
            .trim_start()
            .starts_with('/')
        {
            return Err(format!(
                "the applied `/` is not at the bottom\n{}",
                s.text()
            ));
        }
        Ok(())
    }),
    // Rules 10 and 11: empty, failed, stale and held each say a word,
    // and the view's age stays.
    ("10 empty", |v| {
        let mut h = filled(v, &[]);
        h.waited(size().0, size().1);
        let s = small(&h);
        if !s.items.is_empty() {
            return Err(format!("rows with no item\n{}", s.text()));
        }
        says(&s, v.empty)?;
        // One form (`form.rs`, slice 6): the words open a line, under the
        // form's three cells. A view of fixed parts says it in each part.
        if !PARTS.contains(&v.name) {
            let line = s.lines.iter().find(|l| l.contains(v.empty));
            let form = |l: &String| (l.strip_prefix("   ")).is_some_and(|r| r.starts_with(v.empty));
            if !line.is_some_and(form) {
                return Err(format!("not the form: {line:?}\n{}", s.text()));
            }
        }
        aged(&s)
    }),
    ("10 no match", |v| {
        if !v.slash {
            return Ok(());
        }
        let mut h = filled(v, &items());
        slash(&mut h, "zzzz", &items());
        let s = small(&h);
        if !s.items.is_empty() {
            return Err(format!("rows with no match\n{}", s.text()));
        }
        // What it hides is counted while it is typed.
        let row = &s.lines[usize::from(size().1) - 2];
        if !row.contains("0 of ") {
            return Err(format!("no count beside the text: {row:?}"));
        }
        // A view of fixed parts says it in each part.
        if ["ci board", "path"].contains(&v.name) {
            return says(&s, " hidden by the filter");
        }
        says(&s, "matches /zzzz · esc clears the filter")
    }),
    ("10 failed", |v| {
        let mut h = filled(v, &items());
        fail_read(v, &mut h);
        h.waited(size().0, size().1);
        let s = small(&h);
        if s.items.is_empty() {
            return Err(format!("the rows are gone\n{}", s.text()));
        }
        // Why in the view, that it failed in the header.
        says(&s, "boom")?;
        if !s.status().contains("failed") {
            return Err(format!("the header does not say it failed\n{}", s.text()));
        }
        aged(&s)
    }),
    ("10 stale", |v| {
        let mut h = filled(v, &items());
        h.app.set_now(NOW + 3 * DAY);
        let s = small(&h);
        let top = &s.lines[0];
        (top.contains("STALE") && top.contains("3d"))
            .then_some(())
            .ok_or_else(|| format!("three days old\n{}", s.text()))
    }),
    ("10 held", |v| {
        let mut h = filled(v, &items());
        if !hold(v, &mut h) {
            return Ok(());
        }
        h.waited(size().0, size().1);
        let s = small(&h);
        if s.items.is_empty() {
            return Err(format!("the rows are gone\n{}", s.text()));
        }
        says(&s, "rate limited")?;
        aged(&s)
    }),
    // #774: while nothing can be read, the cause and what helps once, no
    // read claimed, and `r` connects again; with rows, the rows stay.
    ("10 not connected", |v| not_connected(v, &not_logged_in())),
    // A connect that cannot open the cache is none either.
    ("10 no cache", |v| not_connected(v, &cache_locked())),
    // The last sync's failure is not a second cause.
    ("10 failed and not connected", |v| {
        if !["list", "issues", "triage", "ci board"].contains(&v.name) {
            return Ok(());
        }
        let mut h = filled(v, &items());
        match v.name {
            "triage" => {
                let mut q = triage_queue(&items());
                q.sync = Some(synced(20 * MIN, Some("boom")));
                h.app.update(&Update::TriageQueue(Arc::new(q)));
            }
            "ci board" => {
                let mut b = board(&items());
                b.mine_sync = Some(synced(20 * MIN, Some("boom")));
                h.app.update(&Update::CiBoard(Arc::new(b)));
            }
            _ => fail_read(v, &mut h),
        }
        says(&small(&h), "boom")?;
        let s = blocked(&mut h, &not_logged_in());
        if s.text().contains("boom") {
            return Err(format!("two causes\n{}", s.text()));
        }
        told(&s, "gh is not logged in")
    }),
    // Rule 13: each footer key runs, and `?` lists it.
    ("13 footer", |v| {
        footer(v, v.fill)?;
        // Landed's other key tables: a commit with no PR, and a red PR.
        if v.name == "landed" {
            footer(v, fill_no_pr)?;
            footer(v, fill_red)?;
        }
        Ok(())
    }),
    // Rule 14: a resize keeps the cursor on screen and leaves no hole.
    ("14 resize", |v| {
        let mut h = filled(v, &items());
        shot(&h, 120, 35);
        key(&mut h, KeyCode::Char('G'));
        put(&mut h, 45);
        for (w, rows) in [(120, 35), (80, 24), (80, 14), (120, 35), (200, 50)] {
            let s = shot(&h, w, rows);
            s.cursor_on(45).map_err(|e| format!("{w}x{rows}: {e}"))?;
            s.no_hole(v, &items())
                .map_err(|e| format!("{w}x{rows}: {e}"))?;
        }
        end(&mut h);
        for (w, rows) in [(80, 14), (80, 24), (120, 35), (200, 50)] {
            let s = shot(&h, w, rows);
            s.cursor_on(59).map_err(|e| format!("{w}x{rows}: {e}"))?;
            s.no_hole(v, &items())
                .map_err(|e| format!("{w}x{rows}: {e}"))?;
        }
        Ok(())
    }),
];

impl Shot {
    /// The status place: the right end of the top line, where the header
    /// says how fresh the view is.
    fn status(&self) -> &str {
        let top = self.lines[0].trim_end();
        top.rfind("  ").map_or("", |at| top[at..].trim())
    }

    /// The view's own lines, without the top line and the footer.
    fn body(&self) -> String {
        self.lines[1..self.lines.len() - 1].join("\n")
    }
}

/// Rule 11: the status place holds an age, or says that it is not known.
fn aged(s: &Shot) -> Result<(), String> {
    let status = s.status();
    let age = status.split_whitespace().any(|w| {
        let digits = w.trim_end_matches(|c: char| c.is_ascii_alphabetic());
        let unit = &w[digits.len()..];
        !digits.is_empty()
            && digits.chars().all(|c| c.is_ascii_digit())
            && ["s", "m", "h", "d", "w", "mo", "y"].contains(&unit)
    });
    (age || status.contains("just now") || status.contains("age not known"))
        .then_some(())
        .ok_or_else(|| format!("no age in {status:?}\n{}", s.text()))
}

/// Views of fixed parts: each part says that it is empty.
const PARTS: &[&str] = &["ci board", "path", "x-ray"];

/// Rule 10: `words` in the view's own lines.
fn says(s: &Shot, words: &str) -> Result<(), String> {
    s.body()
        .contains(words)
        .then_some(())
        .ok_or_else(|| format!("the view does not say {words:?}\n{}", s.text()))
}

/// A connect that cannot open the cache (`cache_read` is false).
fn cache_locked() -> Update {
    Update::Blocked {
        code: "cache",
        message: "cache error: open: database is locked".into(),
        remediation: Some("Check that the disk has room.".into()),
        cache_read: false,
    }
}

/// The frame after `event`, past the quiet time of a wait.
fn blocked(h: &mut Harness, event: &Update) -> Shot {
    h.app.update(event);
    small(h);
    h.app.set_now(NOW + gic_tui::components::status::QUIET_MS);
    small(h)
}

/// The cause is said once, and the header says that it failed.
fn told(s: &Shot, cause: &str) -> Result<(), String> {
    let words = ["failed", "not connected"];
    let n = s.body().matches(cause).count();
    (n == 1 && words.iter().any(|w| s.status().contains(w)))
        .then_some(())
        .ok_or_else(|| format!("the cause {n} times\n{}", s.text()))
}

/// `r` sends one reconnect.
fn connects(h: &mut Harness) -> Result<(), String> {
    let _ = commands_of(h);
    h.press(KeyCode::Char('r'));
    let sent = commands_of(h);
    let n = sent.iter().filter(|c| **c == Command::Refresh).count();
    (n == 1)
        .then_some(())
        .ok_or_else(|| format!("`r` asks {n} times to connect"))
}

/// A view before its first answer, while nothing can be read: the cause
/// and what helps once, no read claimed, the key once if it holds no rows.
fn not_read(h: &mut Harness, event: &Update, rows: bool) -> Result<(), String> {
    let Update::Blocked {
        message,
        remediation,
        ..
    } = event
    else {
        unreachable!()
    };
    let s = blocked(h, event);
    told(&s, message)?;
    let words = s.body().split_whitespace().collect::<Vec<_>>().join(" ");
    let keys = words.matches("r retries").count();
    if words.contains("Reading") || keys != usize::from(!rows) {
        return Err(format!("a read that does not run\n{}", s.text()));
    }
    says_all(&s, remediation.as_deref().unwrap_or_default())?;
    connects(h)
}

/// #774: while nothing can be read, the cause and what helps once, no read
/// claimed, and `r` connects again; with rows, the rows stay.
fn not_connected(v: &View, event: &Update) -> Result<(), String> {
    let mut h = (v.open)();
    if v.name == "search" {
        key(&mut h, KeyCode::Esc);
    }
    let rows = small(&h).chosen;
    not_read(&mut h, event, rows)?;
    let mut h = filled(v, &items());
    let before = small(&h);
    let s = blocked(&mut h, event);
    let Update::Blocked { message, .. } = event else {
        unreachable!()
    };
    told(&s, message)?;
    aged(&s)?;
    if s.items.len() + 3 < before.items.len() || s.items.is_empty() {
        return Err(format!("the rows are gone\n{}", s.text()));
    }
    connects(&mut h)
}

/// #774 in the views that hold no rows: the PR view and the issue view,
/// opened from a row, before the detail came.
#[test]
fn a_view_with_no_rows_says_that_it_is_not_connected() {
    type Open = fn() -> Harness;
    let opened: [(&str, Open); 3] = [
        ("PR", || {
            let mut h = under();
            h.press(KeyCode::Enter);
            h
        }),
        ("issue", || {
            let mut h = issues();
            fill_issues(&mut h, &items());
            h.press(KeyCode::Enter);
            h
        }),
        ("issue by its number", || {
            bar(under(), "issue show org/app#1")
        }),
    ];
    for (name, open) in opened {
        for event in [not_logged_in(), cache_locked()] {
            let mut h = open();
            let _ = commands_of(&mut h);
            not_read(&mut h, &event, false).unwrap_or_else(|why| panic!("{name}: {why}"));
        }
    }
}

/// `words` in the view's own lines, also over a line's end.
fn says_all(s: &Shot, words: &str) -> Result<(), String> {
    let body = s.body();
    let text = body.split_whitespace().collect::<Vec<_>>().join(" ");
    text.contains(words)
        .then_some(())
        .ok_or_else(|| format!("the view does not say {words:?}\n{}", s.text()))
}

/// The view's read failed: `boom`.
fn fail_read(v: &View, h: &mut Harness) {
    let message = || "boom".to_owned();
    let pr = with_detail(MIN).summary.id;
    let update = match v.name {
        "list" => Update::Section(SectionView {
            key: gic_core::session::Section::review_queue().key,
            sync: Some(synced(20 * MIN, Some("boom"))),
            prs: summaries(&items()),
        }),
        "issues" => {
            return issue_tab_synced(h, 0, &items(), synced(20 * MIN, Some("boom")));
        }
        "triage" => Update::TriageFailed(message()),
        "next" => Update::NextFailed { problem: message() },
        "following" => {
            let mut view = super::following_tab::view(followed(&items()), Some(NOW - 20 * MIN));
            view.problem = Some(message());
            Update::Followed(Arc::new(view))
        }
        "landed" | "health" => Update::LandedFailed {
            filter: Default::default(),
            message: message(),
        },
        "activity" | "by PR" => Update::ActivityFailed {
            filter: Default::default(),
            message: message(),
        },
        "search" => Update::SearchFailed {
            code: "cache",
            seq: SEQ.get(),
            message: message(),
        },
        "ci board" => Update::CiBoardFailed(message()),
        "overlap" => Update::OverlapFailed(message()),
        "path" => Update::XrayPathFailed {
            ask: super::xray_path_view::ask(),
            message: message(),
        },
        "compare" => Update::CompareFailed {
            id: pr,
            a: super::xray_view::oid('a'),
            b: super::xray_view::oid('c'),
            message: message(),
            counting: false,
        },
        "checks" => Update::DetailFailed {
            id: pr,
            code: "host",
            message: message(),
        },
        "runs" | "run jobs" => Update::LandingRunsFailed {
            repo: "org/web-app".into(),
            oid: "c".repeat(40),
            message: message(),
        },
        "x-ray" => Update::XrayFailed {
            id: pr,
            oid: None,
            message: message(),
        },
        other => panic!("no failed read for {other}"),
    };
    h.app.update(&update);
}

/// A rate limit holds the view's next sync; `false`: the view has no
/// sync of its own.
fn hold(v: &View, h: &mut Harness) -> bool {
    let held = || SyncStatus {
        next_allowed_at_ms: Some(NOW + 5 * MIN),
        ..synced(20 * MIN, Some("rate limited by github.com"))
    };
    let problem = || Some("github.com is rate limited; try again in 5 minutes".to_owned());
    let update = match v.name {
        "list" => Update::Section(SectionView {
            key: gic_core::session::Section::review_queue().key,
            sync: Some(held()),
            prs: summaries(&items()),
        }),
        "issues" => {
            issue_tab_synced(h, 0, &items(), held());
            return true;
        }
        "triage" => {
            let mut q = triage_queue(&items());
            q.sync = Some(held());
            for r in &mut q.repos {
                r.sync = Some(held());
            }
            Update::TriageQueue(Arc::new(q))
        }
        "next" => {
            let mut s = next_shown(&items());
            for (_, sync) in &mut s.queue.sources {
                *sync = Some(held());
            }
            Update::Next {
                shown: Arc::new(s),
                syncing: false,
                problem: problem(),
            }
        }
        "landed" | "health" => {
            let mut f = landed_feed(&items());
            f.problem = problem();
            Update::Landed(Box::new(f))
        }
        "activity" | "by PR" => {
            let mut f = activity_feed(&items());
            f.problem = problem();
            Update::Activity(Box::new(f))
        }
        "ci board" => {
            let mut b = board(&items());
            b.mine_sync = Some(held());
            Update::CiBoard(Arc::new(b))
        }
        "overlap" => {
            let mut m = overlap_map(&items());
            m.problems = problem().into_iter().collect();
            Update::Overlap(Arc::new(m))
        }
        _ => return false,
    };
    h.app.update(&update);
    true
}

/// Rule 13 with the rows `fill` gives.
fn footer(v: &View, fill: fn(&mut Harness, &[u64])) -> Result<(), String> {
    use gic_tui::keys::Hint;
    let open = || {
        let mut h = filled(v, &items());
        fill(&mut h, &items());
        // Off the first item, and off a section's heading.
        for _ in 0..6 {
            h.press(KeyCode::Char('j'));
        }
        let _ = commands_of(&mut h);
        shot(&h, 200, 50);
        h
    };
    let hints: Vec<_> = open()
        .app
        .hints()
        .into_iter()
        .filter(|(_, hint)| *hint != Hint::Blank)
        .map(|(e, _)| e)
        .collect();
    let mut wrong = Vec::new();
    for e in hints {
        let ran = e.keys.iter().any(|k| {
            let mut h = open();
            let state = |h: &Harness| {
                (
                    shot(h, 200, 50),
                    h.app.depth(),
                    h.app.should_quit(),
                    h.app.view_name(),
                )
            };
            let before = state(&h);
            h.app.handle_key(KeyEvent::new(k.code, k.mods));
            let sent = !commands_of(&mut h).is_empty();
            sent || state(&h) != before
        });
        if !ran {
            wrong.push(format!("{} {} does nothing", e.hint, e.label));
        }
        if !offers(&mut open(), e.hint, e.label.trim_end()) {
            wrong.push(format!("{} {} is not in `?`", e.hint, e.label));
        }
    }
    wrong
        .is_empty()
        .then_some(())
        .ok_or_else(|| wrong.join("\n"))
}

/// The letters the view offers on the row under the cursor, with their
/// labels.
fn offered(h: &Harness) -> Vec<(char, String)> {
    use gic_tui::keys::Hint;
    h.app
        .hints()
        .into_iter()
        .filter(|(_, hint)| *hint != Hint::Blank)
        .flat_map(|(e, _)| {
            e.keys
                .iter()
                .filter(|k| k.mods.is_empty())
                .filter_map(|k| match k.code {
                    KeyCode::Char(c) if c.is_ascii_alphabetic() => Some((c, e.label.to_owned())),
                    _ => None,
                })
        })
        .collect()
}

/// The letters of the view's key table, with their labels.
fn letters_of(h: &Harness) -> Vec<(char, &'static str)> {
    h.app
        .keymap()
        .iter()
        .flat_map(|e| {
            e.keys
                .iter()
                .filter(|k| k.mods.is_empty())
                .filter_map(|k| match k.code {
                    KeyCode::Char(c) if c.is_ascii_alphabetic() => Some((c, e.label)),
                    _ => None,
                })
        })
        .collect()
}

/// Breaks today: the view, the check, and what ends the break. A check
/// that passes must leave this list.
const KNOWN: &[(&str, &str, &str)] = &[];

/// The views' names.
pub(super) fn names() -> impl Iterator<Item = &'static str> {
    VIEWS.iter().map(|v| v.name)
}

/// The breaks of `views`, each in its own thread; `pane`: with the
/// preview below the rows.
fn breaks(
    views: Vec<&'static View>,
    pane: Option<(u16, u16)>,
) -> Vec<(&'static str, &'static str, String)> {
    let run = move |v: &'static View| -> Vec<(&'static str, &'static str, String)> {
        PANE.set(pane);
        CHECKS
            .iter()
            .filter(|(id, _)| pane.is_none() || !NOT_PANED.contains(id))
            .filter(|(id, _)| pane.is_none_or(|s| s.1 < 35) || !NOT_LARGE.contains(id))
            .filter_map(|(id, check)| {
                let done = std::panic::catch_unwind(|| check(v)).unwrap_or_else(|p| {
                    let why = p
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| (*s).to_owned()))
                        .unwrap_or_default();
                    Err(format!("panic: {why}"))
                });
                done.err().map(|why| (v.name, *id, why))
            })
            .collect()
    };
    std::thread::scope(|s| {
        let runs: Vec<_> = views.into_iter().map(|v| s.spawn(move || run(v))).collect();
        runs.into_iter()
            .flat_map(|r| r.join().expect("a view's checks"))
            .collect()
    })
}

/// The views whose preview takes the place of `preview::place`.
const PANED: &[&str] = &[
    "list",
    "issues",
    "triage",
    "next",
    "following",
    "landed",
    "health",
    "activity",
    "by PR",
    "search",
    "ci board",
    "overlap",
];

/// Checks with nothing to say with the pane on: one shows it itself, and
/// a pane not read yet has nothing for `J` to scroll.
const NOT_PANED: &[&str] = &["3 pane", "13 footer"];

/// Checks of the row under the list that holds the applied `/`: the large
/// header, from 35 rows, has it in its `filter` row.
const NOT_LARGE: &[&str] = &["9 slash", "10 no match"];

/// #642: the same contract where the preview is below the rows and they
/// are fewer: at the least size, and at the first with the large header.
#[test]
fn every_view_keeps_the_contract_with_the_pane_below() {
    let views: Vec<_> = VIEWS.iter().filter(|v| PANED.contains(&v.name)).collect();
    assert_eq!(views.len(), PANED.len());
    for size in [(120, 30), (120, 35)] {
        // The pane is on in each.
        PANE.set(Some(size));
        for v in &views {
            let s = small(&filled(v, &items()));
            let rule = |l: &String| {
                let rule = l.trim_end_matches('▾');
                l.chars().count() == 120 && rule.chars().all(|c| c == '─')
            };
            assert!(
                s.lines.iter().any(rule),
                "{} at {size:?}: no pane\n{}",
                v.name,
                s.text()
            );
        }
        PANE.set(None);
        let wrong: Vec<String> = breaks(views.clone(), Some(size))
            .iter()
            .map(|(v, id, why)| format!("=== {v} at {size:?}, {id}: {why}"))
            .collect();
        assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
    }
}

/// Every check, over every view; each break must be in `KNOWN`, and each
/// of `KNOWN` must break.
#[test]
fn every_view_with_rows_keeps_the_contract() {
    let broken = breaks(VIEWS.iter().collect(), None);
    let known = |view: &str, id: &str| KNOWN.iter().any(|(v, i, _)| (*v, *i) == (view, id));
    let mut wrong: Vec<String> = broken
        .iter()
        .filter(|(v, id, _)| !known(v, id))
        .map(|(v, id, why)| format!("=== {v}, {id}: {why}"))
        .collect();
    wrong.extend(
        KNOWN
            .iter()
            .filter(|(v, id, _)| !broken.iter().any(|(bv, bid, _)| (bv, bid) == (v, id)))
            .map(|(v, id, _)| format!("=== {v}, {id}: passes now; take it out of KNOWN")),
    );
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// Rows before the first item that are not its heading (a part with
/// nothing, a folded lane): `g` shows the first line again, as the view
/// opened (review of #699).
#[test]
fn g_shows_the_first_line() {
    type Case = (&'static str, fn() -> Harness, fn(&mut Harness));
    let cases: &[Case] = &[
        ("next, folded", next, |h| {
            // Only stale requests wait on me: the lane, its folded line, and
            // the next lane.
            let mut s = next_shown(&items()[20..]);
            let mut row = s.queue.rows[0].clone();
            row.stale = true;
            row.reasons = vec![gic_core::next::Reason::ReviewRequested];
            row.pr = summary(800, 0);
            s.queue.rows.insert(0, row);
            super::next_view::answered(h, s, false, None);
        }),
        ("ci board, no PR of mine", ci_board, |h| {
            let mut b = board(&[]);
            b.queue = summaries(&items())
                .into_iter()
                .map(|pr| gic_core::ci::QueueRow {
                    pr,
                    entry: gic_core::merge::QueueEntry {
                        position: 1,
                        state: "QUEUED".into(),
                        eta_secs: None,
                    },
                    read_at_ms: NOW - MIN,
                })
                .collect();
            h.app.update(&Update::CiBoard(Arc::new(b)));
        }),
        ("overlap, no group", overlap, |h| {
            let mut m = overlap_map(&[]);
            let why = super::change_areas::map().not_known[1].clone();
            m.not_known = summaries(&items())
                .into_iter()
                .map(|pr| gic_core::overlap::NotKnown { pr, ..why.clone() })
                .collect();
            h.app.update(&Update::Overlap(Arc::new(m)));
        }),
    ];
    for (name, open, fill) in cases {
        let mut h = open();
        fill(&mut h);
        let first = small(&h);
        key(&mut h, KeyCode::Char('G'));
        let last = small(&h);
        assert!(
            !last.items.contains(&0),
            "{name}: no scroll\n{}",
            last.text()
        );
        key(&mut h, KeyCode::Char('g'));
        let again = small(&h);
        assert_eq!(
            first.lines,
            again.lines,
            "{name}:\n{}\n{}",
            first.text(),
            again.text()
        );
    }
}

/// Review of #702: a read while Health is on screen keeps the change mark
/// of the landing under the hidden cursor: the user has not seen it.
#[test]
fn a_read_on_health_keeps_the_hidden_landings_mark() {
    use gic_core::landed::Ci;
    let read = |h: &mut Harness, ci: Ci| {
        let mut f = landed_feed(&items());
        f.rows[35].ci = ci;
        h.app.update(&Update::Landed(Box::new(f)));
    };
    let mut h = landed();
    read(&mut h, Ci::Pass);
    small(&h);
    // Red is left on another landing, All on the one that changes.
    key(&mut h, KeyCode::Char('2'));
    key(&mut h, KeyCode::Char('G'));
    key(&mut h, KeyCode::Char('1'));
    put(&mut h, 35);
    key(&mut h, KeyCode::Char('7'));
    read(&mut h, Ci::Fail);
    key(&mut h, KeyCode::Char('2'));
    let s = small(&h);
    let row = s.lines.iter().find(|l| item_in(l) == Some(35));
    let mark = gic_tui::theme::Icons::for_set(IconSet::Unicode).mark;
    assert!(
        row.is_some_and(|l| l.starts_with(mark)),
        "{row:?}\n{}",
        s.text()
    );
}

/// Rule 8: a landed commit among the hits names its PR.
#[test]
fn a_commit_hits_verbs_act_on_the_pr_it_names() {
    let mut h = search();
    let mut f = super::search_view::found();
    f.hits.clear();
    super::search_view::answered(&mut h, 1, f);
    h.press(KeyCode::Esc);
    small(&h);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('C'));
    let sent = commands_of(&mut h);
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Find(t) if number_of(t) == 4790)),
        "{sent:?}"
    );
}

/// Rule 8: a row with no known PR offers none of `d`, `C`, `T` (landed's
/// `C` is its runs there), and pressing them opens no view of a PR.
#[test]
fn row_verbs_are_offered_only_with_a_pr() {
    type Case = (&'static str, fn() -> Harness, fn(&mut Harness));
    let cases: &[Case] = &[
        ("landed", landed, |h| fill_no_pr(h, &items())),
        ("activity", activity, |h| {
            let mut f = activity_feed(&items());
            for r in &mut f.rows {
                r.pr = None;
            }
            h.app.update(&Update::Activity(Box::new(f)));
        }),
        ("search, a commit", search, |h| {
            let mut f = super::search_view::found();
            f.hits.clear();
            f.commits[0].pr = gic_core::landed::PrLink::None;
            super::search_view::answered(h, 1, f);
            h.press(KeyCode::Esc);
        }),
        ("ci board, a branch", ci_board, |h| {
            let mut b = super::ci_board::board();
            b.mine.clear();
            b.queue.clear();
            h.app.update(&Update::CiBoard(Arc::new(b)));
        }),
        ("issues, no fix", issues, |h| {
            let mut i = fixed("app", 1, 0);
            i.record.fixes = Some(gic_core::issues::Fixes {
                total: 0,
                prs: Vec::new(),
            });
            let mut unread = fixed("app", 2, 1);
            unread.record.fixes = None;
            h.app.update(&Update::IssueTab {
                key: gic_core::issues::Tab::defaults()[0].key.clone(),
                view: Arc::new(gic_core::cache::IssueTabView {
                    sync: Some(synced(MIN, None)),
                    issues: vec![i, unread],
                }),
            });
        }),
        ("triage, no fix", triage, |h| {
            let mut q = triage_queue(&items());
            for (_, rows) in &mut q.lanes {
                for r in rows {
                    r.issue.record.fixes = None;
                }
            }
            h.app.update(&Update::TriageQueue(Arc::new(q)));
        }),
        ("path, a heading", path, |h| fill_path(h, &items())),
        ("path, a file that changes with it", path, |h| {
            use super::xray_path_view::{ask, stored};
            h.app.update(&Update::XrayPath {
                view: Arc::new(gic_core::xray::path::build(&ask(), &stored(), NOW)),
                reading: false,
            });
            key(h, KeyCode::Char('G'));
        }),
    ];
    for (name, open, fill) in cases {
        let mut h = open();
        fill(&mut h);
        small(&h);
        let _ = commands_of(&mut h);
        assert!(small(&h).chosen, "{name}: {}", small(&h).text());
        for (letter, label) in offered(&h) {
            let verb = [("diff", 'd'), ("checks", 'C'), ("x-ray", 'T')]
                .iter()
                .any(|(l, c)| *c == letter && label.starts_with(l));
            // The board's `C` also opens a branch's commit.
            assert!(!verb || label.contains("landed"), "{name} offers {letter}");
        }
        let depth = h.app.depth();
        for letter in ['d', 'C', 'T'] {
            // Landed's `C` is its runs there, and a red branch's `C` its
            // commit in landed.
            if letter == 'C' && ["landed", "ci board, a branch"].contains(name) {
                continue;
            }
            h.press(KeyCode::Char(letter));
            assert_eq!(h.app.depth(), depth, "{name}: {letter}");
            let sent = commands_of(&mut h);
            assert!(
                !sent.iter().any(|c| matches!(c, Command::Find(_))),
                "{name}: {letter}: {sent:?}"
            );
        }
    }
}

/// Review of #703: a PR found late never opens over a dialog or an input:
/// the user's keys would go to it. The header says so.
#[test]
fn a_late_find_takes_no_keys() {
    let late = |mut h: Harness, text: &str, name: &str| {
        put(&mut h, MIDDLE);
        h.press(KeyCode::Char('d'));
        let target = commands_of(&mut h)
            .into_iter()
            .find_map(|c| match c {
                Command::Find(t) => Some(t),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name}: no find"));
        type_text(&mut h, text);
        let (depth, view) = (h.app.depth(), h.app.view_name());
        let n = number_of(&target) - 1000;
        h.app.update(&Update::Found {
            target,
            pr: Box::new(summary(n, 0)),
        });
        assert_eq!((h.app.depth(), h.app.view_name()), (depth, view), "{name}");
        let screen = small(&h).text();
        assert!(
            screen.contains("not opened while you type"),
            "{name}: {screen}"
        );
        // Once it is closed, the same key opens it.
        h.press(KeyCode::Esc);
        h
    };
    let of = |name: &str| VIEWS.iter().find(|v| v.name == name).expect("a view");
    for (name, text) in [
        ("triage", "l"),
        ("issues", "/item0"),
        ("landed", "/item0"),
        ("activity", "/item0"),
        ("path", "/item0"),
        ("landed", "?"),
    ] {
        let mut h = late(filled(of(name), &items()), text, name);
        put(&mut h, MIDDLE);
        h.press(KeyCode::Char('d'));
        assert!(
            commands_of(&mut h)
                .iter()
                .any(|c| matches!(c, Command::Find(_))),
            "{name}"
        );
    }
}

/// Review of #703: `d`, `C` and `T` on an issue with no fix say why, as
/// landed's rows do.
#[test]
fn an_issue_with_no_fix_says_why() {
    let of = |name: &str| VIEWS.iter().find(|v| v.name == name).expect("a view");
    let fixes = |read: bool| {
        read.then(|| gic_core::issues::Fixes {
            total: 0,
            prs: Vec::new(),
        })
    };
    for (read, why) in [
        (true, "no PR that GitHub links as closing it was read"),
        (false, "its closing PRs were not read"),
    ] {
        let mut h = filled(of("issues"), &items());
        let mut i = fixed("app", 1, 0);
        i.record.fixes = fixes(read);
        h.app.update(&Update::IssueTab {
            key: gic_core::issues::Tab::defaults()[0].key.clone(),
            view: Arc::new(gic_core::cache::IssueTabView {
                sync: Some(synced(MIN, None)),
                issues: vec![i],
            }),
        });
        let mut t = filled(of("triage"), &items());
        let mut q = triage_queue(&items());
        for (_, rows) in &mut q.lanes {
            for r in rows {
                r.issue.record.fixes = fixes(read);
            }
        }
        t.app.update(&Update::TriageQueue(Arc::new(q)));
        for h in [&mut h, &mut t] {
            for letter in ['d', 'C', 'T'] {
                h.press(KeyCode::Char(letter));
                let screen = shot(h, 200, 34).text();
                assert!(screen.contains(why), "{letter}: {screen}");
            }
        }
    }
}

/// Review of #703: the verbs of an issue row take no place of a key its
/// footer showed.
#[test]
fn an_issue_rows_verbs_push_no_key_out_of_the_footer() {
    let of = |name: &str| VIEWS.iter().find(|v| v.name == name).expect("a view");
    let footer = |fix: bool, w: u16| {
        let mut h = filled(of("issues"), &items());
        if !fix {
            let mut i = fixed("app", 0, 0);
            i.record.fixes = None;
            h.app.update(&Update::IssueTab {
                key: gic_core::issues::Tab::defaults()[0].key.clone(),
                view: Arc::new(gic_core::cache::IssueTabView {
                    sync: Some(synced(MIN, None)),
                    issues: vec![i],
                }),
            });
        }
        shot(&h, w, 30).lines[29].trim().to_owned()
    };
    for w in (80..=200).step_by(5) {
        let (with, without) = (footer(true, w), footer(false, w));
        // By its keys: a full line takes the short labels.
        let keys = |line: &str| -> Vec<String> {
            line.split(" · ")
                .map(|h| h.split(' ').next().unwrap_or_default().to_owned())
                .collect()
        };
        // The keys to move, read and leave. What stands after the row's
        // diff and checks gives way to them (NEX-441, NEX-450).
        let kept = ["enter", ":", "j/k", "/", "r", "tab/1-9", "p", "esc", "?"];
        for key in (keys(&without).into_iter()).filter(|k| kept.contains(&k.as_str())) {
            assert!(
                keys(&with).contains(&key),
                "{w}: {key:?}\n{with}\n{without}"
            );
        }
    }
}

/// `Q` opens `:next` and `M` the CI board from each view where `I`, `L`
/// and `A` open theirs (NEX-441, founder 2026-11-24).
#[test]
fn q_and_m_open_their_place_from_every_view() {
    let opens = |v: &View, letter: char| {
        let mut h = filled(v, &items());
        h.press(KeyCode::Char(letter));
        h.app.view_name()
    };
    let mut wrong = Vec::new();
    let mut places = 0;
    for v in VIEWS {
        let works = ['I', 'L', 'A'].map(|c| opens(v, c)) == ["issues", "Landed", "Activity"];
        places += usize::from(works);
        let new = ['Q', 'M'].map(|c| opens(v, c));
        if works && new != ["Queue", "CI board"] {
            wrong.push(format!("{}: {new:?}", v.name));
        }
    }
    assert!(places >= VIEWS.len() - 2, "{places}");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `p` is the preview at every size (founder, 2026-11-24): where it cannot
/// show, each view with a preview says so in the same words, and the
/// choice does not change. While the user types, `p` is a letter.
#[test]
fn p_says_when_there_is_no_room_for_the_preview() {
    const NO_ROOM: &str = "no room for the preview here";
    let mut said = Vec::new();
    for v in VIEWS {
        for ids in [items(), Vec::new()] {
            let mut h = filled(v, &ids);
            h.screen(200, 50);
            let has = offers(&mut h, "p", "preview");
            h.screen(80, 24);
            let _ = commands_of(&mut h);
            h.press(KeyCode::Char('p'));
            let screen = h.screen(80, 24);
            assert_eq!(screen.contains(NO_ROOM), has, "{}: {screen}", v.name);
            if has {
                assert_eq!(commands_of(&mut h), vec![], "{}", v.name);
                said.push(v.name);
            }
            // With room again it shows, as it was.
            let wide = h.screen(200, 50);
            assert!(!wide.contains("preview hidden"), "{}: {wide}", v.name);
            if has && v.slash {
                h.press(KeyCode::Char('/'));
                h.press(KeyCode::Char('p'));
                assert!(!h.screen(80, 24).contains(NO_ROOM), "{}", v.name);
            }
        }
    }
    for name in [
        "list",
        "landed",
        "activity",
        "next",
        "following",
        "search",
        "overlap",
        "ci board",
        "issues",
        "triage",
    ] {
        assert!(said.contains(&name), "{name}: {said:?}");
    }
}

/// Rule 7: what a letter means in every view with rows, by its labels.
const LETTERS: &[(char, &[&str])] = &[
    ('a', &["accept"]),
    ('b', &["all checks, or folded"]),
    ('c', &["compare with another version"]),
    ('C', &["checks", "checks after the merge"]),
    ('d', &["diff"]),
    ('f', &["filter by value"]),
    ('g', &["first/last", "newest/oldest"]),
    ('G', &["first/last", "newest/oldest"]),
    (
        'h',
        &["unfold/fold", "unfold/fold stale", "show/hide folded files"],
    ),
    // NEX-441: the issue went to go to (`.`); `i` keeps this one.
    ('i', &["since you looked"]),
    ('j', &["move"]),
    ('J', &["scroll preview"]),
    ('k', &["move"]),
    ('K', &["scroll preview"]),
    (
        'l',
        &["unfold/fold", "unfold/fold stale", "show/hide folded files"],
    ),
    ('m', &["older", "older: a longer window of merges"]),
    ('n', &["next/previous red"]),
    ('N', &["next/previous red"]),
    ('o', &["open in browser", "open run", "open job"]),
    ('O', &["overlap"]),
    ('p', &["preview"]),
    ('r', &["sync"]),
    ('R', &["re-run failed jobs"]),
    ('s', &["sort"]),
    ('t', &["transfer"]),
    ('T', &["x-ray: commits, files, threads"]),
    ('u', &["undo"]),
    ('w', &["send"]),
    ('x', &["close"]),
    ('y', &["copy menu / copy ref"]),
    ('Y', &["copy menu / copy ref"]),
    ('z', &["snooze", "snooze/wake"]),
    ('Z', &["other tab"]),
];

/// Letters that mean something else in one view. Each entry must be in
/// its view's table: the list can only shrink.
const LETTER_EXCEPTIONS: &[(&str, char, &str)] = &[
    ("list", 'm', "merge, when ready"),
    ("triage", 'c', "comment"),
    ("triage", 'i', "needs info"),
    ("triage", 'l', "labels"),
    // A landing with no PR, or a red one: its runs (NEX-290, NEX-335).
    ("landed", 'C', "runs  "),
    // The old key, for one release: the issue is in go to (NEX-441).
    ("landed", 'i', "the issue it closes (now .)"),
    ("activity", 'i', "what changed"),
    // The old key, for one release (NEX-441).
    ("ci board", 'P', "preview: p from the next release on"),
    ("compare", 'T', "path: open PRs, merges, owners"),
    ("checks", 'l', "log"),
    ("checks", 'p', "the PR"),
    ("runs", 'l', "log"),
    ("x-ray", 'T', "path: open PRs, merges, owners"),
];

/// Rule 7: a letter means one thing in every view with rows, so a
/// letter that writes is never a toggle elsewhere.
#[test]
fn a_letter_means_one_thing_in_every_view_with_rows() {
    let mut wrong = Vec::new();
    let mut used = std::collections::HashSet::new();
    // Landed has a table of keys for Health, for a commit with no PR and
    // for a red PR; by PR has activity's.
    let tables = VIEWS.iter().map(|v| (v, v.fill)).chain(
        [fill_no_pr as fn(&mut Harness, &[u64]), fill_red]
            .into_iter()
            .flat_map(|fill| {
                VIEWS
                    .iter()
                    .filter(|v| v.name == "landed")
                    .map(move |v| (v, fill))
            }),
    );
    for (v, fill) in tables {
        let name = match v.name {
            "health" => "landed",
            "by PR" => "activity",
            "run jobs" => "runs",
            name => name,
        };
        let mut h = filled(v, &items());
        fill(&mut h, &items());
        put(&mut h, MIDDLE);
        for (letter, label) in letters_of(&h) {
            let exception = (name, letter, label);
            if LETTER_EXCEPTIONS.contains(&exception) {
                used.insert(exception);
                continue;
            }
            let means = LETTERS.iter().find(|(c, _)| *c == letter);
            if !means.is_some_and(|(_, labels)| labels.contains(&label)) {
                wrong.push(format!("{}: {letter} is {label:?}", v.name));
            }
        }
    }
    for e in LETTER_EXCEPTIONS {
        if !used.contains(e) {
            wrong.push(format!("{e:?}: no such key now; take it out"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Bytes that reach the terminal.
#[derive(Clone, Default)]
struct Sent(std::rc::Rc<std::cell::RefCell<Vec<u8>>>);

impl std::io::Write for Sent {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A frame that changes a cell reaches the terminal, in every view and
/// after each kind of update; one that changes none does not (doc 56).
#[test]
fn every_change_reaches_the_terminal_and_nothing_else_does() {
    use gic_core::session::Update;
    use ratatui::backend::CrosstermBackend;
    use ratatui::buffer::Buffer;
    use ratatui::layout::Rect;
    use ratatui::{Terminal, TerminalOptions, Viewport};
    type Step = (&'static str, fn(&View, &mut Harness));
    let steps: [Step; 14] = [
        ("the first frame", |_, _| {}),
        ("rows", |v, h| (v.fill)(h, &items())),
        ("the same rows", |v, h| (v.fill)(h, &items())),
        ("other rows", |v, h| (v.fill)(h, &items()[..40])),
        ("a key", |_, h| h.press(KeyCode::Char('j'))),
        ("a sync starts", |_, h| {
            h.app.update(&Update::Syncing(true));
        }),
        ("a sync ends", |_, h| {
            h.app.update(&Update::Syncing(false));
        }),
        ("events", |_, h| h.app.update(&Update::EventsChanged)),
        ("a preview refresh", |_, h| {
            let id = with_detail(MIN).summary.id;
            h.app.update(&Update::PreviewRefresh {
                want: gic_core::cache::PrefetchWant::Id(id),
                error: None,
            });
        }),
        ("a failed read", |v, h| fail_read(v, h)),
        ("a hold", |v, h| {
            hold(v, h);
        }),
        ("a minute", |_, h| h.app.set_now(NOW + MIN)),
        ("a day", |_, h| h.app.set_now(NOW + DAY)),
        ("light", |_, h| {
            let light = gic_tui::theme::Background::Light;
            h.app.set_background(Some(light), None);
        }),
    ];
    let (mut sent_frames, mut kept_back) = (0, 0);
    for v in VIEWS {
        for size in [(80, 24), (120, 35)] {
            let mut h = (v.open)();
            let sent = Sent::default();
            let viewport = Viewport::Fixed(Rect::new(0, 0, size.0, size.1));
            let mut term = Terminal::with_options(
                CrosstermBackend::new(gic_tui::terminal::Out::new(sent.clone())),
                TerminalOptions { viewport },
            )
            .unwrap();
            // What the terminal shows.
            let mut screen = Buffer::empty(Rect::new(0, 0, size.0, size.1));
            for (what, step) in &steps {
                step(v, &mut h);
                let _ = commands_of(&mut h);
                // The second frame of a step changes nothing.
                for again in [false, true] {
                    sent.0.borrow_mut().clear();
                    let mut drawn = Buffer::default();
                    gic_tui::terminal::draw_synced(&mut term, |f| {
                        h.app.render_linked(f);
                        drawn = f.buffer_mut().clone();
                    })
                    .unwrap();
                    let changed = !screen.diff(&drawn).is_empty();
                    let wrote = !sent.0.borrow().is_empty();
                    let at = format!("{} at {size:?}, {what}, again: {again}", v.name);
                    assert!(wrote || !changed, "{at}: a change was kept back");
                    // The first frame hides the cursor, and a key can move it.
                    if !matches!(*what, "the first frame" | "a key") || again {
                        assert!(changed || !wrote, "{at}: nothing changed");
                    }
                    if wrote {
                        sent_frames += 1;
                    } else {
                        kept_back += 1;
                    }
                    screen = drawn;
                }
            }
        }
    }
    assert!(
        sent_frames > 100 && kept_back > 100,
        "{sent_frames} {kept_back}"
    );
}
