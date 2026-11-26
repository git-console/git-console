//! The card under a line of the diff (NEX-234 part 2).

use super::*;
use ngt_core::grammar::PrTarget;
use ngt_core::landed::{Placement, PrLink, Release, RevertLink};
use ngt_core::xray::line::{
    Ask, BlameCommit, Blamed, CommitPr, CommitPrs, Linked, Origin, Part, Stands, StandsOf, Thread,
    Threads,
};
use ngt_proto::AuthorKind;

/// Beside the other snapshots, not beside this file.
fn in_snapshots(assert: impl FnOnce()) {
    insta::with_settings!({ snapshot_path => "../snapshots" }, { assert() });
}

const BASE: &str = "46ac2005c93879881cfeb27835e4934b6a41c9e2";
const COMMIT: &str = "a41c9e2fd5449f4c511d68442c76aeb9f1845322";
const READ: i64 = NOW - 20_000;

fn asked(h: &mut Harness) -> Option<Ask> {
    commands_of(h).into_iter().find_map(|c| match c {
        Command::LineOrigin(ask) => Some(*ask),
        _ => None,
    })
}

/// `p` on the diff: the card waits; what it asked.
fn pressed(mut h: Harness, w: u16, rows: u16) -> (Harness, Ask) {
    h.screen(w, rows);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('p'));
    let ask = asked(&mut h).expect("p asks");
    (h, ask)
}

fn held(number: u64, title: &str, merged: bool) -> CommitPr {
    CommitPr {
        number,
        title: Some(title.into()),
        author: Some("jo-ochre".into()),
        author_kind: AuthorKind::User,
        merged,
        merged_at_ms: merged.then_some(NOW - 150 * 24 * HOUR),
        merge_oid: (number == 4311).then(|| COMMIT.to_owned()),
    }
}

fn th(text: &str, resolved: bool) -> Thread {
    Thread {
        author: Some("lena-ochre".into()),
        author_kind: AuthorKind::User,
        text: Some(text.into()),
        hidden: false,
        resolved,
    }
}

fn stands(placement: Placement) -> Stands {
    Stands {
        placement,
        reverted_by: RevertLink::None,
        releases_at_ms: Some(READ),
    }
}

fn of_commit(placement: Placement) -> Option<(StandsOf, Stands)> {
    Some((StandsOf::Commit, stands(placement)))
}

fn tag(name: &str, prerelease: bool) -> Placement {
    Placement::Release(Release::Tag {
        name: name.into(),
        prerelease,
    })
}

/// Reverted by #4400, with the placement that goes with it.
fn reverted(placement: Placement) -> Stands {
    Stands {
        reverted_by: RevertLink::Commit {
            oid: "e".repeat(40),
            pr: PrLink::Pr(4400),
        },
        ..stands(placement)
    }
}

/// Every part read, as the mockup has it.
fn whole(ask: Ask) -> Origin {
    let commit = BlameCommit {
        oid: COMMIT.into(),
        headline: "Allow 30 s clock skew for token expiry (#4311)".into(),
        author: Some("jo-ochre".into()),
        committed_at_ms: NOW - 150 * 24 * HOUR,
    };
    let prs = CommitPrs {
        prs: vec![held(4311, "Allow 30 s clock skew for token expiry", true)],
        more: false,
    };
    let threads = Threads {
        on_path: vec![th("Why not use the IdP's leeway?", true)],
        read: 3,
        total: 3,
    };
    Origin {
        base: Part::Known(BASE.into(), READ),
        blamed: Part::Known(Blamed::Commit(commit), READ),
        prs: Part::Known(prs, READ),
        threads: Part::Known(threads, READ),
        stands: of_commit(tag("v2.9.0", false)),
        ..Origin::new(ask)
    }
}

fn send(h: &mut Harness, o: Origin) {
    h.app.update(&Update::LineOrigin(std::sync::Arc::new(o)));
}

/// The card with every part read.
pub(super) fn open(icons: IconSet) -> Harness {
    let (mut h, ask) = pressed(diff_view::diff_open(icons), 80, 24);
    send(&mut h, whole(ask));
    h
}

