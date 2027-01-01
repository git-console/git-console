use std::cell::RefCell;

use gic_proto::Host;

use super::*;
use crate::standing::{MainCi, Standing};

const DAY: i64 = 86_400_000;
const NOW: i64 = 1_800_000_000_123;

fn pr(repo: u64, number: u64, state: PrState) -> CensusPr {
    CensusPr {
        repo: RepoRecord {
            db_id: repo,
            node_id: format!("R_{repo}"),
            full_name: format!("org/repo{repo}"),
            is_private: false,
        },
        number,
        node_id: format!("PR_{repo}_{number}"),
        url: format!("https://github.com/org/repo{repo}/pull/{number}"),
        state,
        is_draft: false,
        created_at_ms: NOW - DAY,
        merged_at_ms: (state == PrState::Merged).then_some(NOW - 1_000),
        closed_at_ms: (state != PrState::Open).then_some(NOW - 1_000),
        head_ref: Some(format!("codex/fix-{number}")),
        base_ref: Some("main".into()),
        merge_oid: None,
        labels: vec!["agent".into()],
        labels_whole: true,
    }
}

fn page(prs: Vec<CensusPr>, count: u64) -> CensusPage {
    CensusPage {
        prs,
        count,
        hidden: 0,
        next: None,
    }
}

/// The window is whole seconds up to now, and `--since` takes only the
/// three windows.
#[test]
fn the_window_and_since() {
    assert_eq!(
        window(7, NOW),
        (1_800_000_000_000 - 7 * DAY, 1_800_000_000_000)
    );
    assert_eq!(parse_since("30d"), Ok(30));
    for bad in ["30", "31d", "0d", "d", "-7d", "7 d", ""] {
        assert!(parse_since(bad).is_err(), "{bad}");
    }
}

/// A search pages until GitHub says there is no next page; a slice of
/// more than 1,000 is read in two halves that do not overlap; the halves'
/// counts add up; a PR that two pages list counts once.
#[test]
fn a_big_window_is_read_in_halves_and_pages() {
    let asked = RefCell::new(Vec::new());
    let (from, to) = window(90, NOW);
    let mid = from + (to - from) / 2_000 * 1_000;
    let census = futures_lite_block(read_with(
        |kind, a, b, after: Option<String>| {
            asked.borrow_mut().push((kind, a, b, after.clone()));
            let answer = match (kind, a == from && b == to, after.as_deref()) {
                (Kind::Created, true, _) => page(vec![], 1_400),
                (Kind::Created, false, None) if a == from => CensusPage {
                    next: Some("p2".into()),
                    ..page(vec![pr(1, 1, PrState::Open)], 700)
                },
                // The next page lists PR 1 again, and one more.
                (Kind::Created, false, Some("p2")) => {
                    page(vec![pr(1, 1, PrState::Open), pr(1, 2, PrState::Open)], 700)
                }
                (Kind::Created, false, None) => page(vec![pr(1, 3, PrState::Merged)], 700),
                _ => page(vec![], 0),
            };
            async move { Ok(answer) }
        },
        90,
        NOW,
    ))
    .unwrap();
    let created = &census.kinds[2];
    assert_eq!(created.kind, Kind::Created);
    assert_eq!(created.total, 1_400);
    let numbers: Vec<u64> = created.prs.iter().map(|p| p.number).collect();
    assert_eq!(numbers, [3, 1, 2], "the newer half first, each PR once");
    assert!(!created.complete(), "3 rows of 1,400");
    let halves: Vec<(i64, i64)> = asked
        .borrow()
        .iter()
        .filter(|(k, _, _, after)| *k == Kind::Created && after.is_none())
        .map(|(_, a, b, _)| (*a, *b))
        .collect();
    assert_eq!(halves, [(from, to), (mid, to), (from, mid - 1_000)]);
    assert!(census.kinds[0].complete() && census.kinds[1].complete());
}

/// A hidden row makes a search incomplete even when the rows equal the
/// count; a failed page fails the whole read.
#[test]
fn a_hidden_row_or_a_failed_page() {
    let census = futures_lite_block(read_with(
        |kind, _, _, _| {
            let answer = match kind {
                Kind::Merged => CensusPage {
                    hidden: 1,
                    ..page(vec![pr(1, 1, PrState::Merged)], 1)
                },
                _ => page(vec![], 0),
            };
            async move { Ok(answer) }
        },
        7,
        NOW,
    ))
    .unwrap();
    assert!(!census.kinds[0].complete());
    let failed = futures_lite_block(read_with(
        |kind, _, _, _| async move {
            match kind {
                Kind::Closed => Err(Error::RateLimited {
                    host: "github.com".into(),
                    retry_after_secs: 30,
                }),
                _ => Ok(page(vec![], 0)),
            }
        },
        7,
        NOW,
    ));
    assert!(matches!(failed, Err(Error::RateLimited { .. })));
}

fn standing(stage: Stage, track: Track) -> Standing {
    Standing {
        stage,
        track,
        ci: MainCi::NotKnown,
        ci_unknown: None,
        since_ms: None,
        as_of_ms: None,
        old_ms: None,
        old_after_ms: None,
        release: None,
        via: None,
        prerelease: None,
    }
}

