use super::*;
use crate::standing::Stage;
use ngt_proto::ReviewDecision;

const MIN: i64 = 60_000;
const HOUR: i64 = 3_600_000;
const READ: i64 = 1_800_000_000_000;

fn review(login: &str, kind: AuthorKind, at_ms: i64) -> Review {
    Review {
        login: Some(login.into()),
        kind,
        state: "COMMENTED".into(),
        at_ms: Some(at_ms),
    }
}

/// PR `n` of repo 1 by `author`, opened ready `wait` before a person's
/// first review, merged an hour later, within the window.
fn waited(n: u64, wait: i64) -> StoredPr {
    let created = READ - DAY_MS - n as i64 * HOUR;
    StoredPr {
        repo_db_id: 1,
        pr: MergedPr {
            number: n,
            created_at_ms: created,
            merged_at_ms: created + wait + HOUR,
            author: Some("author".into()),
            switches: Vec::new(),
            switches_total: 0,
            reviews: vec![review("reviewer", AuthorKind::User, created + wait)],
            reviews_total: 1,
        },
    }
}

fn read() -> Read {
    Read {
        branch: "main".into(),
        window: Some(crate::stats::Window {
            from_ms: READ - WINDOW_DAYS * DAY_MS,
            to_ms: READ,
        }),
        whole: true,
        read_ms: READ,
    }
}

fn of(prs: &[StoredPr]) -> Wait {
    Wait::of(prs, Some(&read()), "main").unwrap()
}

/// `n` PRs that waited 1 to `n` minutes.
fn minutes(n: u64) -> Vec<StoredPr> {
    (1..=n).map(|i| waited(i, i as i64 * MIN)).collect()
}

/// #891: 40 waits give the median and the spread by nearest rank, with
/// no 90th percentile; 39 are too few, never a number.
#[test]
fn forty_waits_give_the_median_and_the_spread() {
    let Wait::Usual(u) = of(&minutes(40)) else {
        panic!("{:?}", of(&minutes(40)))
    };
    assert_eq!(
        (u.p25_ms, u.p50_ms, u.p75_ms),
        (10 * MIN, 20 * MIN, 30 * MIN)
    );
    assert_eq!((u.measure.n, u.total, u.measure.p90), (40, 40, None));
    assert_eq!(
        (u.measure.source, u.measure.rule.name),
        (SOURCE, "review_wait")
    );
    assert_eq!(Wait::Usual(u).unknown_code(), None);
    let few = of(&minutes(39));
    let Wait::TooFew(m) = &few else {
        panic!("{few:?}")
    };
    assert_eq!((m.n, m.value), (39, None));
    assert_eq!(few.unknown_code(), Some("too_few"));
}

/// #891: a PR opened as a draft waits from its first "ready for review",
/// not from its creation (journey's rule). A person's review before it
/// was given to the draft: left out and counted apart.
#[test]
fn a_draft_waits_from_ready() {
    let mut p = waited(1, 5 * HOUR).pr;
    p.switches = vec![Switch {
        ready: true,
        at_ms: p.created_at_ms + 4 * HOUR,
    }];
    p.switches_total = 1;
    assert_eq!(one(&p), One::Waited(HOUR));
    // Opened ready, back to a draft, then ready: it waits from creation.
    let mut back = p.clone();
    back.switches = vec![
        Switch {
            ready: false,
            at_ms: p.created_at_ms + HOUR,
        },
        Switch {
            ready: true,
            at_ms: p.created_at_ms + 4 * HOUR,
        },
    ];
    back.switches_total = 2;
    assert_eq!(one(&back), One::Waited(5 * HOUR));
    // Reviewed while a draft.
    p.switches[0].at_ms = p.created_at_ms + 6 * HOUR;
    assert_eq!(one(&p), One::LeftOut(REVIEWED_AS_DRAFT));
    let mut prs = minutes(40);
    prs.push(StoredPr {
        repo_db_id: 1,
        pr: p,
    });
    let Wait::Usual(u) = of(&prs) else { panic!() };
    assert_eq!(
        (u.measure.n, u.total, u.left_out(REVIEWED_AS_DRAFT)),
        (40, 41, 1)
    );
}

/// #891: a bot's review is never the first review: a PR that only bots
/// reviewed is left out and counted apart as `no_person_review`, never
/// "no wait"; with a person after the bot, the person's review counts.
#[test]
fn bot_reviews_never_count() {
    let mut p = waited(1, 3 * HOUR).pr;
    p.reviews = vec![review("copilot", AuthorKind::Bot, p.created_at_ms + MIN)];
    assert_eq!(one(&p), One::LeftOut(NO_PERSON_REVIEW));
    p.reviews.push(review(
        "reviewer",
        AuthorKind::User,
        p.created_at_ms + 2 * HOUR,
    ));
    p.reviews_total = 2;
    assert_eq!(one(&p), One::Waited(2 * HOUR));
    let mut prs = minutes(40);
    p.reviews.truncate(1);
    p.reviews_total = 1;
    prs.push(StoredPr {
        repo_db_id: 1,
        pr: p,
    });
    let Wait::Usual(u) = of(&prs) else { panic!() };
    assert_eq!((u.measure.n, u.left_out(NO_PERSON_REVIEW)), (40, 1));
    assert_eq!(
        u.words(Fit::Whole),
        "merged PRs here: half within 20m, 1 in 4 over 30m \
         (40 of 41, 1 had no person review, 30 d, merged PRs here)"
    );
}

