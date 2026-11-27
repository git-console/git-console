//! Go to (`.`, NEX-441): the picker lists what the thing under the cursor
//! really leads to, from what the view holds.

use super::*;
use ngt_core::grammar::{IssueTarget, PrTarget};

/// Beside the other snapshots, not beside this file.
fn in_snapshots(assert: impl FnOnce()) {
    insta::with_settings!({ snapshot_path => "../snapshots" }, { assert() });
}

fn open(mut h: Harness) -> Harness {
    h.screen(120, 34);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('.'));
    h
}

/// The picker's rows on screen: letter, name and the rest.
fn rows(h: &Harness) -> Vec<String> {
    let screen = h.screen(120, 34);
    let bar = |l: &str| l.matches('│').count() >= 2;
    let first = screen
        .lines()
        .position(|l| l.contains("┌ go to"))
        .unwrap_or_else(|| panic!("no picker\n{screen}"));
    screen
        .lines()
        .skip(first + 3)
        .take_while(|l| bar(l))
        .filter_map(|l| {
            let at = l.find('│')? + '│'.len_utf8();
            let end = l.rfind('│')?;
            let row = l[at..end].trim_start_matches('›').trim().to_owned();
            (!row.is_empty()).then_some(row)
        })
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

/// Landed, on the reverted landing that closes an issue.
fn landed(icons: IconSet) -> Harness {
    let mut h = super::landed_view::opened(icons).no_preview();
    let mut f = super::landed_view::feed();
    f.rows[0].closes = vec![("cli/cli".into(), 801), ("cli/go-gh".into(), 12)];
    h.app.update(&Update::Landed(Box::new(f)));
    open(h)
}

/// The PR view of a merged PR in a stack, with its landing, its issue
/// read two hours ago and its layers read a minute ago.
fn pr_view(icons: IconSet) -> Harness {
    use ngt_core::links::{Issue, Links};
    use ngt_core::stack::{Layer, Layers};
    let mut v = with_detail(MIN);
    v.summary.details.as_mut().unwrap().links = Some((
        Links {
            issues: vec![Issue {
                repo: "org/api-gateway".into(),
                number: 4402,
                prs: Vec::new(),
                more: false,
            }],
            more_issues: false,
        },
        NOW - 2 * HOUR,
    ));
    let d = v.detail.as_mut().unwrap();
    let layer = |position, number, state| Layer {
        position,
        number,
        state,
        draft: false,
    };
    d.stack_layers = Some(Layers {
        number: 1,
        size: 2,
        layers: vec![
            layer(1, 4800, PrState::Merged),
            layer(2, 4812, PrState::Open),
        ],
    });
    let mut f = super::landed_view::feed();
    f.rows[1].reverts = ngt_core::landed::RevertLink::Commit {
        oid: "9".repeat(40),
        pr: ngt_core::landed::PrLink::Pr(4700),
    };
    v.landing = Some(ngt_core::landed::PrLanding {
        commits: vec![f.rows[1].clone()],
        branch: Some("main".into()),
        synced: true,
        ..Default::default()
    });
    let mut h = Harness::new(icons).with(normal());
    h.press(KeyCode::Enter);
    h.app.update(&Update::Pr(Box::new(v)));
    open(h)
}

#[test]
fn landed_goes_to_what_the_row_holds() {
    let h = landed(IconSet::Unicode);
    assert_eq!(
        rows(&h),
        [
            "c CI runs on aaaaaaa",
            "k checks cli/cli#14437",
            "r reverted by #14462 in fffffff",
            "i issue it fixes cli/cli#801",
            "i issue it fixes cli/go-gh#12",
            "a by sam-k: their PRs in the cache",
        ]
        .map(|r| r.replace("cli/cli#", "#")),
    );
}

#[test]
fn the_pr_view_goes_to_its_landing_issue_stack_and_author() {
    let h = pr_view(IconSet::Unicode);
    assert_eq!(
        rows(&h),
        [
            "l landed row bbbbbbb Bump the TLS crate",
            "c CI runs on bbbbbbb",
            "k checks #4812",
            "v reverts #4700 in 9999999",
            // Read two hours ago: its age.
            "i issue it fixes #4402 as of 2h ago",
            "s stack layer #4800 1 of 2 merged",
            "a by mkoenig: their PRs in the cache",
        ]
    );
}

/// What is not known has no entry, and a row that leads nowhere offers no
/// key: a landing with no PR whose reverts were never read, and the
/// Health tab.
#[test]
fn nothing_unknown_is_listed() {
    let mut h = super::landed_view::opened(IconSet::Unicode).no_preview();
    let mut f = super::landed_view::feed();
    let mut r = f.rows[3].clone();
    r.reverts = ngt_core::landed::RevertLink::Unknown;
    r.pr_facts = None;
    r.author_login = None;
    r.ci = ngt_core::landed::Ci::Unknown;
    f.rows = vec![r];
    h.app.update(&Update::Landed(Box::new(f.clone())));
    h.screen(120, 34);
    assert!(!offers(&mut h, ".", "go to"), "{}", h.screen(120, 34));
    h.press(KeyCode::Char('.'));
    assert!(!h.screen(120, 34).contains("┌ go to"));
    // Its author is known: one entry.
    f.rows[0].author_login = Some("lena-s".into());
    h.app.update(&Update::Landed(Box::new(f)));
    assert!(offers(&mut h, ".", "go to"));
    let h = open(h);
    assert_eq!(rows(&h), ["a by lena-s: their PRs in the cache"]);
    let mut h = super::landed_view::opened(IconSet::Unicode).no_preview();
    h.app
        .update(&Update::Landed(Box::new(super::landed_view::health_feed())));
    h.press(KeyCode::Char('7'));
    h.screen(120, 34);
    assert!(!offers(&mut h, ".", "go to"));
    // The checks of a PR with no author known: they are the view itself.
    let mut h = super::ci_view::shown(IconSet::Unicode);
    let mut v = super::ci_view::detail();
    v.summary.author_login = None;
    h.app.update(&Update::Pr(Box::new(v)));
    h.screen(120, 34);
    assert!(!offers(&mut h, ".", "go to"), "{}", h.screen(120, 34));
}

/// The issue view: the PRs that close it, its parent, blockers and
/// sub-issues, as read.
#[test]
fn an_issue_goes_to_its_fix_and_its_links() {
    let h = open(super::issue_view::opened(
        IconSet::Unicode,
        super::issue_view::sessions(),
    ));
    let listed = rows(&h);
    for want in [
        "f fixed by",
        "u parent",
        "b blocked by",
        "d sub-issue",
        "a by",
    ] {
        assert!(
            listed.iter().any(|r| r.starts_with(want)),
            "{want}: {listed:#?}"
        );
    }
}

/// The issue view's page, with the landing of its fix.
fn issue_with(landing: Vec<ngt_core::landed::LandedRow>) -> Harness {
    let mut p = super::issue_view::sessions();
    p.landing = Some(ngt_core::landed::PrLanding {
        commits: landing,
        branch: Some("main".into()),
        synced: true,
        ..Default::default()
    });
    open(super::issue_view::opened(IconSet::Unicode, p))
}

/// A landed row of the issue's fix, in another repo than the issue.
fn fix_landing(oid: char) -> ngt_core::landed::LandedRow {
    let mut r = super::landed_view::feed().rows[1].clone();
    r.oid = oid.to_string().repeat(40);
    r.repo = "ochre-labs/billing".into();
    r
}

/// An issue's landing is its fix's: what it closes is the issue itself,
/// and what reverted it reverted the fix.
#[test]
fn an_issue_never_goes_to_itself_and_its_fix_is_named() {
    use ngt_core::landed::{PrLink, RevertLink};
    let p = super::issue_view::sessions();
    let mut r = fix_landing('a');
    r.closes = vec![(p.issue.record.repo.full_name.clone(), p.issue.record.number)];
    r.reverts = RevertLink::Commit {
        oid: "9".repeat(40),
        pr: PrLink::Pr(4700),
    };
    r.reverted_by = RevertLink::Commit {
        oid: "8".repeat(40),
        pr: PrLink::Pr(4701),
    };
    let listed = rows(&issue_with(vec![r]));
    let has = |text: &str| listed.iter().any(|l| l.contains(text));
    assert!(!has("issue it fixes"), "{listed:#?}");
    // Of the landing's repo, not of the issue's.
    assert!(
        has("v fix reverts ochre-labs/billing#4700 in 9999999"),
        "{listed:#?}"
    );
    assert!(
        has("r fix reverted ochre-labs/billing#4701 in 8888888"),
        "{listed:#?}"
    );
}

/// A rebase merge lands several commits, and one push runs CI for them
/// all: one entry. Two pushes have two.
#[test]
fn the_runs_of_one_push_are_one_entry() {
    let runs = |rows: &[String]| rows.iter().filter(|r| r.contains("CI runs")).count();
    let tip = fix_landing('a');
    let inside = |oid| {
        let mut r = fix_landing(oid);
        r.ci_on = Some(tip.oid.clone());
        r
    };
    let mut landing = vec![tip.clone(), inside('b'), inside('c'), inside('d')];
    let listed = rows(&issue_with(landing.clone()));
    assert_eq!(runs(&listed), 1, "{listed:#?}");
    assert_eq!(
        listed.iter().filter(|r| r.contains("landed row")).count(),
        4,
        "{listed:#?}"
    );
    landing[3].ci_on = Some("e".repeat(40));
    assert_eq!(runs(&rows(&issue_with(landing))), 2);
}

/// A linked issue stands as the issue view says, as of that read: one
/// that a later read did not find is not "open".
#[test]
fn a_linked_issue_stands_as_the_issue_view_says() {
    use ngt_core::cache::{SaidNow, StateRead};
    let with = |said: SaidNow, ago: i64| {
        let mut p = super::issue_view::sessions();
        let related = p.related.as_mut().expect("links");
        let sub = related.sub_issues.issues[1].1.as_mut().expect("stored");
        sub.state_read = Some(StateRead {
            at_ms: NOW - ago,
            said,
        });
        let listed = rows(&open(super::issue_view::opened(IconSet::Unicode, p)));
        listed
            .into_iter()
            .find(|r| r.contains("#4802"))
            .expect("the sub-issue")
    };
    for said in [SaidNow::Gone, SaidNow::Left] {
        let row = with(said, MIN);
        assert!(row.ends_with("state not known"), "{row}");
    }
    let row = with(SaidNow::Left, 2 * HOUR);
    assert!(row.ends_with("state not known · as of 2h ago"), "{row}");
}

/// More than it lists: it says how many, read or only counted.
#[test]
fn a_long_kind_says_how_many_more() {
    let mut p = super::issue_view::sessions();
    let related = p.related.as_mut().expect("links");
    let one = related.sub_issues.issues[0].clone();
    related.sub_issues.issues = (0..24u64)
        .map(|n| {
            let mut i = one.clone();
            i.0.number = 5000 + n;
            i
        })
        .collect();
    related.sub_issues.total = 30;
    let mut h = open(super::issue_view::opened(IconSet::Unicode, p));
    type_text(&mut h, "sub-issue");
    for _ in 0..19 {
        h.press(KeyCode::Down);
    }
    let listed = rows(&h);
    let last = listed.last().expect("rows");
    assert!(last.starts_with("d sub-issue #5019"), "{listed:#?}");
    assert!(last.ends_with(" · 10 more"), "{listed:#?}");
    assert_eq!(listed.iter().filter(|r| r.contains("more")).count(), 1);
}

/// The palette has it, under the row it acts on.
#[test]
fn the_palette_runs_go_to() {
    let mut h = super::landed_view::opened(IconSet::Unicode).no_preview();
    h.press(KeyCode::Char(':'));
    type_text(&mut h, "go to");
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Backspace);
    h.press(KeyCode::Backspace);
    let screen = h.screen(120, 34);
    let at = |text: &str| screen.lines().position(|l| l.contains(text));
    let head = at("THIS ROW").unwrap_or_else(|| panic!("{screen}"));
    assert!(
        screen.lines().nth(head + 1).unwrap().contains("go to"),
        "{screen}"
    );
    h.press(KeyCode::Enter);
    assert!(h.screen(120, 34).contains("┌ go to"));
    // Not where the row leads nowhere.
    let mut h = super::landed_view::opened(IconSet::Unicode).no_preview();
    h.app
        .update(&Update::Landed(Box::new(super::landed_view::health_feed())));
    h.press(KeyCode::Char('7'));
    h.press(KeyCode::Char(':'));
    assert!(!h.screen(120, 34).contains("THIS ROW"));
}

