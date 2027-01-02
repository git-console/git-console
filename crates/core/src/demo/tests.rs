use std::sync::Arc;

use gic_proto::{Host, PrId, PrRef};

use super::*;
use crate::landed::PrLink;
use crate::review::{Write, WriteKind, WriteTarget};
use crate::session::PrNumber;

mod agree;

/// 2026-09-24T10:11:12Z.
const THEN: i64 = 1_790_244_672_000;
const DAY: i64 = 86_400_000;

fn updates(demo: &mut Demo, command: Command, now: i64) -> Vec<Update> {
    demo.answer(command, now).updates
}

/// The first update of an answer that must hold.
fn held(demo: &mut Demo, command: Command, now: i64) -> Update {
    let asked = format!("{command:?}");
    let answer = demo.answer(command, now);
    assert!(answer.held, "the world does not hold {asked}");
    answer
        .updates
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no answer to {asked}"))
}

/// Every PR the lists show, from the sections' tabs.
fn listed(demo: &mut Demo, now: i64) -> Vec<(PrId, PrRef)> {
    let mut prs: Vec<(PrId, PrRef)> = Vec::new();
    for tab in 0..sections().len() {
        match held(demo, Command::Show(tab), now) {
            Update::Section(view) => {
                assert_eq!(view.key, sections()[tab].key);
                // None of my PRs fails its checks: that tab is empty.
                assert_eq!(view.prs.is_empty(), tab == 2, "tab {tab}");
                prs.extend(view.prs.into_iter().map(|p| (p.id, p.pr_ref)));
            }
            other => panic!("tab {tab}: {other:?}"),
        }
    }
    held(demo, Command::Show(0), now);
    prs
}

/// What a visitor can ask for from the rows on screen, each with the
/// world's answer: every tab, each PR's view and preview, the queue,
/// the board, both feeds with each landing's runs, jobs and logs, the
/// search, each open PR's diff, history and compares, the overlap map, and
/// the issues with the Triage tab.
fn tour(mut demo: Demo, now: i64) -> Vec<Update> {
    let mut all = demo.start();
    let prs = listed(&mut demo, now);
    for tab in 0..sections().len() {
        all.extend(updates(&mut demo, Command::Show(tab), now));
    }
    for (id, pr_ref) in &prs {
        all.push(held(&mut demo, Command::Open(id.clone()), now));
        all.push(held(&mut demo, Command::Preview(id.clone()), now));
        let target = PrTarget::Ref {
            host: None,
            full_name: pr_ref.full_name.clone(),
            number: pr_ref.number,
        };
        all.push(held(&mut demo, Command::Find(target), now));
    }
    all.push(held(&mut demo, Command::Next { sync: false }, now));
    for days in crate::shipped::SINCE_DAYS {
        all.push(held(&mut demo, Command::Shipped { days, sync: false }, now));
    }
    all.push(held(&mut demo, Command::CiBoard, now));
    let activity = Command::Activity {
        filter: Default::default(),
        pinned: None,
    };
    let numbered = |repo: &str, number: u64| {
        Command::PreviewNumber(PrNumber {
            repo: repo.to_owned(),
            number,
        })
    };
    match held(&mut demo, activity, now) {
        Update::Activity(feed) => {
            assert!(!feed.rows.is_empty());
            for row in &feed.rows {
                if let Some(number) = row.pr {
                    all.push(held(&mut demo, numbered(&row.repo, number), now));
                }
            }
            all.push(Update::Activity(feed));
        }
        other => panic!("{other:?}"),
    }
    let landed = Command::Landed {
        filter: Default::default(),
        pinned: None,
    };
    match held(&mut demo, landed, now) {
        Update::Landed(feed) => {
            assert!(!feed.rows.is_empty());
            for row in &feed.rows {
                if let PrLink::Pr(number) = row.pr {
                    all.push(held(&mut demo, numbered(&row.repo, number), now));
                    // The PR's own view, with its body: a merged PR is
                    // in no section.
                    let target = PrTarget::Ref {
                        host: None,
                        full_name: row.repo.clone(),
                        number,
                    };
                    if let Update::Found { pr, .. } = held(&mut demo, Command::Find(target), now) {
                        all.push(held(&mut demo, Command::Open(pr.id.clone()), now));
                    }
                }
                let (repo, oid) = (row.repo.clone(), row.oid.clone());
                let runs = match held(&mut demo, Command::LandingRuns { repo, oid }, now) {
                    Update::LandingRuns(runs) => runs,
                    other => panic!("{other:?}"),
                };
                for run in &runs.runs {
                    let (repo, run_id) = (row.repo.clone(), run.run_id);
                    let jobs = match held(
                        &mut demo,
                        Command::RunJobs {
                            repo,
                            run_id,
                            attempt: 1,
                            open: true,
                        },
                        now,
                    ) {
                        Update::RunJobs { jobs, .. } => jobs,
                        other => panic!("{other:?}"),
                    };
                    for job in jobs.iter() {
                        // Only a failed job has a log in the world.
                        let (repo, job_id) = (row.repo.clone(), job.id);
                        all.extend(updates(&mut demo, Command::JobLog { repo, job_id }, now));
                    }
                    all.push(Update::RunJobs {
                        repo: row.repo.clone(),
                        run_id,
                        attempt: 1,
                        jobs,
                        list: crate::rerun::JobList::Final,
                    });
                }
                all.push(Update::LandingRuns(runs));
            }
            all.push(Update::Landed(feed));
        }
        other => panic!("{other:?}"),
    }
    let search = Command::Search {
        seq: 1,
        query: "lock".into(),
    };
    all.push(held(&mut demo, search, now));
    all.push(held(&mut demo, Command::Overlap(None), now));
    let open: std::collections::BTreeMap<u64, PrId> =
        prs.into_iter().map(|(id, _)| (id.number, id)).collect();
    for id in open.into_values() {
        all.extend(changes_of(&mut demo, id, now));
    }
    for tab in 0..=Tab::defaults().len() {
        let shown = updates(&mut demo, Command::IssueTab { tab, sync: false }, now);
        if let Some(Update::IssueTab { view, .. }) = shown.first() {
            for issue in &view.issues {
                let target = IssueTarget::Id(issue.id.clone());
                let open = Command::OpenIssue {
                    target,
                    refresh: false,
                };
                all.extend(updates(&mut demo, open, now));
                all.push(held(
                    &mut demo,
                    Command::IssuePreview(issue.id.clone()),
                    now,
                ));
            }
        }
        all.extend(shown);
    }
    all
}