fn row(pr: CensusPr, listed: Listed, standing: Option<Standing>) -> Row {
    Row {
        id: PrId {
            host: Host::github_com(),
            repo_db_id: pr.repo.db_id,
            number: pr.number,
        },
        pr,
        listed,
        standing,
        release_unknown: false,
        title: None,
        open_row: None,
    }
}

const MERGED: Listed = Listed {
    merged: true,
    closed: false,
    created: false,
    open_before: false,
};
const CREATED: Listed = Listed {
    merged: false,
    closed: false,
    created: true,
    open_before: false,
};

/// Each standing of a merged PR is in exactly one part of `merged`, so
/// the parts add up; a revert is said apart; not known is its own count,
/// never released or not released. An open PR waits on me only for a
/// reason that is mine; not known is its own count.
#[test]
fn every_row_is_counted_once_and_not_known_apart() {
    use Word::*;
    let m = |n, s: Option<Standing>| row(pr(1, n, PrState::Merged), MERGED, s);
    let o = |n, s: Option<Standing>| row(pr(1, n, PrState::Open), CREATED, s);
    let cases: Vec<(Row, Vec<Word>)> = vec![
        (
            m(1, Some(standing(Stage::Released, Track::On))),
            vec![Merged, Released],
        ),
        (
            m(
                2,
                Some(standing(
                    Stage::Released,
                    Track::Off(Off::Reverted(Some(9))),
                )),
            ),
            vec![Merged, Released, Reverted],
        ),
        (
            m(
                3,
                Some(standing(
                    Stage::Released,
                    Track::Unknown(Unknown::RevertNotKnown),
                )),
            ),
            vec![Merged, Released, RevertNotKnown],
        ),
        (
            m(4, Some(standing(Stage::Unreleased, Track::On))),
            vec![Merged, NotSeenInRelease],
        ),
        (
            m(
                5,
                Some(standing(Stage::Unreleased, Track::Off(Off::Reverted(None)))),
            ),
            vec![Merged, NotSeenInRelease, Reverted],
        ),
        (
            m(
                6,
                Some(standing(
                    Stage::Unreleased,
                    Track::Unknown(Unknown::ReleaseNotKnown),
                )),
            ),
            vec![Merged, ReleaseNotKnown],
        ),
        (
            m(7, Some(standing(Stage::Landed, Track::On))),
            vec![Merged, NotSeenInRelease],
        ),
        (
            m(
                8,
                Some(standing(Stage::MainCi, Track::Unknown(Unknown::NotSynced))),
            ),
            vec![Merged, ReleaseNotKnown],
        ),
        (
            m(9, Some(standing(Stage::MergedElsewhere, Track::On))),
            vec![Merged, MergedElsewhere],
        ),
        (m(10, None), vec![Merged, ReleaseNotKnown]),
        // #904: a prerelease is no release; old facts as "not released".
        (
            m(20, Some(standing(Stage::Prereleased, Track::On))),
            vec![Merged, Prereleased],
        ),
        (
            m(
                21,
                Some(standing(
                    Stage::Prereleased,
                    Track::Off(Off::Reverted(None)),
                )),
            ),
            vec![Merged, Prereleased, Reverted],
        ),
        (
            m(
                22,
                Some(standing(
                    Stage::Prereleased,
                    Track::Unknown(Unknown::ReleaseNotKnown),
                )),
            ),
            vec![Merged, ReleaseNotKnown],
        ),
        (
            m(
                23,
                Some(Standing {
                    old_ms: Some(1),
                    ..standing(Stage::Prereleased, Track::On)
                }),
            ),
            vec![Merged, ReleaseNotKnown],
        ),
        // Old Landed facts (review of #854): a release can have come since.
        (
            m(
                18,
                Some(Standing {
                    old_ms: Some(1),
                    ..standing(Stage::Unreleased, Track::On)
                }),
            ),
            vec![Merged, ReleaseNotKnown],
        ),
        // A release that holds it stays released, old or not.
        (
            m(
                19,
                Some(Standing {
                    old_ms: Some(1),
                    ..standing(Stage::Released, Track::On)
                }),
            ),
            vec![Merged, Released],
        ),
        (
            o(
                11,
                Some(standing(
                    Stage::Review,
                    Track::Off(Off::ChecksFail(Some(2))),
                )),
            ),
            vec![Opened, Open, WaitingOnYou],
        ),
        (
            o(12, Some(standing(Stage::Review, Track::Off(Off::Conflict)))),
            vec![Opened, Open, WaitingOnYou],
        ),
        (
            o(13, Some(standing(Stage::Review, Track::On))),
            vec![Opened, Open],
        ),
        (
            o(
                14,
                Some(standing(Stage::Review, Track::Unknown(Unknown::NotRead))),
            ),
            vec![Opened, Open, WaitingNotKnown],
        ),
        (o(15, None), vec![Opened, Open, WaitingNotKnown]),
        (
            row(
                pr(1, 16, PrState::Closed),
                Listed {
                    closed: true,
                    created: true,
                    merged: false,
                    open_before: false,
                },
                None,
            ),
            vec![Opened, Closed],
        ),
        // Opened in the window and merged since: both.
        (
            row(
                pr(1, 17, PrState::Merged),
                Listed {
                    merged: true,
                    created: true,
                    closed: false,
                    open_before: false,
                },
                Some(standing(Stage::Released, Track::On)),
            ),
            vec![Opened, Merged, Released],
        ),
    ];
    for (r, want) in &cases {
        assert_eq!(&words(r), want, "#{}", r.pr.number);
    }
    let rows: Vec<&Row> = cases.iter().map(|(r, _)| r).collect();
    let counted = counts(&rows);
    let n = |w: Word| counted.iter().find(|(x, _)| *x == w).unwrap().1.len();
    assert_eq!(
        n(Merged),
        n(Released)
            + n(Prereleased)
            + n(NotSeenInRelease)
            + n(MergedElsewhere)
            + n(ReleaseNotKnown)
    );
    assert_eq!(n(Open), 5);
    assert_eq!(
        counted.iter().map(|(w, _)| *w).collect::<Vec<_>>(),
        Word::ALL,
        "the order is fixed"
    );
    // JSON is additive only: a word added later goes last, so a consumer
    // that reads the counts by place still reads the same ones (review of
    // #924, `docs/specs/cli.md`).
    assert_eq!(
        Word::ALL.map(Word::as_str),
        [
            "opened",
            "merged",
            "released",
            "reverted",
            "revert_not_known",
            "not_seen_in_release",
            "merged_elsewhere",
            "release_not_known",
            "closed",
            "open",
            "waiting_on_you",
            "waiting_not_known",
            "open_before",
            "waiting_on_you_before",
            "waiting_not_known_before",
            "prereleased",
        ]
    );
}