/// A PR, its issue, then the PR that fixes it, which is the first one:
/// it opens on top, and Esc comes back to the issue.
#[test]
fn the_fix_opens_over_its_issue() {
    let mut h = pr_view(IconSet::Unicode);
    h.press(KeyCode::Esc);
    let mut p = super::issue_view::sessions();
    let pr = with_detail(MIN).summary;
    let fix = &mut p.issue.record.fixes.as_mut().expect("fixes").prs[0];
    fix.number = pr.pr_ref.number;
    fix.repo.full_name = pr.pr_ref.full_name.clone();
    let mut h = open(super::issue_view::open_with(h, p));
    let (depth, name) = (h.app.depth(), h.app.view_name());
    let _ = commands_of(&mut h);
    type_text(&mut h, "fixed");
    h.press(KeyCode::Enter);
    let target = commands_of(&mut h)
        .into_iter()
        .find_map(|c| match c {
            Command::Find(t) => Some(t),
            _ => None,
        })
        .expect("the fix is found");
    h.app.update(&Update::Found {
        target,
        pr: Box::new(pr),
    });
    assert_eq!(
        (h.app.depth(), h.app.view_name()),
        (depth + 1, "Pull request")
    );
    h.press(KeyCode::Esc);
    assert_eq!((h.app.depth(), h.app.view_name()), (depth, name));
}