/// What the diff, the x-ray and the compare show of one open PR.
fn changes_of(demo: &mut Demo, id: PrId, now: i64) -> Vec<Update> {
    let mut all = Vec::new();
    let shown = updates(demo, Command::OpenDiff(id.clone()), now);
    if let Some(Update::Diff { diff, .. }) = shown.first() {
        let colour = Command::Colour {
            id: id.clone(),
            paths: diff.diff.files.iter().map(|f| f.path.clone()).collect(),
            ahead: vec![],
        };
        all.push(held(demo, colour, now));
    }
    all.extend(shown);
    let xray = Command::Xray {
        id: id.clone(),
        refresh: false,
    };
    let Update::Xray { stored, .. } = held(demo, xray, now) else {
        panic!("no history of #{}", id.number);
    };
    for c in &stored.commits.as_ref().expect("its commits").commits {
        let ask = Command::CommitDiff {
            id: id.clone(),
            oid: Some(c.oid.clone()),
        };
        all.push(held(demo, ask, now));
    }
    let heads: Vec<String> = (stored.versions.iter())
        .flat_map(|v| v.versions.iter().filter_map(|v| v.head.clone()))
        .collect();
    for pair in heads.windows(2) {
        let (a, b) = (pair[0].clone(), pair[1].clone());
        let compare = Command::Compare {
            id: id.clone(),
            a: a.clone(),
            b: b.clone(),
            refresh: false,
        };
        let update = held(demo, compare, now);
        let Update::Compare {
            compare: Some(compare),
            ..
        } = &update
        else {
            panic!("{update:?}");
        };
        let paths: Vec<String> = compare.files.iter().map(|f| f.path.clone()).collect();
        all.push(update);
        let ask = Command::CompareDiff {
            id: id.clone(),
            a,
            b,
            paths,
            first: 0,
        };
        all.extend(updates(demo, ask, now));
    }
    all.push(Update::Xray {
        id,
        stored,
        reading: false,
        files_of: None,
    });
    all
}

/// Each run of 13 digits that stands alone: a time in milliseconds
/// (2001 to 2286). An object ID holds letters; a hash of a hunk is
/// longer.
fn times(text: &str) -> Vec<i64> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| w.len() == 13 && w.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|w| w.parse().ok())
        .collect()
}

/// Each `YYYY-MM-DDT` in `text`: the day of a time as the host writes
/// it.
fn days(text: &str) -> std::collections::BTreeSet<String> {
    let bytes = text.as_bytes();
    (0..bytes.len().saturating_sub(10))
        .filter(|&i| {
            bytes[i + 10] == b'T'
                && bytes[i..i + 10].iter().enumerate().all(|(n, b)| match n {
                    4 | 7 => *b == b'-',
                    _ => b.is_ascii_digit(),
                })
        })
        .map(|i| text[i..i + 10].to_owned())
        .collect()
}