/// The card's rows on a screen: what is inside its border.
fn rows(screen: &str) -> Vec<String> {
    let lines: Vec<&str> = screen.lines().map(|l| l.trim_matches('"')).collect();
    let from = lines.iter().position(|l| l.contains("why this line ─"));
    let from = from.unwrap_or_else(|| panic!("no card:\n{screen}"));
    lines[from + 1..]
        .iter()
        .take_while(|l| !l.contains('└') && !l.contains('╰'))
        .map(|l| {
            let at = l.find('│').expect("a border") + '│'.len_utf8();
            let end = l.rfind('│').expect("a border");
            l[at..end].trim().to_owned()
        })
        .collect()
}

#[test]
fn the_card() {
    in_snapshots(|| {
        let h = open(IconSet::Unicode);
        insta::assert_snapshot!("line_card_80x24", h.screen(80, 24));
        insta::assert_snapshot!("line_card_200x50", h.screen(200, 50));
        let h = open(IconSet::Ascii);
        insta::assert_snapshot!("line_card_ascii_100x30", h.screen(100, 30));
        let colour = Theme::new(IconSet::Unicode, true);
        let h = in_theme(colour, || diff_view::diff_open(IconSet::Unicode));
        let (mut h, ask) = pressed(h, 100, 30);
        send(&mut h, whole(ask));
        insta::assert_snapshot!("line_card_painted", diff_view::painted(&h, 100, 30));
    });
}

/// NEX-441: a commit's author can be a git name, who the viewer never is;
/// a long bot's name that is cut keeps its mark.
#[test]
fn a_git_name_is_never_you_and_a_cut_bot_stays_one() {
    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 100, 30);
    let mut o = whole(ask);
    o.prs = Part::Known(
        CommitPrs {
            prs: vec![],
            more: false,
        },
        READ,
    );
    let Part::Known(Blamed::Commit(c), _) = &mut o.blamed else {
        panic!("a commit");
    };
    c.author = Some("Torben".into());
    send(&mut h, o);
    let screen = h.screen(100, 30);
    assert!(screen.contains("by Torben, committed"), "{screen}");

    for w in 40..=120 {
        let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), w, 30);
        let mut o = whole(ask);
        let bot = || Some("copilot-pull-request-reviewer-of-org".to_owned());
        if let Part::Known(prs, _) = &mut o.prs {
            prs.prs[0].author = bot();
            prs.prs[0].author_kind = ngt_proto::AuthorKind::Bot;
        }
        if let Part::Known(t, _) = &mut o.threads {
            t.on_path[0].author = bot();
            t.on_path[0].author_kind = ngt_proto::AuthorKind::Bot;
        }
        send(&mut h, o);
        let screen = h.screen(w, 30);
        for row in screen.lines().filter(|l| l.contains("copilo")) {
            assert!(row.contains("(bot)"), "{w}: {screen}");
        }
    }
}

/// The row on top is the line; a context line and a removed line are
/// asked by their old number, at the diff's base and head.
#[test]
fn a_line_is_asked_by_its_old_side() {
    let d = diff_view::sample();
    let mut h = diff_view::diff_open(IconSet::Unicode);
    // Rows 82, 83 and 84 of the old side, then an added line.
    for line in [82, 83, 84] {
        h.screen(100, 12);
        let _ = commands_of(&mut h);
        h.press(KeyCode::Char('p'));
        let ask = asked(&mut h).unwrap_or_else(|| panic!("line {line}"));
        assert_eq!((ask.line, ask.path.as_str()), (line, "src/session.rs"));
        assert_eq!((&ask.head, &ask.base), (&d.head_oid, &d.base_oid));
        assert!(h.screen(100, 12).contains("why this line"));
        // `j` closes the card and scrolls: the next line is on top.
        h.press(KeyCode::Char('j'));
        assert!(!h.screen(100, 12).contains("why this line"));
    }
}

/// A line the PR adds has no line at the base: the card says so, and
/// nothing is asked.
#[test]
fn an_added_line_has_no_blame() {
    let mut h = diff_view::diff_open(IconSet::Unicode);
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.screen(100, 12);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('p'));
    assert_eq!(asked(&mut h), None);
    let screen = h.screen(100, 12);
    assert_eq!(
        rows(&screen),
        [
            "this PR adds the line · its base has no line to blame",
            "esc close"
        ],
        "{screen}"
    );
    h.press(KeyCode::Esc);
    assert!(!h.screen(100, 12).contains("why this line"));
    assert!(h.screen(100, 12).contains("src/session.rs"), "in the diff");
}