/// Building the list reads nothing; typing filters, and a letter alone
/// puts its entry first but opens nothing until Enter.
#[test]
fn a_letter_filters_and_never_jumps() {
    let mut h = pr_view(IconSet::Unicode);
    assert_eq!(commands_of(&mut h), vec![], "the list reads nothing");
    let depth = h.app.depth();
    h.press(KeyCode::Char('s'));
    assert_eq!(h.app.depth(), depth);
    assert!(rows(&h)[0].starts_with("s stack layer"), "{:?}", rows(&h));
    type_text(&mut h, "tack");
    assert_eq!(rows(&h), ["s stack layer #4800 1 of 2 merged"]);
    type_text(&mut h, "zzz");
    assert!(h.screen(120, 34).contains("nothing matches"));
    // Enter on nothing keeps it open.
    h.press(KeyCode::Enter);
    assert!(h.screen(120, 34).contains("┌ go to"));
    assert_eq!(commands_of(&mut h), vec![]);
    // Global letters go to the text.
    type_text(&mut h, "q:?");
    assert!(!h.app.should_quit());
    assert!(h.screen(120, 34).contains("zzzq:?"));
}

/// What each entry opens.
#[test]
fn each_entry_opens_its_view() {
    let choose = |mut h: Harness, text: &str| -> (Harness, Vec<Command>) {
        let _ = commands_of(&mut h);
        type_text(&mut h, text);
        h.press(KeyCode::Enter);
        let sent = commands_of(&mut h);
        assert!(!h.screen(120, 34).contains("┌ go to"), "{text}: closed");
        (h, sent)
    };
    let pr = |sent: &[Command], n: u64| {
        sent.iter()
            .any(|c| matches!(c, Command::Find(PrTarget::Ref { number, .. }) if *number == n))
    };
    let (h, sent) = choose(pr_view(IconSet::Unicode), "l");
    assert_eq!(h.app.view_name(), "Landed");
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Landed { filter, .. }
            if filter.repo.as_deref() == Some("org/api-gateway"))),
        "{sent:?}"
    );
    let (h, sent) = choose(pr_view(IconSet::Unicode), "c");
    assert_eq!(h.app.view_name(), "Runs", "{sent:?}");
    let (h, _) = choose(pr_view(IconSet::Unicode), "k");
    assert_eq!(h.app.view_name(), "CI");
    let (_, sent) = choose(pr_view(IconSet::Unicode), "v");
    assert!(pr(&sent, 4700), "{sent:?}");
    let (_, sent) = choose(pr_view(IconSet::Unicode), "s");
    assert!(pr(&sent, 4800), "{sent:?}");
    let (_, sent) = choose(pr_view(IconSet::Unicode), "i");
    assert!(
        sent.iter().any(|c| matches!(
            c,
            Command::OpenIssue {
                target: IssueTarget::Ref { number: 4402, .. },
                ..
            }
        )),
        "{sent:?}"
    );
    // The author's PRs: the cache's search, and its hits have the keys.
    let (h, sent) = choose(pr_view(IconSet::Unicode), "a");
    assert_eq!(h.app.view_name(), "Search");
    assert!(
        sent.iter()
            .any(|c| matches!(c, Command::Search { query, .. } if query == "author:mkoenig")),
        "{sent:?}"
    );
    assert!(h.screen(120, 34).contains("/ search") || h.screen(120, 34).contains("change the"));
    // The diff's file on top: its path view.
    let (h, sent) = choose(open(super::diff_view::diff_open(IconSet::Unicode)), "path");
    assert!(
        sent.iter().any(|c| matches!(c, Command::XrayPath { .. })),
        "{sent:?}\n{}",
        h.screen(120, 34)
    );
    let (_, sent) = choose(landed(IconSet::Unicode), "reverted");
    assert!(pr(&sent, 14462), "{sent:?}");
}