/// The world's times move with now, when a run starts (the note on
/// fixtures with fixed times in the root `AGENTS.md`): the same world
/// 400 days later has every time 400 days later, and no day of the first
/// as text.
#[test]
fn every_time_of_the_world_moves_with_now() {
    for at in [Demo::film, Demo::live] {
        times_move(at);
    }
}

fn times_move(at: fn(i64) -> Demo) {
    let shift = 400 * DAY;
    let (then, later) = (
        format!("{:?}", tour(at(THEN), THEN)),
        format!("{:?}", tour(at(THEN + shift), THEN + shift)),
    );
    let (a, b) = (times(&then), times(&later));
    assert!(a.len() > 500, "{} times: the tour read nothing", a.len());
    assert_eq!(a.len(), b.len());
    for (a, b) in a.iter().zip(&b) {
        assert_eq!(b - a, shift, "{a} did not move with now");
    }
    let (a, b) = (days(&then), days(&later));
    assert!(a.len() > 3, "{a:?}");
    let fixed: Vec<&String> = a.intersection(&b).collect();
    assert!(fixed.is_empty(), "days that did not move: {fixed:?}");
    // Not in the future, and not older than the feeds reach. A
    // standing's `old_after_ms` is a limit, not an event: it can be
    // after now (#899). It moves with now, as above.
    let events: String = (then.split("old_after_ms: Some(").enumerate())
        .map(|(i, part)| match i {
            0 => part,
            _ => part.split_once(')').map_or("", |(_, rest)| rest),
        })
        .collect();
    for t in times(&events) {
        assert!(
            (THEN - 120 * DAY..=THEN).contains(&t),
            "{t} is not in the world's window"
        );
    }
}

/// The takes' guard, for every answer and not only for the films'
/// frames: no name or link the demo must never show.
#[test]
fn no_answer_holds_a_denied_text() {
    for update in tour(Demo::live(THEN), THEN) {
        let text = format!("{update:?}").to_lowercase();
        for denied in DENIED {
            assert!(
                !text.contains(denied),
                "a {} holds {denied:?}",
                update.kind()
            );
        }
    }
    assert!(!account().to_lowercase().contains(DENIED[1]));
}

fn foreign() -> (PrId, PrRef) {
    (
        PrId {
            host: Host::github_com(),
            repo_db_id: 999,
            number: 4812,
        },
        PrRef {
            host: Host::github_com(),
            full_name: "someone/else".into(),
            number: 4812,
        },
    )
}

/// What the world does not hold is answered with its failure and the
/// demo's words, never with a panic and never with an empty result.
#[test]
fn a_request_outside_the_world_says_so() {
    let mut demo = Demo::film(THEN);
    let (id, pr_ref) = foreign();
    let numbered = PrNumber {
        repo: pr_ref.full_name.clone(),
        number: 4812,
    };
    let asks = vec![
        Command::Open(id.clone()),
        Command::OpenDiff(id.clone()),
        Command::Find(PrTarget::Ref {
            host: None,
            full_name: pr_ref.full_name.clone(),
            number: 4812,
        }),
        Command::Find(PrTarget::Id(id.clone())),
        Command::FetchPreview(numbered),
        Command::Xray {
            id: id.clone(),
            refresh: false,
        },
        Command::LandingRuns {
            repo: world::full("api-gateway"),
            oid: "0".repeat(40),
        },
        Command::RunJobs {
            repo: world::full("api-gateway"),
            run_id: 1,
            attempt: 1,
            open: true,
        },
        Command::RunJobs {
            repo: world::full("api-gateway"),
            run_id: u64::MAX,
            attempt: 1,
            open: true,
        },
        Command::JobLog {
            repo: world::full("api-gateway"),
            job_id: 7,
        },
        Command::Search {
            seq: 3,
            query: "rustls".into(),
        },
        Command::Landed {
            filter: crate::landed::Filter {
                repo: Some("someone/else".into()),
                ..Default::default()
            },
            pinned: None,
        },
        // The demo keeps no last look.
        Command::Activity {
            filter: crate::events::Filter {
                since: crate::events::Since::LastLooked,
                ..Default::default()
            },
            pinned: None,
        },
        Command::OpenIssue {
            target: IssueTarget::Ref {
                host: None,
                full_name: world::full("api-gateway"),
                number: 1,
            },
            refresh: false,
        },
        Command::Overlap(Some("someone/else".into())),
        Command::Compare {
            id: id.clone(),
            a: "a".repeat(40),
            b: "b".repeat(40),
            refresh: false,
        },
        // The world holds no blame (NEX-234).
        Command::LineOrigin(Box::new(crate::xray::line::Ask {
            id: id.clone(),
            head: "a".repeat(40),
            base: "b".repeat(40),
            path: "src/lib.rs".into(),
            line: 1,
        })),
        Command::Doctor(crate::grammar::DoctorArgs {
            online: false,
            full: false,
            verify: false,
        }),
    ];
    for ask in asks {
        let asked = format!("{ask:?}");
        let answer = demo.answer(ask, THEN);
        assert!(!answer.held, "{asked}");
        let said = format!("{:?}", answer.updates);
        assert!(
            matches!(answer.updates.first(), Some(Update::PrMissing(_))) || said.contains(NOT_HELD),
            "{asked}: {said}"
        );
    }
    // A PR of another repo with a number of the world is not its PR.
    assert!(world::holds(&world::full("api-gateway"), 4812));
    assert!(!world::holds(&world::full("web-app"), 4812));
    assert!(!world::holds_id(&id));
}