/// A renamed file is blamed under its old path.
#[test]
fn a_renamed_file_is_asked_by_its_old_path() {
    let mut h = diff_view::diff_open(IconSet::Unicode);
    h.press(KeyCode::Char('}'));
    let (_, ask) = pressed(h, 100, 12);
    assert_eq!((ask.path.as_str(), ask.line), ("docs/session.md", 1));
}

/// Each part on its way, then each way it can end without a PR: the card
/// says what is known and what is not, and offers only keys that act.
#[test]
fn what_is_not_known_says_so() {
    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 100, 30);
    let o = || whole(ask.clone());
    let fail = || "HTTP 502: \u{1b}]0;x\u{7}bad gateway".to_owned();
    let with = |prs: Vec<CommitPr>, more| Origin {
        prs: Part::Known(CommitPrs { prs, more }, READ),
        threads: Part::Wait,
        ..o()
    };
    let cases: Vec<(&str, Origin)> = vec![
        ("base on its way", Origin::new(ask.clone())),
        (
            "base failed",
            Origin {
                base: Part::Failed(fail()),
                ..Origin::new(ask.clone())
            },
        ),
        (
            "blame on its way",
            Origin {
                blamed: Part::Wait,
                prs: Part::Wait,
                ..o()
            },
        ),
        (
            "blame failed",
            Origin {
                blamed: Part::Failed(fail()),
                prs: Part::Wait,
                ..o()
            },
        ),
        (
            "no blame",
            Origin {
                blamed: Part::Known(Blamed::NoBlame, READ),
                prs: Part::Wait,
                ..o()
            },
        ),
        (
            "line not covered",
            Origin {
                blamed: Part::Known(Blamed::NotCovered, READ),
                prs: Part::Wait,
                ..o()
            },
        ),
        (
            "PR on its way",
            Origin {
                prs: Part::Wait,
                ..o()
            },
        ),
        (
            "PR failed",
            Origin {
                prs: Part::Failed(fail()),
                ..o()
            },
        ),
        (
            "PR failed, a landing links one",
            Origin {
                prs: Part::Failed(fail()),
                linked: Some((
                    Linked::Pr {
                        number: 7,
                        title: Some("Landed title".into()),
                    },
                    NOW - 2 * HOUR,
                )),
                ..o()
            },
        ),
        (
            "PR failed, a landing links none",
            Origin {
                prs: Part::Failed(fail()),
                linked: Some((Linked::None, READ)),
                stands: None,
                ..o()
            },
        ),
        ("no PR", with(vec![], false)),
        ("a list with none of this repo", with(vec![], true)),
        ("not merged", with(vec![held(12, "Open", false)], false)),
        (
            "several",
            with((1..=7).map(|n| held(n, "One", true)).collect(), true),
        ),
        (
            "reverted before any release",
            Origin {
                stands: Some((StandsOf::Commit, reverted(Placement::Reverted))),
                ..o()
            },
        ),
        (
            "a release holds it, reverted later",
            Origin {
                stands: Some((StandsOf::Commit, reverted(tag("v2.9.0", false)))),
                ..o()
            },
        ),
        (
            "reverted, and the revert reverted",
            Origin {
                stands: Some((StandsOf::Commit, reverted(Placement::RevertReverted))),
                ..o()
            },
        ),
        (
            "a later revert not known",
            Origin {
                stands: of_commit(Placement::RevertNotKnown),
                ..o()
            },
        ),
        (
            "the PR's release",
            Origin {
                stands: Some((StandsOf::Pr(4311), stands(tag("v2.9.0", false)))),
                ..o()
            },
        ),
        (
            "the PR reverted",
            Origin {
                stands: Some((StandsOf::Pr(4311), reverted(Placement::Reverted))),
                ..o()
            },
        ),
        (
            "threads on their way",
            Origin {
                threads: Part::Wait,
                stands: None,
                ..o()
            },
        ),
        (
            "threads failed",
            Origin {
                threads: Part::Failed(fail()),
                stands: Some((
                    StandsOf::Commit,
                    Stands {
                        releases_at_ms: None,
                        ..stands(Placement::Release(Release::NotYet))
                    },
                )),
                ..o()
            },
        ),
        (
            "no thread, and not every one read",
            Origin {
                threads: Part::Known(
                    Threads {
                        on_path: vec![],
                        read: 100,
                        total: 140,
                    },
                    READ,
                ),
                stands: of_commit(Placement::Release(Release::NoReleases)),
                ..o()
            },
        ),
        (
            "other times, many threads, a pre-release",
            Origin {
                prs: {
                    let mut p = held(4311, "Allow 30 s clock skew", true);
                    p.author_kind = AuthorKind::Bot;
                    p.merged_at_ms = None;
                    Part::Known(
                        CommitPrs {
                            prs: vec![p],
                            more: false,
                        },
                        NOW - 2 * HOUR,
                    )
                },
                threads: Part::Known(
                    Threads {
                        on_path: vec![
                            th("Open question", false),
                            Thread {
                                text: None,
                                author: None,
                                ..th("", true)
                            },
                            Thread {
                                hidden: true,
                                ..th("spam", true)
                            },
                            th("A fourth", true),
                            th("A fifth", true),
                        ],
                        read: 100,
                        total: 140,
                    },
                    NOW - 3 * 24 * HOUR,
                ),
                stands: Some((
                    StandsOf::Commit,
                    Stands {
                        releases_at_ms: Some(NOW - 5 * HOUR),
                        ..stands(tag("v3.0.0-rc.1", true))
                    },
                )),
                ..o()
            },
        ),
    ];
    let mut out = String::new();
    for (name, origin) in cases {
        send(&mut h, origin);
        let screen = h.waited(100, 30);
        out.push_str(&format!("## {name}\n{}\n\n", rows(&screen).join("\n")));
    }
    in_snapshots(|| insta::assert_snapshot!("line_card_states", out));
}