/// Esc from what it opened, and from the picker itself, comes back to the
/// same row and scroll; it opens again on the kind last chosen.
#[test]
fn it_comes_back_to_the_row_and_the_kind() {
    let mut h = super::landed_view::opened(IconSet::Unicode).no_preview();
    h.press(KeyCode::Char('j'));
    let before = h.screen(120, 34);
    let mut h = open(h);
    h.press(KeyCode::Esc);
    assert_eq!(h.screen(120, 34), before);
    h.press(KeyCode::Char('.'));
    h.press(KeyCode::Char('a'));
    h.press(KeyCode::Enter);
    assert_eq!(h.app.view_name(), "Search");
    h.press(KeyCode::Esc);
    assert_eq!(h.screen(120, 34), before);
    // Another row: the author again.
    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Char('.'));
    let screen = h.screen(120, 34);
    let chosen = screen
        .lines()
        .find(|l| l.contains("│›"))
        .unwrap_or_else(|| panic!("{screen}"));
    assert!(chosen.contains(" a  by"), "{screen}");
}

/// Another account's facts never stay open.
#[test]
fn an_account_switch_closes_it() {
    let mut h = pr_view(IconSet::Unicode);
    h.app.update(&Update::Account {
        label: "other@github.com".into(),
        previous: Some("torben@github.com".into()),
    });
    assert!(!h.screen(120, 34).contains("┌ go to"));
}

#[test]
fn goto_80x24() {
    in_snapshots(|| insta::assert_snapshot!(pr_view(IconSet::Unicode).screen(80, 24)));
}

#[test]
fn goto_200x50() {
    in_snapshots(|| insta::assert_snapshot!(pr_view(IconSet::Unicode).screen(200, 50)));
}

#[test]
fn goto_ascii_80x24() {
    in_snapshots(|| insta::assert_snapshot!(pr_view(IconSet::Ascii).screen(80, 24)));
}

#[test]
fn goto_issue_80x24() {
    let h = open(super::issue_view::opened(
        IconSet::Unicode,
        super::issue_view::sessions(),
    ));
    in_snapshots(|| insta::assert_snapshot!(h.screen(80, 24)));
}

#[test]
fn goto_painted() {
    let h = in_colour(|| pr_view(IconSet::Unicode));
    in_snapshots(|| insta::assert_snapshot!(super::diff_view::painted(&h, 100, 24)));
}