/// The filters: repo and label in any case, the head branch by its start.
/// A row with no head branch name is not known to match a prefix, and a
/// row whose labels were not read whole is not known to lack a label:
/// not known, never a miss. A known miss of another filter still decides.
/// The Shipped tab (NEX-440): each row is in one group, in the tab's
/// order (releases by repo and tag, then what is not released, not
/// known, open by its wait, closed, and what a search did not place);
/// the groups add up to the rows. The header says the md's counts with
/// arrows, and how much was read.
#[test]
fn the_tab_groups_each_row_once_and_says_its_counts() {
    let released = |n, tag: &str| {
        let mut s = standing(Stage::Released, Track::On);
        s.release = Some(tag.into());
        row(pr(1, n, PrState::Merged), MERGED, Some(s))
    };
    let off = |o| Some(standing(Stage::Review, Track::Off(o)));
    let before = Listed {
        open_before: true,
        ..Listed::default()
    };
    let mut draft = row(pr(1, 14, PrState::Open), CREATED, off(Off::Conflict));
    draft.pr.is_draft = true;
    let mut older = released(2, "v2.4.0");
    older.pr.merged_at_ms = Some(NOW - DAY);
    let rows = vec![
        older,
        released(1, "v2.4.0"),
        released(3, "v2.5.0"),
        row(
            pr(1, 4, PrState::Merged),
            MERGED,
            Some(standing(Stage::Unreleased, Track::On)),
        ),
        row(pr(1, 5, PrState::Merged), MERGED, None),
        row(
            pr(1, 6, PrState::Merged),
            MERGED,
            Some(standing(Stage::MergedElsewhere, Track::On)),
        ),
        row(
            pr(1, 10, PrState::Open),
            CREATED,
            off(Off::ChecksFail(Some(1))),
        ),
        row(pr(1, 11, PrState::Open), before, off(Off::ChangesRequested)),
        row(pr(1, 12, PrState::Open), CREATED, None),
        draft,
        row(
            pr(1, 20, PrState::Closed),
            Listed {
                closed: true,
                ..Listed::default()
            },
            None,
        ),
        // Opened and merged, but the merged search did not list it.
        row(pr(1, 30, PrState::Merged), CREATED, None),
    ];
    let refs: Vec<(u64, &Row)> = rows.iter().map(|r| (r.pr.number, r)).collect();
    let groups = groups(&refs);
    let said: Vec<(String, Vec<u64>)> = (groups.iter())
        .map(|(o, numbers)| (o.words(), numbers.clone()))
        .collect();
    let want: Vec<(&str, Vec<u64>)> = vec![
        ("released in v2.4.0 \u{b7} org/repo1", vec![1, 2]),
        ("released in v2.5.0 \u{b7} org/repo1", vec![3]),
        ("not seen in a release", vec![4]),
        ("merged into another branch", vec![6]),
        ("merged, release not known", vec![5]),
        ("open, waits on you", vec![10, 11]),
        ("open, whether it waits on you is not known", vec![12]),
        ("open", vec![14]),
        ("closed without a merge", vec![20]),
        ("opened, outcome not read", vec![30]),
    ];
    let want: Vec<(String, Vec<u64>)> =
        (want.into_iter()).map(|(w, n)| (w.to_owned(), n)).collect();
    assert_eq!(said, want);
    let total: usize = groups.iter().map(|(_, r)| r.len()).sum();
    assert_eq!(total, rows.len(), "each row in one group");
    // The newest first by the time the tab shows: PR 11 left its
    // path after PR 10, whose time is not known.
    let mut timed = rows.clone();
    for r in &mut timed {
        let at = (r.pr.number == 11).then_some(NOW - DAY);
        if let Some(s) = &mut r.standing {
            s.since_ms = at;
        }
    }
    let refs: Vec<(u64, &Row)> = timed.iter().map(|r| (r.pr.number, r)).collect();
    assert_eq!(super::groups(&refs)[5].1, [11, 10]);
    assert_eq!(groups[5].0.is(), "waiting-on-you");
    // The header: the merged search read 6 of 7, so its counts are floors;
    // whether PR 12 waits on me is not known, so the wait is one too.
    let search = |kind, total, read| Search {
        kind,
        total,
        read,
        hidden: 0,
    };
    let stored = Stored {
        days: 30,
        from_ms: NOW - 30 * DAY,
        to_ms: NOW,
        read_at_ms: NOW,
        scopes: "repo".into(),
        // Open-before is whole: the wait's floor comes from PR 12 alone.
        searches: vec![
            Search {
                hidden: 1,
                ..search(Kind::Merged, 7, 6)
            },
            search(Kind::Closed, 1, 1),
            search(Kind::Created, 4, 4),
            search(Kind::OpenBefore, 1, 1),
        ],
        rows,
    };
    let view = View::of(&stored, &Filter::default());
    assert_eq!(
        crate::shipped::text::tab_counts(&view),
        "4 opened \u{2192} 6+ merged \u{2192} 3+ released \u{b7} 0+ reverted \u{b7} 1 closed \u{b7} 4 open, 2+ wait on you"
    );
    assert_eq!(
        crate::shipped::text::tab_read(&view),
        "12 of 13 search results read \u{b7} 1 hidden from your token \u{b7} what your token sees"
    );
    // Every search whole: the PRs, each once, though PRs 1 and 2, opened
    // and merged in the window, are in two searches: 14 search results
    // (review of #938).
    let mut whole = Stored {
        searches: vec![
            search(Kind::Merged, 6, 6),
            search(Kind::Closed, 1, 1),
            search(Kind::Created, 6, 6),
            search(Kind::OpenBefore, 1, 1),
        ],
        ..stored
    };
    for r in whole.rows.iter_mut().filter(|r| r.pr.number <= 2) {
        r.listed.created = true;
    }
    assert_eq!(whole.rows.len(), 12);
    assert_eq!(
        crate::shipped::text::tab_read(&View::of(&whole, &Filter::default())),
        "12 of 12 PRs read \u{b7} what your token sees"
    );
}