/// No write leaves the demo, whatever the front-end sends: each is
/// answered as refused, with "nothing is sent".
#[test]
fn every_write_is_refused_and_says_nothing_is_sent() {
    let mut demo = Demo::film(THEN);
    let (id, pr_ref) = listed(&mut demo, THEN)
        .into_iter()
        .find(|(id, _)| id.number == 4812)
        .unwrap();
    let target = WriteTarget {
        pr: id.clone(),
        pr_ref: pr_ref.clone(),
        node_id: "PR_demo".into(),
        thread: None,
        place: None,
        seen_head: Some(world::head(4812)),
    };
    let plan = crate::viewed::Plan {
        pr: id.clone(),
        pr_ref,
        node_id: "PR_demo".into(),
        head_oid: world::head(4812),
        marks: vec![],
    };
    let writes = vec![
        Command::Write(Box::new(Write {
            target,
            kind: WriteKind::Approve,
            context: world::context(Time::film(THEN), 4812),
            body: None,
            spaces_replaced: 0,
            reviewer: None,
        })),
        Command::SendViewed(Box::new(plan.clone())),
        Command::PrepareViewed(Box::new(plan)),
        Command::PrepareRerun {
            pr: id,
            job_id: 72_100_011,
        },
        Command::TriagePrepare { only: None },
        Command::TriageSend {
            batch: Arc::new(crate::triage::Batch {
                read_at_ms: THEN,
                viewer: world::ME.into(),
                issues: vec![],
            }),
            held: vec![],
        },
    ];
    for write in writes {
        let asked = format!("{write:?}");
        let answer = demo.answer(write, THEN);
        assert!(!answer.held, "{asked}");
        assert_eq!(answer.updates.len(), 1, "{asked}");
        let refused = matches!(
            &answer.updates[0],
            Update::WriteFailed { message, unknown: false, refresh_failed: None, .. }
            | Update::ViewedRefused { message, .. }
            | Update::RerunRefused { message, .. }
            | Update::TriageRefused(message) if message == NO_WRITE
        );
        assert!(refused, "{asked}: {:?}", answer.updates);
    }
    // No browser, no clipboard, no config file.
    let page = crate::web::Page::Pr {
        repo: world::full("api-gateway"),
        number: 4812,
        files: false,
    };
    for (ask, said) in [
        (Command::Browse(page), NOT_HELD),
        (Command::CopyText("text".into()), NOT_HELD),
        (Command::SaveTheme(Default::default()), NOT_SAVED),
    ] {
        let asked = format!("{ask:?}");
        let answer = demo.answer(ask, THEN);
        let refused = matches!(
            answer.updates.as_slice(),
            [Update::BrowseFailed { message }
            | Update::CopyFailed { message }
            | Update::ThemeNotSaved { message }] if message == said
        );
        assert!(refused && !answer.held, "{asked}: {:?}", answer.updates);
    }
}

fn first_update_ms(update: &Update) -> i64 {
    match update {
        Update::Section(view) => view.prs[0].updated_at_ms,
        other => panic!("{other:?}"),
    }
}

/// A sync key reads the world again as it is now; any other answer
/// keeps the last read, so the list and a PR opened later agree. An
/// event keeps its time over both (#994).
#[test]
fn only_a_sync_reads_the_world_again() {
    let mut demo = Demo::film(THEN + 999);
    let start = demo.start();
    let (event, read) = (first_update_ms(&start[2]), synced_at(&start));
    assert_eq!(event % 1_000, 0, "a host's times are whole seconds");
    let hour = 3_600_000;
    let shown = updates(&mut demo, Command::Show(0), THEN + hour);
    assert_eq!(synced_at(&shown), read);
    let synced = updates(&mut demo, Command::Refresh, THEN + hour);
    assert!(matches!(synced[0], Update::Syncing(false)));
    assert_eq!(synced_at(&synced), read + hour);
    assert_eq!(first_update_ms(&synced[1]), event);
    let shown = updates(&mut demo, Command::Show(0), THEN + 2 * hour);
    assert_eq!(synced_at(&shown), read + hour);
    assert_eq!(first_update_ms(&shown[0]), event);
}

