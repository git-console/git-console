use ngt_proto::{Host, PrId, PrState};

use super::*;
use crate::cache::RepoRecord;
use crate::followed::{FollowedRow, What};
use crate::shipped::{CensusPr, Listed, Row, Search};
use crate::standing::{Follow, MainCi, Off, Stage, Standing, Track, Unknown};

const NOW: i64 = 1_800_000_000_000;
const MIN: i64 = 60_000;

fn standing(stage: Stage, track: Track, as_of_ms: i64) -> Standing {
    Standing {
        stage,
        track,
        ci: MainCi::NotKnown,
        ci_unknown: None,
        since_ms: None,
        as_of_ms: Some(as_of_ms),
        old_ms: None,
        old_after_ms: None,
        release: None,
        prerelease: None,
        via: None,
    }
}

fn id(number: u64) -> PrId {
    PrId {
        host: Host::github_com(),
        repo_db_id: 1,
        number,
    }
}

fn followed(number: u64, follow: Follow, standing: Option<Standing>) -> FollowedRow {
    FollowedRow {
        what: What::Pr(id(number), None),
        repo: "org/repo".into(),
        follow,
        past_end: false,
        standing,
        title: None,
        waits: None,
        fix_row: None,
    }
}

fn view(rows: Vec<FollowedRow>) -> FollowedView {
    FollowedView {
        rows,
        read_at_ms: Some(NOW),
        held_out: Some(0),
        problem: None,
    }
}