#[test]
fn filters_choose_rows() {
    let p = pr(1, 1, PrState::Open);
    let f = |repo: Option<&str>, head: Option<&str>, label: Option<&str>| Filter {
        repo: repo.map(Into::into),
        head_prefix: head.map(Into::into),
        label: label.map(Into::into),
        public: false,
    };
    assert_eq!(f(None, None, None).holds(&p), Some(true));
    // `--public` leaves a private repo's PR out.
    let mut private = p.clone();
    private.repo.is_private = true;
    let public = Filter {
        public: true,
        ..Filter::default()
    };
    assert_eq!(
        (public.holds(&p), public.holds(&private)),
        (Some(true), Some(false))
    );
    assert_eq!(
        f(Some("ORG/Repo1"), Some("codex/"), Some("AGENT")).holds(&p),
        Some(true)
    );
    assert_eq!(f(Some("org/repo2"), None, None).holds(&p), Some(false));
    assert_eq!(f(None, Some("claude/"), None).holds(&p), Some(false));
    assert_eq!(f(None, None, Some("bug")).holds(&p), Some(false));
    let mut no_head = p.clone();
    no_head.head_ref = None;
    assert_eq!(f(None, Some("codex/"), None).holds(&no_head), None);
    assert_eq!(
        f(Some("org/repo2"), Some("codex/"), None).holds(&no_head),
        Some(false)
    );
    let mut cut = p.clone();
    cut.labels_whole = false;
    assert_eq!(f(None, None, Some("bug")).holds(&cut), None);
    assert_eq!(f(None, None, Some("agent")).holds(&cut), Some(true));
}

/// Review of #854, HIGH: a merged PR whose CI failed on main and whose
/// landing does not place its release (`Release::Unknown`) is off track
/// for the failure, before the placement: through the real
/// `standing::of`, it counts "release not known", never "not seen in a
/// release". A placed "not yet" release still counts "not seen".
#[test]
fn a_release_the_landing_does_not_place_is_not_known() {
    use crate::demo::world::{self, Time};
    let now = 1_800_000_000_000;
    let counted = |release: crate::landed::Release| {
        let mut v = world::pr_view(Time::live(now - 60_000), 4809);
        v.landing.as_mut().unwrap().commits[0].release = release;
        let s = crate::standing::of_view(&v, now);
        let r = Row {
            release_unknown: release_unknown(v.landing.as_ref().unwrap()),
            ..row(pr(1, 4809, PrState::Merged), MERGED, Some(s.clone()))
        };
        (s.stage, words(&r))
    };
    let (stage, w) = counted(crate::landed::Release::Unknown);
    assert_eq!(stage, Stage::Unreleased, "the case the review found");
    assert_eq!(w, [Word::Merged, Word::ReleaseNotKnown]);
    let (_, w) = counted(crate::landed::Release::NotYet);
    assert_eq!(w, [Word::Merged, Word::NotSeenInRelease]);
}