/// #891: the author's own review (a reply to a thread) is no first
/// review: the wait runs to the first other person's.
#[test]
fn the_authors_own_review_never_counts() {
    let mut p = waited(1, 3 * HOUR).pr;
    p.reviews = vec![review("author", AuthorKind::User, p.created_at_ms + MIN)];
    assert_eq!(one(&p), One::LeftOut(NO_PERSON_REVIEW));
    p.reviews
        .push(review("reviewer", AuthorKind::User, p.created_at_ms + HOUR));
    p.reviews_total = 2;
    assert_eq!(one(&p), One::Waited(HOUR));
}

/// #891: a PR whose events or reviews GitHub holds more of than the read
/// lists is not known: counted apart (`unknown`), never placed from part
/// of its facts, never a wait.
#[test]
fn a_cut_timeline_is_left_out_and_counted() {
    let mut reviews = waited(1, HOUR).pr;
    reviews.reviews_total = REVIEWS_LISTED + 1;
    assert_eq!(one(&reviews), One::Cut);
    let mut events = waited(2, HOUR).pr;
    events.switches_total = 11;
    assert_eq!(one(&events), One::Cut);
    let mut prs = minutes(40);
    prs.extend([reviews, events].map(|pr| StoredPr { repo_db_id: 1, pr }));
    let Wait::Usual(u) = of(&prs) else { panic!() };
    assert_eq!((u.measure.n, u.measure.unknown, u.total), (40, 2, 42));
    assert_eq!(u.p50_ms, 20 * MIN);
}

/// #891: a repo never read, or read for another branch, is not read; a
/// read that failed or was partial is not whole, whatever PRs it kept:
/// no number from part of a window. PRs outside the window do not count.
#[test]
fn not_read_or_not_whole_gives_no_number() {
    let prs = minutes(40);
    assert_eq!(Wait::of(&prs, None, "main"), Ok(Wait::NotRead));
    assert_eq!(Wait::of(&prs, Some(&read()), "dev"), Ok(Wait::NotRead));
    let partial = Read {
        whole: false,
        ..read()
    };
    assert_eq!(Wait::of(&prs, Some(&partial), "main"), Ok(Wait::NotWhole));
    assert_eq!(Wait::NotWhole.unknown_code(), Some("not_whole"));
    assert_eq!(Wait::NotRead.unknown_code(), Some("not_read"));
    let narrow = Read {
        window: Some(crate::stats::Window {
            from_ms: READ - DAY_MS - 20 * HOUR,
            to_ms: READ,
        }),
        ..read()
    };
    let Wait::TooFew(m) = Wait::of(&prs, Some(&narrow), "main").unwrap() else {
        panic!()
    };
    assert!(m.n < 40, "{m:?}");
}

/// #891: one repo per number: PRs of two repos are refused.
#[test]
fn prs_of_two_repos_are_refused() {
    let mut prs = minutes(40);
    prs[7].repo_db_id = 2;
    assert_eq!(
        Wait::of(&prs, Some(&read()), "main"),
        Err(MixedRepos { first: 1, other: 2 })
    );
}

/// #891: only a PR in review that is neither approved nor sent back
/// waits for review; every other stage has no line.
#[test]
fn only_a_pr_in_review_waits_for_one() {
    assert!(waits(Stage::Review, None));
    assert!(waits(Stage::Review, Some(ReviewDecision::ReviewRequired)));
    assert!(!waits(Stage::Review, Some(ReviewDecision::Approved)));
    assert!(!waits(
        Stage::Review,
        Some(ReviewDecision::ChangesRequested)
    ));
    for stage in Stage::ALL.into_iter().filter(|s| *s != Stage::Review) {
        assert!(!waits(stage, None), "{stage:?}");
    }
}

/// At 80 columns the source goes first, then the window; the count of
/// PRs measured stays, and the count with no person review goes last.
#[test]
fn the_words_drop_source_then_window() {
    let mut prs: Vec<StoredPr> = (1..=93).map(|i| waited(i, i as i64 * 7 * MIN)).collect();
    for n in 94..=101 {
        let mut p = waited(n, HOUR);
        p.pr.reviews.clear();
        p.pr.reviews_total = 0;
        prs.push(p);
    }
    let Wait::Usual(u) = of(&prs) else { panic!() };
    let words: Vec<String> = Fit::ALL.iter().map(|f| u.words(*f)).collect();
    assert_eq!(
        words,
        [
            "merged PRs here: half within 6h, 1 in 4 over 9h \
             (93 of 101, 8 had no person review, 30 d, merged PRs here)",
            "merged PRs here: half within 6h, 1 in 4 over 9h \
             (93 of 101, 8 had no person review, 30 d)",
            "merged PRs here: half within 6h, 1 in 4 over 9h \
             (93 of 101, 8 had no person review)",
            "merged PRs here: half within 6h, 1 in 4 over 9h (93 of 101)",
        ]
    );
}

#[test]
fn waits_round_up() {
    assert_eq!(up(0), "1m");
    assert_eq!(up(40 * MIN), "40m");
    assert_eq!(up(59 * MIN + 1), "1h");
    assert_eq!(up(65 * MIN), "2h");
    assert_eq!(up(22 * HOUR + 1), "23h");
    assert_eq!(up(51 * HOUR), "2d 3h");
    assert_eq!(up(48 * HOUR), "2d");
}