/// Any key closes the card, and the keys of the diff act: Esc and `q` go
/// nowhere. `p` again closes it.
#[test]
fn any_key_closes_it() {
    for key in ['q', 'p', 'j', 'k', ']', 'w', 'b', 'h'] {
        let mut h = open(IconSet::Unicode);
        let depth = h.app.depth();
        assert!(h.screen(80, 24).contains("why this line"));
        h.press(KeyCode::Char(key));
        let screen = h.screen(80, 24);
        assert!(!screen.contains("why this line"), "{key}: {screen}");
        assert_eq!(h.app.depth(), depth, "{key} leaves the diff open");
    }
    let mut h = open(IconSet::Unicode);
    let depth = h.app.depth();
    h.press(KeyCode::Esc);
    assert_eq!(h.app.depth(), depth);
    assert!(!h.screen(80, 24).contains("why this line"));
    h.press(KeyCode::Esc);
    assert_eq!(h.app.depth(), depth - 1, "then Esc goes back");
}

/// Enter opens the PR, `y` copies it, `o` opens its page and `.` names
/// it. They leave the card open. With several PRs Enter opens none, and
/// `.` lists them.
#[test]
fn its_keys_act_on_its_pr() {
    let finds = |h: &mut Harness| {
        commands_of(h).into_iter().find_map(|c| match c {
            Command::Find(PrTarget::Ref { number, .. }) => Some(number),
            _ => None,
        })
    };
    let mut h = open(IconSet::Unicode);
    h.press(KeyCode::Enter);
    assert_eq!(finds(&mut h), Some(4311));
    assert!(h.screen(80, 24).contains("why this line"), "still there");
    h.press(KeyCode::Char('o'));
    assert!(commands_of(&mut h).iter().any(|c| matches!(
        c,
        Command::Browse(ngt_core::web::Page::Pr {
            number: 4311,
            files: false,
            ..
        })
    )));
    h.press(KeyCode::Char('y'));
    let menu = h.screen(80, 24);
    assert!(menu.contains("pull/4311"), "{menu}");
    h.press(KeyCode::Esc);
    h.press(KeyCode::Char('.'));
    let picker = h.screen(80, 24);
    assert!(
        picker.contains("wrote this line") && picker.contains("#4311 Allow 30 s clock skew"),
        "{picker}"
    );
    h.press(KeyCode::Enter);
    assert_eq!(finds(&mut h), Some(4311));

    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
    let prs = vec![held(7, "One", true), held(8, "Two", true)];
    let several = Origin {
        prs: Part::Known(CommitPrs { prs, more: false }, READ),
        threads: Part::Wait,
        ..whole(ask)
    };
    send(&mut h, several.clone());
    h.press(KeyCode::Char('.'));
    let picker = h.screen(80, 24);
    assert!(
        picker.contains("#7 One") && picker.contains("#8 Two"),
        "{picker}"
    );
    assert!(
        picker.contains("holds the commit") && !picker.contains("wrote this line"),
        "{picker}"
    );
    h.press(KeyCode::Esc);
    h.press(KeyCode::Enter);
    assert_eq!(finds(&mut h), None);
    assert!(!h.screen(80, 24).contains("why this line"), "it closes");
}