/// Review of #854: a draft never waits on me; old facts say nothing of
/// now (not known); a PR still open from before the window has its own
/// counts and its own waiting split.
#[test]
fn drafts_old_facts_and_open_before_wait_apart() {
    use Word::*;
    let failing = || standing(Stage::Review, Track::Off(Off::ChecksFail(Some(1))));
    let mut draft = pr(1, 1, PrState::Open);
    draft.is_draft = true;
    assert_eq!(words(&row(draft, CREATED, Some(failing()))), [Opened, Open]);
    let old = Standing {
        old_ms: Some(1),
        ..failing()
    };
    assert_eq!(
        words(&row(pr(1, 2, PrState::Open), CREATED, Some(old))),
        [Opened, Open, WaitingNotKnown]
    );
    let before = Listed {
        open_before: true,
        ..Listed::default()
    };
    assert_eq!(
        words(&row(pr(1, 3, PrState::Open), before, Some(failing()))),
        [OpenBefore, WaitingOnYouBefore]
    );
    assert_eq!(
        words(&row(pr(1, 4, PrState::Open), before, None)),
        [OpenBefore, WaitingNotKnownBefore]
    );
}

/// The open-before search reads from the start of time to the second
/// before the window.
#[test]
fn the_open_before_search_ends_where_the_window_starts() {
    let asked = RefCell::new(Vec::new());
    let (from, _) = window(30, NOW);
    futures_lite_block(read_with(
        |kind, a, b, _| {
            asked.borrow_mut().push((kind, a, b));
            async move { Ok(page(vec![], 0)) }
        },
        30,
        NOW,
    ))
    .unwrap();
    let before: Vec<_> = (asked.borrow().iter())
        .filter(|(k, ..)| *k == Kind::OpenBefore)
        .map(|(_, a, b)| (*a, *b))
        .collect();
    assert_eq!(before, [(0, from - 1_000)]);
}

/// The records say what the token can see, and name the URLs as host
/// text.
#[test]
fn the_records_say_the_token_s_reach() {
    let stored = |scopes: &str| Stored {
        days: 30,
        from_ms: 0,
        to_ms: 1_000,
        read_at_ms: 1_000,
        scopes: scopes.into(),
        searches: vec![],
        rows: vec![row(pr(1, 1, PrState::Open), CREATED, None)],
    };
    let meta = |scopes: &str| {
        records(
            &stored(scopes),
            &Filter {
                head_prefix: Some("claude/".into()),
                ..Filter::default()
            },
            "me@github.com",
            2_000,
            &Default::default(),
        )
        .remove(0)
    };
    // No scopes: a fine-grained token, an app's user token or a classic
    // token with no scope. Not known which.
    let none = meta("");
    assert_eq!(none["reach"]["token"], "unknown");
    assert_eq!(none["reach"]["private_repos"], "unknown");
    let classic = meta("read:org, repo");
    assert_eq!(classic["reach"]["token"], "classic");
    assert_eq!(classic["reach"]["private_repos"], true);
    // An open PR gic holds no row of: its standing is not known, and why.
    let row_of = |scopes: &str| {
        records(
            &stored(scopes),
            &Filter::default(),
            "me@github.com",
            2_000,
            &Default::default(),
        )
        .into_iter()
        .find(|r| r["type"] == "pr")
        .unwrap()
    };
    let pr = row_of("repo");
    assert_eq!(
        (&pr["standing"], &pr["standing_unknown"]),
        (
            &serde_json::json!("unknown"),
            &serde_json::json!("not_held")
        )
    );
    assert_eq!(
        classic["reach"]["scopes"],
        serde_json::json!(["read:org", "repo"])
    );
    assert_eq!(meta("read:org")["reach"]["private_repos"], false);
    let untrusted = classic["untrusted_fields"].as_array().unwrap();
    for field in ["url", "prs"] {
        assert!(untrusted.iter().any(|f| f == field), "{field}");
    }
}

/// Run a future that never waits on a timer or a socket.
fn futures_lite_block<F: std::future::Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(f)
}