fn census_row(number: u64, state: PrState, listed: Listed, standing: Option<Standing>) -> Row {
    Row {
        id: id(number),
        pr: CensusPr {
            repo: RepoRecord {
                db_id: 1,
                node_id: "R_1".into(),
                full_name: "org/repo".into(),
                is_private: false,
            },
            number,
            node_id: format!("PR_{number}"),
            url: format!("https://github.com/org/repo/pull/{number}"),
            state,
            is_draft: false,
            created_at_ms: NOW - 86_400_000,
            merged_at_ms: (state == PrState::Merged).then_some(NOW - MIN),
            closed_at_ms: (state != PrState::Open).then_some(NOW - MIN),
            head_ref: Some("main".into()),
            base_ref: Some("main".into()),
            merge_oid: None,
            labels: Vec::new(),
            labels_whole: true,
        },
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
const BEFORE: Listed = Listed {
    merged: false,
    closed: false,
    created: false,
    open_before: true,
};

fn stored(rows: Vec<Row>, merged_read: u64) -> Stored {
    let search = |kind, total, read| Search {
        kind,
        total,
        read,
        hidden: 0,
    };
    let merged = rows.iter().filter(|r| r.listed.merged).count() as u64;
    let created = rows.iter().filter(|r| r.listed.created).count() as u64;
    let before = rows.iter().filter(|r| r.listed.open_before).count() as u64;
    Stored {
        days: 30,
        from_ms: NOW - 30 * 86_400_000,
        to_ms: NOW - 2 * MIN,
        read_at_ms: NOW - 2 * MIN,
        scopes: "repo".into(),
        searches: vec![
            search(Kind::Merged, merged, merged_read.min(merged)),
            search(Kind::Closed, 0, 0),
            search(Kind::Created, created, created),
            search(Kind::OpenBefore, before, before),
        ],
        rows,
    }
}

/// The census of the tests: two PRs wait on me (one of the window, one
/// from before it), one wait is not known, a draft waits on nobody; three
/// merged PRs are not seen in a release, one is released, one's release
/// is not known.
fn census(merged_read: u64) -> Stored {
    let off = |o| Some(standing(Stage::Review, Track::Off(o), NOW - 2 * MIN));
    let unreleased = Some(standing(Stage::Unreleased, Track::On, NOW - 2 * MIN));
    let mut draft = census_row(14, PrState::Open, CREATED, off(Off::Conflict));
    draft.pr.is_draft = true;
    stored(
        vec![
            census_row(10, PrState::Open, CREATED, off(Off::ChecksFail(Some(1)))),
            census_row(11, PrState::Open, BEFORE, off(Off::ChangesRequested)),
            census_row(12, PrState::Open, CREATED, None),
            census_row(
                13,
                PrState::Open,
                CREATED,
                off(Off::Blocked(crate::merge::Blocker::BehindBase)),
            ),
            draft,
            census_row(20, PrState::Merged, MERGED, unreleased.clone()),
            census_row(21, PrState::Merged, MERGED, unreleased.clone()),
            census_row(22, PrState::Merged, MERGED, unreleased),
            census_row(
                23,
                PrState::Merged,
                MERGED,
                Some(standing(Stage::Released, Track::On, NOW - 2 * MIN)),
            ),
            census_row(
                24,
                PrState::Merged,
                MERGED,
                Some(standing(
                    Stage::Unreleased,
                    Track::Unknown(Unknown::ReleaseNotKnown),
                    NOW - 2 * MIN,
                )),
            ),
        ],
        merged_read,
    )
}

/// What is followed and off track, muted rows apart; the census's waits
/// of the window and from before it; merged PRs not seen in a release.
/// What is not known makes a floor, never a count; the age is the oldest
/// read a count rests on: old facts too, since they count as much.
#[test]
fn the_line_counts_floors_and_the_oldest_age() {
    let off = |at| Some(standing(Stage::MainCi, Track::Off(Off::MainFailing), at));
    let mut old = standing(Stage::Review, Track::On, NOW - 600 * MIN);
    old.old_ms = Some(NOW - 600 * MIN);
    let following = view(vec![
        followed(1, Follow::Chosen, off(NOW - 5 * MIN)),
        followed(2, Follow::Auto, off(NOW - MIN)),
        // Muted: not followed, so not counted.
        followed(3, Follow::Muted, off(NOW - 900 * MIN)),
        followed(
            4,
            Follow::Auto,
            Some(standing(Stage::Review, Track::On, NOW)),
        ),
        followed(5, Follow::Auto, Some(old)),
    ]);
    let st = Status::of(&following, Some(NOW - MIN), Some(&census(5)));
    let shown: Vec<String> = st.parts.iter().map(Count::shown).collect();
    assert_eq!(shown, ["2", "2+", "3+"]);
    assert_eq!(st.parts[1].floor, [Floor::NotKnown], "PR 12's wait");
    assert_eq!(st.parts[2].floor, [Floor::NotKnown], "PR 24's release");
    assert_eq!(
        st.line(NOW),
        "2 off track \u{b7} 2+ wait on you \u{b7} 3+ not released \u{b7} 10h ago"
    );
    // Without the old row, the oldest read is row 1's.
    let mut fresh = following.clone();
    fresh.rows.pop();
    let line = Status::of(&fresh, Some(NOW - MIN), Some(&census(5))).line(NOW);
    assert!(line.ends_with(" \u{b7} 5m ago"), "{line}");
    // The search that says which PRs are mine is a read the count rests
    // on too.
    let line = Status::of(&fresh, Some(NOW - 90 * MIN), Some(&census(5))).line(NOW);
    assert!(line.ends_with(" \u{b7} 1h ago"), "{line}");
    // A track not known makes the off count a floor too.
    let mut rows = following.rows.clone();
    rows.push(followed(6, Follow::Chosen, None));
    let st = Status::of(&view(rows), Some(NOW - MIN), Some(&census(5)));
    assert_eq!(st.parts[0].shown(), "2+");
    assert_eq!(st.parts[0].floor, [Floor::NotKnown]);
}

/// A search of the census that did not read every row makes its counts
/// floors; the follow file not read and the limit's held-out changes make
/// the off count one; each says why in the records.
#[test]
fn a_part_read_in_part_is_a_floor_and_says_why() {
    let mut following = view(vec![followed(
        1,
        Follow::Auto,
        Some(standing(Stage::Review, Track::On, NOW - MIN)),
    )]);
    following.problem = Some("cannot read the follow file".into());
    following.held_out = Some(3);
    let st = Status::of(&following, Some(NOW - MIN), Some(&census(4)));
    assert_eq!(st.parts[0].floor, [Floor::FollowFile, Floor::HeldOut]);
    assert_eq!(st.parts[2].floor, [Floor::Search, Floor::NotKnown]);
    assert_eq!(
        st.parts[1].floor,
        [Floor::NotKnown],
        "its searches are whole"
    );
    let records = records(
        &st,
        "me@github.com",
        NOW,
        Some("cannot read the follow file"),
        crate::records::Trust::strictest([]),
    );
    let part = &records[1];
    assert_eq!(part["part"], "off_track");
    assert_eq!(part["count"], 0);
    assert_eq!(part["complete"], false);
    assert_eq!(
        part["floor"],
        serde_json::json!(["follow_file", "held_out"])
    );
    assert_eq!(
        records[3]["floor"],
        serde_json::json!(["search", "not_known"])
    );
    assert_eq!(records[0]["follows_error"], "cannot read the follow file");
    assert_eq!(records[4]["as_of_ms"], NOW - 2 * MIN);
    // Human output says why each part is a floor.
    let human = st.human(NOW);
    assert!(
        human.contains("off track: at least: the follow file could not be read"),
        "{human}"
    );
    assert!(
        human.contains("not released: at least: a search of the census"),
        "{human}"
    );
}

/// No census stored: its two parts are `?`, never 0, and say why; the
/// age is the parts' that are known. Nothing followed is 0 as of the read
/// of my PRs.
#[test]
fn no_census_is_not_known_never_zero() {
    let st = Status::of(&view(Vec::new()), Some(NOW - 3 * MIN), None);
    assert_eq!(
        st.line(NOW),
        "0 off track \u{b7} ? wait on you \u{b7} ? not released \u{b7} 3m ago"
    );
    let records = records(
        &st,
        "me@github.com",
        NOW,
        None,
        crate::records::Trust::strictest([]),
    );
    for part in &records[2..4] {
        assert_eq!(part["count"], "unknown");
        assert_eq!(part["count_unknown"], "no_census");
        assert_eq!(part["complete"], false);
        assert_eq!(part["as_of_ms"], serde_json::Value::Null);
    }
    assert_eq!(records[1]["complete"], true);
    assert_eq!(records[1]["as_of_ms"], NOW - 3 * MIN);
    assert_eq!(records[0]["census_days"], serde_json::Value::Null);
    assert!(st.human(NOW).contains("run `ngt shipped --sync`"));
}

/// Nothing followed was ever read: no row, and `:next`'s search for my
/// PRs never read. The off count is `?`, never 0, and the line's age is
/// not known: the cache read's time is no read from the host.
#[test]
fn nothing_read_is_not_known_never_zero() {
    let st = Status::of(&view(Vec::new()), None, None);
    assert_eq!(
        st.line(NOW),
        "? off track \u{b7} ? wait on you \u{b7} ? not released \u{b7} age not known"
    );
    let records = records(
        &st,
        "me@github.com",
        NOW,
        None,
        crate::records::Trust::strictest([]),
    );
    assert_eq!(records[1]["count"], "unknown");
    assert_eq!(records[1]["count_unknown"], "not_read");
    assert_eq!(records[1]["complete"], false);
    assert_eq!(records[4]["as_of_ms"], serde_json::Value::Null);
    assert!(
        st.human(NOW)
            .contains("off track: not known: my PRs were never read")
    );
    // With a census, the off part stays `?` and needs no age.
    let line = Status::of(&view(Vec::new()), None, Some(&census(5))).line(NOW);
    assert_eq!(
        line,
        "? off track \u{b7} 2+ wait on you \u{b7} 3+ not released \u{b7} 2m ago"
    );
    // A chosen change whose track is not read: a count with no host time,
    // so the line's age is not known.
    let chosen = view(vec![followed(1, Follow::Chosen, None)]);
    let line = Status::of(&chosen, None, Some(&census(5))).line(NOW);
    assert!(line.starts_with("0+ off track"), "{line}");
    assert!(line.ends_with("age not known"), "{line}");
}