/// An answer for another line, or one that comes after the card closed,
/// changes nothing. A new diff closes the card: its line can be another
/// row there.
#[test]
fn only_its_own_answer_shows() {
    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
    let mut other = ask.clone();
    other.line += 1;
    send(&mut h, whole(other));
    assert!(!h.screen(80, 24).contains("#4311"));
    send(&mut h, whole(ask.clone()));
    assert!(h.screen(80, 24).contains("#4311"));
    let diff = std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample()));
    h.app.update(&Update::Diff {
        id: ask.id.clone(),
        diff,
        current: true,
    });
    assert!(!h.screen(80, 24).contains("why this line"));
    send(&mut h, whole(ask));
    assert!(!h.screen(80, 24).contains("why this line"));
}

/// The line and the whole card are on screen wherever the line was: the
/// diff scrolls for a line near the bottom.
#[test]
fn the_card_has_room() {
    let mut d = diff_view::sample();
    let binary = d.files[3].clone();
    let last = d.files[0].clone();
    d.files = (0..7)
        .map(|i| ngt_core::diff::FileDiff {
            path: format!("assets/logo{i}.png"),
            ..binary.clone()
        })
        .collect();
    d.files.push(last);
    d.files_total = 8;
    let h = diff_view::diff_open_with(IconSet::Unicode, d);
    // The line is the 17th row of 21: the card would be cut.
    let before = h.screen(80, 24);
    let at = |screen: &str, what: &str| screen.lines().position(|l| l.contains(what));
    assert_eq!(at(&before, "fn refresh"), Some(18), "{before}");
    let (mut h, ask) = pressed(h, 80, 24);
    assert_eq!(ask.line, 82);
    send(&mut h, whole(ask));
    let screen = h.screen(80, 24);
    let line = at(&screen, "fn refresh").unwrap();
    assert_eq!(at(&screen, "why this line"), Some(line + 1), "{screen}");
    assert!(screen.contains("esc close"), "{screen}");
}

/// A line longer than the screen (it wraps) still has its card, whole:
/// under the line's last row that leaves room.
#[test]
fn a_long_wrapped_line_shows_the_whole_card() {
    for chars in [300, 700, 1_400, 9_000] {
        let mut d = diff_view::sample();
        let long = "word ".repeat(chars / 5);
        d.files[0].patch = Some(format!("@@ -82,2 +82,2 @@\n {long}\n-old\n+new"));
        for (w, high) in [(80, 24), (80, 20)] {
            let h = diff_view::diff_open_with(IconSet::Unicode, d.clone());
            let (mut h, ask) = pressed(h, w, high);
            assert_eq!(ask.line, 82);
            send(&mut h, whole(ask));
            let screen = h.screen(w, high);
            let at = |what: &str| screen.lines().position(|l| l.contains(what));
            let card = at("why this line").unwrap_or_else(|| panic!("{chars}: {screen}"));
            let above = screen.lines().nth(card - 1).unwrap();
            assert!(above.contains("word"), "{chars}: {screen}");
            assert!(screen.contains("esc close"), "{chars}: {screen}");
        }
    }
}