/// Re-check of #854: a count is complete only when its search is and the
/// filter left none of that search's rows out as not known. A merged PR
/// whose labels were not read whole makes `merged` (and its parts) a
/// floor under `--label`; the created search's counts stay complete, and
/// `end.complete` follows.
#[test]
fn a_row_the_filter_cannot_decide_makes_its_counts_a_floor() {
    let search = |kind| Search {
        kind,
        total: 1,
        read: 1,
        hidden: 0,
    };
    let mut cut = pr(1, 1, PrState::Merged);
    (cut.labels, cut.labels_whole) = (vec![], false);
    let mut bug = pr(1, 2, PrState::Open);
    bug.labels = vec!["bug".into()];
    let stored = Stored {
        days: 30,
        from_ms: 0,
        to_ms: 1_000,
        read_at_ms: 1_000,
        scopes: "repo".into(),
        searches: Kind::ALL.into_iter().map(search).collect(),
        rows: vec![row(cut, MERGED, None), row(bug, CREATED, None)],
    };
    let out = records(
        &stored,
        &Filter {
            label: Some("bug".into()),
            ..Filter::default()
        },
        "me@github.com",
        2_000,
        &Default::default(),
    );
    let count = |word: &str| {
        out.iter()
            .find(|r| r["type"] == "count" && r["word"] == word)
            .unwrap()
            .clone()
    };
    assert_eq!(
        (
            count("merged")["count"].as_u64(),
            count("merged")["complete"].as_bool()
        ),
        (Some(0), Some(false))
    );
    assert_eq!(count("release_not_known")["complete"], false);
    assert_eq!(
        (
            count("opened")["count"].as_u64(),
            count("opened")["complete"].as_bool()
        ),
        (Some(1), Some(true))
    );
    assert_eq!(out[0]["filter"]["not_known"], 1);
    assert_eq!(out.last().unwrap()["complete"], false);
}

mod text {
    use super::*;
    use crate::shipped::text::{Local, heading, md, receipt};

    const NOV_17: i64 = 1_794_873_600_000; // 2026-11-17T00:00:00Z

    /// The window in local dates with the end's offset; months and years
    /// only where they differ.
    #[test]
    fn the_heading_says_the_local_dates() {
        let week = 7 * DAY;
        assert_eq!(
            heading(NOV_17, NOV_17 + week, Local::UTC),
            "17 to 24 November (UTC)"
        );
        let plus_one = Local {
            from_offset_s: 3_600,
            to_offset_s: 3_600,
        };
        // 23:30 UTC is the next day at UTC+1.
        assert_eq!(
            heading(NOV_17 - 1_800_000, NOV_17 + week, plus_one),
            "17 to 24 November (UTC+1)"
        );
        assert_eq!(
            heading(NOV_17 - 30 * DAY, NOV_17, Local::UTC),
            "18 October to 17 November (UTC)"
        );
        assert_eq!(
            heading(
                NOV_17 + 40 * DAY,
                NOV_17 + 50 * DAY,
                Local {
                    from_offset_s: -12_600,
                    to_offset_s: -12_600
                }
            ),
            "26 December 2026 to 5 January 2027 (UTC-3:30)"
        );
    }

    fn released(n: u64, repo: u64, tag: &str) -> Row {
        let mut s = standing(Stage::Released, Track::On);
        s.release = Some(tag.into());
        row(pr(repo, n, PrState::Merged), MERGED, Some(s))
    }