/// The live session's polls: each of the first five minutes, then every
/// five minutes of an hour.
fn polls() -> impl Iterator<Item = i64> {
    let poll = i64::try_from(POLL.as_millis()).unwrap();
    let five = 300_000;
    (1..=five / poll)
        .map(move |n| THEN + n * poll)
        .chain((2..=12).map(move |n| THEN + n * five))
}

/// #994: a poll that changed nothing is no news of a PR, by the rules of
/// the PR view: not between two reads (`changes::pr`), and not since a
/// visit (`seen::news`). Over an hour of polls, for each PR the world
/// lists and each that landed. A check that runs stays within its usual
/// time.
#[test]
fn a_poll_is_no_news_of_an_open_pr() {
    use crate::changes::{Merges, PrRead, pr as changed};
    let mut demo = Demo::live(THEN);
    let mut ids: Vec<PrId> = (listed(&mut demo, THEN).into_iter())
        .map(|(id, _)| id)
        .collect();
    ids.extend([4809, 4790, 9918].map(|n| world::pr(Time::live(THEN), n).id));
    ids.sort_by_key(|id| id.number);
    ids.dedup();
    assert_eq!(ids.len(), 14);
    let view = |updates: Vec<Update>| {
        (updates.into_iter())
            .find_map(|u| match u {
                Update::Pr(view) => Some(view),
                _ => None,
            })
            .expect("the open PR, read again")
    };
    let mut running = 0;
    for id in ids {
        let n = id.number;
        let mut demo = Demo::live(THEN);
        let mut old = view(updates(&mut demo, Command::Open(id), THEN));
        let visit = crate::seen::Opened {
            at_ms: THEN,
            data_ms: crate::seen::data_of(old.detail.as_ref().unwrap()),
            head: None,
        };
        for now in polls() {
            let new = view(demo.poll(now));
            fn read(v: &crate::cache::PrView) -> PrRead<'_> {
                PrRead {
                    pr: &v.summary,
                    detail: v.detail.as_ref(),
                    landing: v.landing.as_ref(),
                }
            }
            let facts = changed(read(&old), read(&new), now, &mut Merges::default());
            assert_eq!(facts, [], "#{n} after {} s", (now - THEN) / 1_000);
            let detail = new.detail.as_ref().unwrap();
            let news = crate::seen::news(&visit, detail, Some(world::ME));
            assert_eq!(news, Default::default(), "#{n} since a visit");
            for c in detail.checks.iter().filter(|c| c.conclusion.is_none()) {
                running += 1;
                let left = crate::time_left::of_check(detail, crate::checks::outcome(c), c);
                assert!(
                    matches!(left, crate::time_left::Left::Usual(u) if !u.longer()),
                    "{} of #{n}: {left:?}",
                    c.name
                );
            }
            old = new;
        }
    }
    assert!(running > 0, "no check runs: nothing was tried");
}