/// `\ No newline at end of file` is no line the PR adds: `p` there takes
/// the next line.
#[test]
fn the_no_newline_note_is_no_line() {
    let mut d = diff_view::sample();
    let patch = "@@ -1,1 +1,1 @@\n-old\n\\ No newline at end of file\n+new";
    d.files[0].patch = Some(patch.into());
    let mut h = diff_view::diff_open_with(IconSet::Unicode, d);
    // The note first below the sticky rows: the removed line is above.
    let mut screen = h.screen(100, 12);
    for _ in 0..4 {
        if !screen.contains("- old") && screen.contains("No newline at end") {
            break;
        }
        h.press(KeyCode::Char('j'));
        screen = h.screen(100, 12);
    }
    assert!(
        !screen.contains("- old") && screen.contains("No newline at end"),
        "{screen}"
    );
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('p'));
    let screen = h.screen(100, 12);
    let at = screen.lines().position(|l| l.contains("why this line"));
    let above = screen.lines().nth(at.unwrap() - 1).unwrap();
    assert!(above.contains("+ new"), "{screen}");
}

/// The card of an added line stays under it when a wider screen pairs the
/// line with a removed one.
#[test]
fn the_card_stays_with_its_line_when_the_lines_pair() {
    let mut h = diff_view::diff_open(IconSet::Unicode);
    for _ in 0..3 {
        h.press(KeyCode::Char('j'));
    }
    h.screen(100, 34);
    h.press(KeyCode::Char('p'));
    for (w, line) in [(100, "+ "), (200, "│")] {
        let screen = h.screen(w, 34);
        let at = screen.lines().position(|l| l.contains("why this line"));
        let above = screen.lines().nth(at.unwrap() - 1).unwrap();
        assert!(
            above.contains("let guard = lock.lock()") && above.contains(line),
            "{w}: {screen}"
        );
    }
}

/// A card that fits stays whole on a lower screen, and on a narrower one
/// where the thread's text above its line takes more rows.
#[test]
fn a_new_size_keeps_the_whole_card() {
    let whole_card = |h: &Harness, w, high, line: &str| {
        let screen = h.screen(w, high);
        let at = screen.lines().position(|l| l.contains("why this line"));
        let at = at.unwrap_or_else(|| panic!("{w}x{high}: {screen}"));
        let above = screen.lines().nth(at - 1).unwrap();
        assert!(above.contains(line), "{w}x{high}: {screen}");
        assert!(screen.contains("esc close"), "{w}x{high}: {screen}");
    };
    let mut d = diff_view::sample();
    let binary = d.files[3].clone();
    let last = d.files[0].clone();
    d.files = (0..7)
        .map(|i| ngt_core::diff::FileDiff {
            path: format!("assets/logo{i}.png"),
            ..binary.clone()
        })
        .collect();
    d.files.push(last);
    d.files_total = 8;
    let (mut h, ask) = pressed(diff_view::diff_open_with(IconSet::Unicode, d), 80, 34);
    send(&mut h, whole(ask));
    whole_card(&h, 80, 34, "fn refresh");
    whole_card(&h, 80, 24, "fn refresh");

    let mut v = with_detail(MIN);
    let words = "The lock is held across the await. ".repeat(60);
    v.detail.as_mut().unwrap().threads[0].comments[0].body = words;
    let mut h = diff_view::diff_open_of(IconSet::Unicode, v, diff_view::sample());
    h.screen(200, 34);
    h.press(KeyCode::Char('b'));
    h.screen(200, 34);
    // The thread's text is on top; the next line of code, one the PR
    // adds, is under it.
    for _ in 0..5 {
        h.press(KeyCode::Char('j'));
        h.screen(200, 34);
    }
    h.press(KeyCode::Char('p'));
    let line = "drop(guard)";
    let row = |h: &Harness, w| {
        let screen = h.screen(w, 34);
        screen.lines().position(|l| l.contains(line))
    };
    whole_card(&h, 200, 34, line);
    let shown = h.screen(200, 34);
    assert!(row(&h, 200) > Some(8), "the text is above it: {shown}");
    whole_card(&h, 80, 34, line);
}