    /// The md and the receipt of one census: the window, the read time
    /// and the filter; counts in order with a floor, releases by repo and
    /// tag, not seen and not known apart, what waits with its reasons
    /// counted, links only (no titles), each built from its parts and
    /// marked when reverted or when a revert is not known; host text
    /// escaped for Markdown. A search not read is `?`, never 0;
    /// `--public` leaves private repos out and says so.
    #[test]
    fn md_and_receipt_say_counts_and_links_only() {
        let search = |kind, total, read| Search {
            kind,
            total,
            read,
            hidden: 0,
        };
        let mut private = pr(2, 30, PrState::Open);
        private.repo.is_private = true;
        let failing = standing(Stage::Review, Track::Off(Off::ChecksFail(Some(2))));
        let before = Listed {
            open_before: true,
            ..Listed::default()
        };
        // A repo name and a tag with Markdown in them, a host link that
        // points elsewhere, and a revert: the link is built from its parts.
        let mut odd = pr(5, 7, PrState::Merged);
        odd.repo.full_name = "org/my_repo".into();
        odd.url = "https://evil.example/phish".into();
        let mut reverted = standing(Stage::Released, Track::Off(Off::Reverted(Some(9))));
        reverted.release = Some("v1_[x](y)".into());
        // A tag that would be an image, HTML and a team mention, and a
        // host link with a heading in it.
        let mut hostile = pr(6, 8, PrState::Merged);
        hostile.url = "https://github.com/org/repo6/pull/8\n## x".into();
        let mut ping = standing(Stage::Released, Track::On);
        ping.release = Some("v1/![i](x)<img src=x>@acme/everyone".into());
        let mut unsure = standing(Stage::Released, Track::Unknown(Unknown::RevertNotKnown));
        unsure.release = Some("v2.4.0".into());
        // #904: in a prerelease, no stable release yet.
        let mut rc = standing(Stage::Prereleased, Track::On);
        rc.prerelease = Some(crate::standing::Prerelease {
            name: "v2.5.0-rc.1".into(),
            at_ms: Some(NOV_17),
            only: false,
        });
        let stored = Stored {
            days: 7,
            from_ms: NOV_17,
            to_ms: NOV_17 + 7 * DAY,
            read_at_ms: NOV_17 + 7 * DAY,
            scopes: "repo".into(),
            // The merged search read 5 of 6: its counts are floors.
            searches: vec![
                search(Kind::Merged, 6, 5),
                search(Kind::Closed, 0, 0),
                search(Kind::Created, 3, 3),
                search(Kind::OpenBefore, 1, 1),
            ],
            rows: vec![
                released(1, 1, "v2.4.0"),
                released(2, 1, "v2.4.0"),
                row(odd, MERGED, Some(reverted)),
                row(hostile, MERGED, Some(ping)),
                row(pr(1, 5, PrState::Merged), MERGED, Some(unsure)),
                row(
                    pr(1, 3, PrState::Merged),
                    MERGED,
                    Some(standing(Stage::Unreleased, Track::On)),
                ),
                row(pr(3, 4, PrState::Merged), MERGED, None),
                row(pr(1, 6, PrState::Merged), MERGED, Some(rc)),
                row(pr(1, 10, PrState::Open), CREATED, Some(failing.clone())),
                row(pr(1, 11, PrState::Open), CREATED, None),
                row(private, CREATED, Some(failing.clone())),
                row(
                    pr(1, 20, PrState::Open),
                    before,
                    Some(standing(Stage::Review, Track::Off(Off::Conflict))),
                ),
            ],
        };
        let all = View::of(&stored, &Filter::default());
        insta::assert_snapshot!("shipped_md", md(&all, Local::UTC, "github.com"));
        insta::assert_snapshot!("shipped_receipt", receipt(&all, Local::UTC));
        let public = Filter {
            public: true,
            ..Filter::default()
        };
        let md_all = md(&all, Local::UTC, "github.com");
        assert!(md_all.contains("Read 24 November 00:00\n"), "{md_all}");
        assert!(!md_all.contains("evil.example"), "{md_all}");
        assert!(!md_all.contains("\n## x"), "{md_all}");
        assert!(
            md_all.contains(
                "- org/repo6 `v1/![i](x)<img src=x>@acme/everyone`: https://github.com/org/repo6/pull/8\n"
            ),
            "{md_all}"
        );
        assert!(
            md_all.contains(
                "- org/my\\_repo `v1_[x](y)`: https://github.com/org/my_repo/pull/7 (reverted)"
            ),
            "{md_all}"
        );
        assert!(
            md_all.contains("https://github.com/org/repo1/pull/5 (revert not known)"),
            "{md_all}"
        );
        let r = receipt(&all, Local::UTC);
        assert!(r.contains("│ 17 to 24 November (UTC)"), "{r}");
        assert!(r.contains("│ read 24 November 00:00"), "{r}");
        let text = md(&View::of(&stored, &public), Local::UTC, "github.com");
        assert!(
            text.contains("Read 24 November 00:00 · public repos only\n"),
            "{text}"
        );
        assert!(receipt(&View::of(&stored, &public), Local::UTC).contains("│ public repos only"));
        assert!(!text.contains("repo2"), "{text}");
        assert!(text.contains("3 open (2 on me, 1 not known)"), "{text}");
        // No title anywhere: rows carry none, and no field of a title is
        // read; only URLs, repo names and tags.
        assert!(!md(&all, Local::UTC, "github.com").contains("Title"));
        // A search not read is "?", never 0.
        let unread = Stored {
            searches: vec![search(Kind::Merged, 5, 5)],
            ..stored.clone()
        };
        let text = receipt(&View::of(&unread, &Filter::default()), Local::UTC);
        assert!(text.contains("opened      ? "), "{text}");
        assert!(text.ends_with("? not known\n"), "{text}");
        let text = md(
            &View::of(&unread, &Filter::default()),
            Local::UTC,
            "github.com",
        );
        assert!(text.contains("? opened"), "{text}");
        assert!(text.contains("? open (? on me"), "{text}");
    }