/// #994: the same for the rows: the sections, `:next`, and the feeds.
/// What is new in activity since my last look stays what it was.
#[test]
fn a_poll_is_no_news_of_the_rows() {
    use crate::cache::PrSummary;
    use crate::changes::{self, Merges};
    let mut demo = Demo::live(THEN);
    let activity = || Command::Activity {
        filter: Default::default(),
        pinned: None,
    };
    let landed = || Command::Landed {
        filter: Default::default(),
        pinned: None,
    };
    let events = |demo: &mut Demo, now: i64| match held(demo, activity(), now) {
        Update::Activity(feed) => (feed.rows.into_iter())
            .map(|r| (r.event.key, r.event.occurred_at_ms, r.new))
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    let landings = |demo: &mut Demo, now: i64| match held(demo, landed(), now) {
        Update::Landed(feed) => feed.rows,
        other => panic!("{other:?}"),
    };
    let rows = |updates: &[Update]| -> [Vec<PrSummary>; 2] {
        let section = updates.iter().find_map(|u| match u {
            Update::Section(view) => Some(view.prs.clone()),
            _ => None,
        });
        let next = updates.iter().find_map(|u| match u {
            Update::Next { shown, .. } => {
                Some(shown.queue.rows.iter().map(|r| r.pr.clone()).collect())
            }
            _ => None,
        });
        [section.expect("the section"), next.expect("the queue")]
    };
    let mut first = demo.start();
    first.extend(updates(&mut demo, Command::Next { sync: false }, THEN));
    let mut old = rows(&first);
    let seen = events(&mut demo, THEN);
    let new = seen.iter().filter(|(.., new)| *new).count();
    assert!(
        new > 0 && new < seen.len(),
        "some events are new to me: {new}"
    );
    let mut old_landings = landings(&mut demo, THEN);
    for now in polls() {
        let read = rows(&demo.poll(now));
        for (a, b) in old.iter().zip(&read) {
            assert_eq!(changes::of(a, b, now, &mut Merges::default()), []);
            let times = |rows: &[PrSummary]| -> Vec<(PrId, i64)> {
                (rows.iter())
                    .map(|p| (p.id.clone(), p.updated_at_ms))
                    .collect()
            };
            assert_eq!(times(a), times(b));
        }
        old = read;
        assert_eq!(events(&mut demo, now), seen);
        let rows = landings(&mut demo, now);
        assert_eq!(changes::landed(&old_landings, &rows, now), []);
        assert_eq!(rows.len(), old_landings.len());
        old_landings = rows;
    }
}

/// A demo left open for days still answers: the feeds' windows move with
/// now, and what is older than a window leaves it, as on a host.
#[test]
fn a_run_of_days_still_answers() {
    let mut demo = Demo::live(THEN);
    updates(&mut demo, Command::CiBoard, THEN);
    updates(&mut demo, Command::Next { sync: false }, THEN);
    for (hours, landings) in [(3, 11), (12, 9), (30, 0), (24 * 9, 0)] {
        let now = THEN + hours * 3_600_000;
        demo.poll(now);
        let Update::Landed(feed) = held(
            &mut demo,
            Command::Landed {
                filter: Default::default(),
                pinned: None,
            },
            now,
        ) else {
            panic!("no landed feed");
        };
        assert!(feed.rows.iter().all(|r| r.landed_at_ms >= now - DAY));
        assert_eq!(feed.rows.len(), landings, "{hours} h");
        let Update::Activity(feed) = held(
            &mut demo,
            Command::Activity {
                filter: Default::default(),
                pinned: None,
            },
            now,
        ) else {
            panic!("no activity feed");
        };
        assert!(
            (feed.rows.iter()).all(|r| r.event.occurred_at_ms >= now - 7 * DAY),
            "{hours} h"
        );
    }
}

fn synced_at(updates: &[Update]) -> i64 {
    updates
        .iter()
        .find_map(|u| match u {
            Update::Section(view) => view.sync.as_ref()?.last_synced_at_ms,
            _ => None,
        })
        .expect("a section with its sync")
}

/// A view calls data stale after two missed polls. The demo's session
/// polls its world: the section and what the views on screen read last
/// come again, read at the poll. The films' moment keeps its ages.
#[test]
fn a_poll_reads_again_what_is_on_screen() {
    let mut demo = Demo::live(THEN);
    assert_eq!(synced_at(&demo.start()), THEN);
    assert_eq!(synced_at(&Demo::film(THEN).start()), THEN - 60_000);
    let (id, _) = listed(&mut demo, THEN).remove(0);
    held(&mut demo, Command::Open(id.clone()), THEN);
    held(&mut demo, Command::CiBoard, THEN);
    let later = THEN + i64::try_from(POLL.as_millis()).unwrap();
    let polled = demo.poll(later);
    assert_eq!(synced_at(&polled), later);
    let pr_again = |updates: &[Update]| {
        updates
            .iter()
            .any(|u| matches!(u, Update::Pr(pr) if pr.summary.id == id))
    };
    assert!(pr_again(&polled));
    assert!(polled.iter().any(|u| matches!(u, Update::CiBoard(_))));
    assert!(polled.iter().any(|u| matches!(u, Update::EventsChanged)));
    assert!(!polled.iter().any(|u| matches!(u, Update::Next { .. })));
    // The PR view closed: its PR is read no more.
    demo.answer(Command::Close, later);
    assert!(!pr_again(&demo.poll(later)));
}

/// A snooze in `:next` holds for the run: the PR moves to the snoozed
/// rows and back.
#[test]
fn a_snooze_holds_until_it_is_taken_back() {
    let mut demo = Demo::film(THEN);
    let shown = |update: Update| match update {
        Update::Next { shown, .. } => (
            shown
                .queue
                .rows
                .iter()
                .map(|r| r.pr.id.clone())
                .collect::<Vec<_>>(),
            shown
                .snoozed
                .iter()
                .map(|r| r.pr.id.number)
                .collect::<Vec<_>>(),
        ),
        other => panic!("{other:?}"),
    };
    let (rows, snoozed) = shown(held(&mut demo, Command::Next { sync: false }, THEN));
    assert_eq!(snoozed, world::SNOOZED);
    let id = rows[0].clone();
    let snooze = Command::Snooze {
        id: id.clone(),
        fingerprint: Some("f".into()),
    };
    let (rows, snoozed) = shown(held(&mut demo, snooze, THEN));
    assert!(!rows.contains(&id) && snoozed.contains(&id.number));
    let wake = Command::Snooze {
        id: id.clone(),
        fingerprint: None,
    };
    let (rows, snoozed) = shown(held(&mut demo, wake, THEN));
    assert!(rows.contains(&id) && !snoozed.contains(&id.number));
}

/// A first look at `:next` reads no `?` in WAIT: every row that waits
/// on me says since when (NEX-227). #1204 is asked again after its
/// pushes; #4812 stays the oldest, the row the films open.
#[test]
fn every_row_that_waits_on_me_says_since_when() {
    let mut demo = Demo::film(THEN);
    let Update::Next { shown, .. } = held(&mut demo, Command::Next { sync: false }, THEN) else {
        panic!("no queue");
    };
    let rows = &shown.queue.rows;
    for r in rows
        .iter()
        .filter(|r| r.lane() == crate::next::Lane::WaitingOnMe)
    {
        assert!(
            r.waits_since_ms().is_some(),
            "#{} waits since ?",
            r.pr.id.number
        );
    }
    assert_eq!(rows[0].pr.id.number, 4812);
}

/// NEX-438: what the demo follows and left its path is in YOUR MOVE, by
/// the real rule: #4790 turned main red, and #4809 (mine) failed on a red
/// main. Muted with `*`, #4809 leaves the queue at once. The films
/// (`docs/demo/films.js`) tell the same story.
#[test]
fn the_queue_holds_what_is_followed_off_track() {
    use crate::next::{Lane, Reason};
    let mut demo = Demo::film(THEN);
    let moves = |updates: Vec<Update>| {
        let shown = (updates.into_iter())
            .find_map(|u| match u {
                Update::Next { shown, .. } => Some(shown),
                _ => None,
            })
            .expect("the queue");
        (shown.queue.rows.iter())
            .filter(|r| r.lane() == Lane::YourMove)
            .map(|r| (r.pr.id.number, r.reasons.iter().map(Reason::code).collect()))
            .collect::<Vec<(u64, Vec<&str>)>>()
    };
    let next = updates(&mut demo, Command::Next { sync: false }, THEN);
    assert_eq!(
        moves(next),
        [
            (9935, vec!["changes_requested_on_mine"]),
            (4790, vec!["main_red_since"]),
            (4809, vec!["main_failing"]),
        ]
    );
    let key = crate::follows::Key::Pr(world::pr(Time::live(THEN), 4809).id);
    let muted = moves(updates(&mut demo, Command::Follow { key }, THEN));
    assert!(muted.iter().all(|(n, _)| *n != 4809), "{muted:?}");
}

/// The queue and Following say the same time for changes
/// requested on my PR.
#[test]
fn the_queue_and_following_agree_since_when_changes_are_requested() {
    let mut demo = Demo::film(THEN);
    let next = updates(&mut demo, Command::Next { sync: false }, THEN);
    let queue = (next.iter()).find_map(|u| match u {
        Update::Next { shown, .. } => (shown.queue.rows.iter())
            .find(|r| r.pr.id.number == 9935)
            .and_then(|r| r.waits_since_ms()),
        _ => None,
    });
    let following = crate::standing::of_view(&world::pr_view(Time::live(THEN), 9935), THEN);
    assert!(queue.is_some());
    assert_eq!(following.since_ms, queue);
}

/// NEX-440: Shipped's census comes with the queue, so its tab shows a
/// count from the first frame, in each window. Its story, by Shipped's
/// own rules: of my four merged PRs two are released and two are not,
/// and one of those is off track.
#[test]
fn the_census_tells_what_came_of_my_prs() {
    use crate::shipped::{Outcome, SINCE_DAYS, Word, counts, groups};
    use crate::standing::{Off, Track};
    let mut demo = Demo::film(THEN);
    let came = updates(&mut demo, Command::Next { sync: false }, THEN);
    for window in SINCE_DAYS {
        let census = (came.iter())
            .find_map(|u| match u {
                Update::Shipped { census, days, .. } if *days == window => census.as_ref(),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no census of {window} days with the queue"));
        assert_eq!(census.days, window);
        assert!(census.searches.iter().all(crate::shipped::Search::complete));
        let rows: Vec<_> = census.rows.iter().collect();
        let n: std::collections::HashMap<Word, usize> = (counts(&rows).into_iter())
            .map(|(word, rows)| (word, rows.len()))
            .collect();
        assert_eq!((n[&Word::Opened], n[&Word::Merged]), (8, 4));
        assert_eq!((n[&Word::Released], n[&Word::NotSeenInRelease]), (2, 2));
        assert_eq!((n[&Word::Open], n[&Word::WaitingOnYou]), (4, 1));
        // Nothing of it is not known.
        assert_eq!(
            (n[&Word::ReleaseNotKnown], n[&Word::WaitingNotKnown]),
            (0, 0)
        );
        let by: Vec<_> = rows.iter().map(|r| (r.id.number, *r)).collect();
        let not_released = (groups(&by).into_iter())
            .find_map(|(o, rows)| (o == Outcome::NotSeenInRelease).then_some(rows));
        assert_eq!(not_released, Some(vec![4809, 1207]));
        let track = |n: u64| {
            let row = rows.iter().find(|r| r.id.number == n).unwrap();
            row.standing.as_ref().map(|s| s.track.clone())
        };
        assert_eq!(track(4809), Some(Track::Off(Off::MainFailing)));
        assert_eq!(track(1207), Some(Track::On));
    }
}

/// Following and Shipped say the same of each of my PRs: both read it
/// from its view.
#[test]
fn following_and_shipped_agree_on_my_prs() {
    let demo = Demo::film(THEN);
    let followed = (demo.start().into_iter())
        .find_map(|u| match u {
            Update::Followed(view) => Some(view),
            _ => None,
        })
        .expect("what is followed");
    let census = world::census(Time::film(THEN), crate::shipped::DEFAULT_DAYS);
    for row in &census.rows {
        let same = (followed.rows.iter())
            .find(|f| f.number() == row.id.number)
            .unwrap_or_else(|| panic!("#{} is not followed", row.id.number));
        assert_eq!(same.standing, row.standing, "#{}", row.id.number);
        assert_eq!(same.title(), row.title.as_deref());
    }
}

/// The session answers through the channel, in order, and ends when
/// the front-end goes.
#[tokio::test]
async fn the_session_answers_until_the_front_end_goes() {
    let (commands_tx, commands_rx) = mpsc::channel(4);
    let (updates_tx, mut updates_rx) = mpsc::channel(64);
    let session = tokio::spawn(run(commands_rx, updates_tx, || THEN));
    let label = match updates_rx.recv().await {
        Some(Update::Account { label, previous }) => {
            assert_eq!(previous, None);
            label
        }
        other => panic!("{other:?}"),
    };
    assert_eq!(label, "ana-oc@github.com");
    commands_tx.send(Command::CiBoard).await.unwrap();
    loop {
        match updates_rx.recv().await {
            Some(Update::CiBoard(board)) => {
                assert!(!board.red.is_empty());
                break;
            }
            Some(_) => {}
            None => panic!("the session ended before it answered"),
        }
    }
    drop(commands_tx);
    session.await.unwrap();
}

/// NEX-438: `*` in the demo follows, mutes and drops for this run, by the
/// real rule (`follows::after_toggle`): `FollowChanged`, then Following.
#[test]
fn the_demo_keeps_a_follow_for_its_run() {
    use crate::follows::{How, Key};
    use crate::standing::Follow;
    let mut demo = Demo::film(THEN);
    let follow = |demo: &mut Demo, n: u64| {
        let id = world::pr(Time::film(THEN), n).id;
        let answer = demo.answer(Command::Follow { key: Key::Pr(id) }, THEN);
        let [
            Update::FollowChanged { how, mine, .. },
            Update::Followed(view),
        ] = &answer.updates[..]
        else {
            panic!("{:?}", answer.updates);
        };
        let rows = (view.rows.iter())
            .map(|r| (r.number(), r.follow))
            .collect::<std::collections::BTreeMap<_, _>>();
        (*how, *mine, rows)
    };
    // Another's PR, not followed when the demo starts.
    let (how, mine, rows) = follow(&mut demo, 1204);
    assert_eq!(
        (how, mine, rows.get(&1204)),
        (Some(How::Follow), false, Some(&Follow::Chosen))
    );
    let (how, _, rows) = follow(&mut demo, 1204);
    assert_eq!((how, rows.get(&1204)), (None, None));
    // Mine: muted, and followed again.
    let (how, mine, rows) = follow(&mut demo, 4815);
    assert_eq!(
        (how, mine, rows.get(&4815)),
        (Some(How::Mute), true, Some(&Follow::Muted))
    );
    let (how, _, rows) = follow(&mut demo, 4815);
    assert_eq!((how, rows.get(&4815)), (None, Some(&Follow::Auto)));
    // The others the demo follows from its start.
    assert_eq!(rows.get(&9914), Some(&Follow::Chosen));
}

/// The x-ray opened from a row of the queue has no PR view under it: the
/// answer brings the PR, as the session's does, or every thread of it
/// reads "not read".
#[test]
fn the_xray_comes_with_its_pr() {
    let mut demo = Demo::live(THEN);
    let (id, _) = (listed(&mut demo, THEN).into_iter())
        .find(|(id, _)| id.number == 4812)
        .expect("#4812");
    let shown = updates(&mut demo, Command::Xray { id, refresh: false }, THEN);
    let pr = shown.iter().find_map(|u| match u {
        Update::Pr(pr) => Some(pr),
        _ => None,
    });
    let threads = pr
        .and_then(|pr| pr.detail.as_ref())
        .map(|d| d.threads.len());
    assert_eq!(threads, Some(3), "{shown:?}");
}