/// Back on a diff whose card still reads (another PR's card can have
/// taken the place of its read): it asks again, once. A card read whole
/// asks nothing.
#[test]
fn a_card_that_still_reads_asks_again_on_back() {
    let asks = |h: &mut Harness| {
        h.screen(80, 24);
        let _ = commands_of(h);
        h.app.ask_prefetch();
        let first = asked(h);
        h.app.ask_prefetch();
        assert_eq!(asked(h), None, "once");
        first
    };
    for (threads, again) in [(Part::Wait, true), (Part::Failed("x".into()), false)] {
        let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
        let o = Origin {
            threads,
            ..whole(ask.clone())
        };
        send(&mut h, o);
        assert_eq!(asks(&mut h), None);
        let pr = with_detail(MIN).summary;
        for leave in [KeyCode::Null, KeyCode::Char('A')] {
            h.app
                .handle_action(ngt_tui::action::Action::Open(Box::new(pr.clone())));
            if leave != KeyCode::Null {
                h.press(leave);
                h.press(KeyCode::Char('-'));
            }
            h.press(KeyCode::Esc);
            assert!(h.screen(80, 24).contains("why this line"), "{leave:?}");
            assert_eq!(asks(&mut h), again.then(|| ask.clone()), "{leave:?}");
        }
    }
}

/// Closing a card that is still read tells the session, also when the key
/// opens another view; a card read whole, and a new card in its place,
/// tell it nothing.
#[test]
fn closing_the_card_stops_its_read() {
    let left = |h: &mut Harness| {
        let cmds = commands_of(h);
        cmds.iter()
            .filter(|c| matches!(c, Command::LineLeft(_)))
            .count()
    };
    for key in [KeyCode::Esc, KeyCode::Char('j'), KeyCode::Char('T')] {
        let (mut h, _) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
        h.press(key);
        assert_eq!(left(&mut h), 1, "{key:?}");
    }
    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
    send(&mut h, whole(ask.clone()));
    h.press(KeyCode::Esc);
    assert_eq!(left(&mut h), 0, "nothing was read");
    let (mut h, ask) = pressed(diff_view::diff_open(IconSet::Unicode), 80, 24);
    let diff = std::sync::Arc::new(ngt_core::diff::rows::DiffRows::new(diff_view::sample()));
    h.app.update(&Update::Diff {
        id: ask.id,
        diff,
        current: true,
    });
    assert_eq!(left(&mut h), 1, "a new diff closes it");
}

/// In the split view the old side's line is the one; its card is under
/// the pair.
#[test]
fn a_pair_is_asked_by_its_old_side() {
    let mut h = diff_view::diff_open(IconSet::Unicode);
    for _ in 0..2 {
        h.press(KeyCode::Char('j'));
    }
    let (mut h, ask) = pressed(h, 200, 34);
    assert_eq!(ask.line, 84, "the removal beside the addition");
    send(&mut h, whole(ask));
    let screen = h.screen(200, 34);
    let at = screen.lines().position(|l| l.contains("why this line"));
    let above = screen.lines().nth(at.unwrap() - 1).unwrap();
    assert!(above.contains("let _guard = lock.lock()"), "{above}");
}

/// One commit, the change since your review: their old side is another
/// commit. The key is not offered there, and says why.
#[test]
fn only_the_whole_pr_has_a_merge_base() {
    let mut h = diff_view::diff_open(IconSet::Unicode);
    h.screen(120, 34);
    assert!(offers(&mut h, "p", "why this line: the PR it came with"));
    h.press(KeyCode::Char('C'));
    refuses(h);
    // The change since my review, once its rows show.
    refuses(diff_view::narrowed_to_my_review());
    refuses(xray_view::compare::session_diff());
}

/// `p` is not offered, asks nothing and says why.
fn refuses(mut h: Harness) {
    h.screen(160, 34);
    let _ = commands_of(&mut h);
    assert!(!offers(&mut h, "p", "why this line: the PR it came with"));
    h.press(KeyCode::Char('p'));
    assert_eq!(asked(&mut h), None);
    let screen = h.screen(160, 34);
    assert!(
        screen.contains("p reads the whole PR's diff: go back to it first"),
        "{screen}"
    );
}