    /// #949: a PR in a repo that has only ever published prereleases is
    /// released there, marked (pre), as its standing says. Shipped counts
    /// it under `released`; its group and the md say its tag with
    /// `(pre)`; `is:released` keeps it and `is:prereleased` does not. A
    /// prerelease of a repo with a stable release stays a stop on the way.
    #[test]
    fn a_repo_of_prereleases_only_counts_as_released() {
        let pre = |name: &str, only| crate::standing::Prerelease {
            name: name.into(),
            at_ms: Some(NOV_17),
            only,
        };
        let mut only = standing(Stage::Released, Track::On);
        only.release = Some("v0.3.0-beta.2".into());
        only.prerelease = Some(pre("v0.3.0-beta.2", true));
        let mut rc = standing(Stage::Prereleased, Track::On);
        rc.prerelease = Some(pre("v2.5.0-rc.1", false));
        let stored = Stored {
            days: 7,
            from_ms: NOV_17,
            to_ms: NOV_17 + 7 * DAY,
            read_at_ms: NOV_17 + 7 * DAY,
            scopes: "repo".into(),
            searches: vec![],
            rows: vec![
                row(pr(1, 1, PrState::Merged), MERGED, Some(only)),
                row(pr(2, 2, PrState::Merged), MERGED, Some(rc)),
                released(3, 3, "v1.0.0"),
            ],
        };
        let rows = &stored.rows;
        assert_eq!(words(&rows[0]), [Word::Merged, Word::Released]);
        assert_eq!(words(&rows[1]), [Word::Merged, Word::Prereleased]);
        assert_eq!(
            Outcome::of(&rows[0]).words(),
            "released in v0.3.0-beta.2 (pre) \u{b7} org/repo1"
        );
        assert_eq!(
            Outcome::of(&rows[2]).words(),
            "released in v1.0.0 \u{b7} org/repo3"
        );
        let kept = |line: &str| {
            let q = crate::filter::Query::<Row>::parse(line).unwrap();
            (rows.iter())
                .filter(|r| q.matches(r, NOV_17))
                .map(|r| r.pr.number)
                .collect::<Vec<_>>()
        };
        assert_eq!(kept("is:released"), [1, 3]);
        assert_eq!(kept("is:prereleased"), [2]);
        let text = md(
            &View::of(&stored, &Filter::default()),
            Local::UTC,
            "github.com",
        );
        assert!(
            text.contains(
                "- org/repo1 `v0.3.0-beta.2` (pre): https://github.com/org/repo1/pull/1\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("- org/repo2 `v2.5.0-rc.1` (pre): https://github.com/org/repo2/pull/2\n"),
            "{text}"
        );
        assert!(
            text.contains("- org/repo3 `v1.0.0`: https://github.com/org/repo3/pull/3\n"),
            "{text}"
        );
    }

    /// #925: a release tag can hold a dot after a space, which GFM reads
    /// as a `www.` autolink when the text is pasted into GitHub. The tag
    /// goes in a code span, fenced past its own backticks.
    #[test]
    fn a_tag_in_the_md_makes_no_link() {
        let stored = Stored {
            days: 7,
            from_ms: NOV_17,
            to_ms: NOV_17 + 7 * DAY,
            read_at_ms: NOV_17 + 7 * DAY,
            scopes: "repo".into(),
            searches: vec![],
            rows: vec![
                released(1, 1, "www.attacker.example/x"),
                released(2, 2, "v1`x"),
                released(3, 3, "`v2"),
            ],
        };
        let text = md(
            &View::of(&stored, &Filter::default()),
            Local::UTC,
            "github.com",
        );
        assert!(
            text.contains(
                "- org/repo1 `www.attacker.example/x`: https://github.com/org/repo1/pull/1\n"
            ),
            "{text}"
        );
        assert!(text.contains("- org/repo2 ``v1`x``: "), "{text}");
        assert!(text.contains("- org/repo3 `` `v2 ``: "), "{text}");
    }
}

/// #925: a PR's URL in the records (and so in the human output) is built
/// from the account's host, the repo and the number: a host's URL with a
/// terminal escape in it, or on another site, never reaches the output.
#[test]
fn the_records_build_each_pr_s_link() {
    let mut odd = pr(1, 4, PrState::Open);
    odd.url = "https://x/\u{1b}]52;c;QUFB\u{7}".into();
    let mut ghes = pr(2, 5, PrState::Open);
    ghes.url = "https://evil.example/org/repo2/pull/5".into();
    let stored = Stored {
        days: 30,
        from_ms: 0,
        to_ms: 1_000,
        read_at_ms: 1_000,
        scopes: "repo".into(),
        searches: vec![],
        rows: vec![row(odd, CREATED, None), row(ghes, CREATED, None)],
    };
    let out = records(
        &stored,
        &Filter::default(),
        "me@ghe.example.com",
        2_000,
        &Default::default(),
    );
    let urls: Vec<&str> = (out.iter())
        .filter(|r| r["type"] == "pr")
        .map(|r| r["url"].as_str().unwrap())
        .collect();
    assert_eq!(
        urls,
        [
            "https://ghe.example.com/org/repo1/pull/4",
            "https://ghe.example.com/org/repo2/pull/5"
        ]
    );
    let opened = (out.iter())
        .find(|r| r["type"] == "count" && r["word"] == "opened")
        .unwrap();
    assert_eq!(
        opened["prs"],
        serde_json::json!([
            "https://ghe.example.com/org/repo1/pull/4",
            "https://ghe.example.com/org/repo2/pull/5"
        ])
    );
}

/// #925: a host that always sends a next page is read for at most
/// `MAX_PAGES` pages; the search then reads as not complete.
#[test]
fn a_host_that_never_ends_its_pages_is_cut() {
    let asked = RefCell::new(0u32);
    let census = futures_lite_block(read_with(
        |kind, _, _, _: Option<String>| {
            let answer = if kind == Kind::Created {
                *asked.borrow_mut() += 1;
                let n = u64::from(*asked.borrow());
                // Stops at 50 only so that a read with no limit ends.
                CensusPage {
                    next: (n < 50).then(|| format!("p{n}")),
                    ..page(vec![pr(1, n, PrState::Open)], 900)
                }
            } else {
                page(vec![], 0)
            };
            async move { Ok(answer) }
        },
        30,
        NOW,
    ))
    .unwrap();
    assert_eq!(*asked.borrow(), MAX_PAGES);
    let created = &census.kinds[2];
    assert_eq!(created.prs.len() as u32, MAX_PAGES);
    assert!(!created.complete());
}
