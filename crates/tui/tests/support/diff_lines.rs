//! The line cursor of the diff, and a comment on the chosen lines.

use super::*;
use gic_core::review::WriteKind;

/// Beside the other snapshots, not beside this file.
fn in_snapshots(assert: impl FnOnce()) {
    insta::with_settings!({ snapshot_path => "../snapshots" }, { assert() });
}

/// The sample diff, with `keys` after a frame.
fn chosen(mut h: Harness, w: u16, rows: u16, keys: &str) -> Harness {
    h.screen(w, rows);
    for c in keys.chars() {
        h.press(KeyCode::Char(c));
        h.screen(w, rows);
    }
    h
}

/// A change whole: the removed line and the two added ones.
const CHANGE: &str = "JjjJJ";

#[test]
fn diff_lines_80x24() {
    let h = chosen(diff_view::diff_open(IconSet::Unicode), 80, 24, CHANGE);
    in_snapshots(|| insta::assert_snapshot!(h.screen(80, 24)));
}

#[test]
fn diff_lines_200x50() {
    let h = chosen(diff_view::diff_open(IconSet::Unicode), 200, 50, "JjjJ");
    in_snapshots(|| insta::assert_snapshot!(h.screen(200, 50)));
}

#[test]
fn diff_lines_ascii_80x24() {
    let h = chosen(diff_view::diff_open(IconSet::Ascii), 80, 24, CHANGE);
    in_snapshots(|| insta::assert_snapshot!(h.screen(80, 24)));
}

/// A theme with a colour of its own for the chosen row: reverse video marks
/// changed words too.
fn toned() -> Theme {
    use gic_tui::theme::{Background, Colours};
    let colours = Colours {
        fg: [0xdc; 3],
        bg: [0x15, 0x19, 0x1f],
    };
    Theme::new(IconSet::Unicode, true)
        .truecolor(true)
        .with_background(Some(Background::Dark), Some(colours))
}

/// The text of each row, from the first cell to the last with the colour of
/// a chosen row.
fn marked(h: &Harness, w: u16, rows: u16) -> Vec<String> {
    let mut terminal = Terminal::new(TestBackend::new(w, rows)).unwrap();
    terminal.draw(|f| h.app.render(f)).unwrap();
    let buf = terminal.backend().buffer();
    let on = toned().selected.bg;
    assert!(on.is_some());
    let chosen = |x: u16, y: u16| buf[(x, y)].style().bg == on;
    (0..rows)
        .filter_map(|y| {
            let cells: Vec<u16> = (0..w).filter(|x| chosen(*x, y)).collect();
            let (first, last) = (*cells.first()?, *cells.last()?);
            let text: String = (first..=last).map(|x| buf[(x, y)].symbol()).collect();
            Some(text.trim_end().to_owned())
        })
        .collect()
}

/// Every chosen line is coloured and no other: in the split view only on
/// the chosen side. The cursor is in the first column, as in every view.
#[test]
fn only_the_chosen_lines_are_coloured() {
    let open = || diff_view::diff_comes_to(Harness::themed(toned()));
    let h = chosen(open(), 80, 24, CHANGE);
    let rows = marked(&h, 80, 24);
    assert_eq!(rows.len(), 3, "{rows:#?}");
    assert!(
        rows[0].contains("- ") && rows[0].contains("let _guard"),
        "{rows:#?}"
    );
    assert!(
        rows[2].contains("+ ") && rows[2].contains("drop(guard)"),
        "{rows:#?}"
    );
    let screen = h.screen(80, 24);
    let at: Vec<&str> = screen.lines().filter(|l| l.starts_with("\"›")).collect();
    assert_eq!(at.len(), 1, "{screen}");
    assert!(at[0].contains("drop(guard)"), "{screen}");

    // Side by side: the new line, then with `h` the old one beside it.
    let mut h = chosen(open(), 200, 50, "Jjj");
    let rows = marked(&h, 200, 50);
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(
        rows[0].contains("let guard") && !rows[0].contains("_guard"),
        "{rows:#?}"
    );
    h.press(KeyCode::Char('h'));
    let rows = marked(&h, 200, 50);
    assert!(
        rows[0].contains("let _guard") && !rows[0].contains("let guard"),
        "{rows:#?}"
    );
    // The next row has no old line: the cursor is on its new one.
    h.press(KeyCode::Char('j'));
    let rows = marked(&h, 200, 50);
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(rows[0].contains("drop(guard)"), "{rows:#?}");
}

/// With no line chosen `c` comments on the pull request, and says how to
/// comment on a line.
#[test]
fn c_with_no_line_says_it_is_for_the_whole_pull_request() {
    let mut h = chosen(diff_view::diff_open(IconSet::Unicode), 80, 24, "");
    h.press(KeyCode::Char('c'));
    let screen = h.screen(80, 24);
    assert!(screen.contains("on a line: J, then c"), "{screen}");
    let kind = writes::prepared(&mut h, writes::context(vec![]));
    assert_eq!(kind, WriteKind::Comment);
}

/// The text a comment starts with in the editor.
fn draft(h: &mut Harness) -> String {
    assert_eq!(
        writes::prepared(h, writes::context(vec![])),
        WriteKind::LineComment
    );
    h.app.take_edit().expect("the editor opens")
}

/// `c` on chosen lines asks as every write does: the editor, then a dialog
/// with the file, the lines and their code; only `y` sends. A text that was
/// not sent comes back on the same lines, and on no others.
#[test]
fn c_asks_with_the_lines_it_is_on() {
    let mut h = chosen(diff_view::diff_open(IconSet::Unicode), 80, 24, CHANGE);
    let _ = commands_of(&mut h);
    h.press(KeyCode::Char('c'));
    assert_eq!(draft(&mut h), "");
    h.app.edited(Ok("Why no lock here?".into()));
    let screen = h.screen(80, 24);
    for said in [
        "src/session.rs, old line 84 to line 85",
        "-        let _guard = lock.lock();",
        "+        drop(guard);",
        "Why no lock here?",
        "y send",
    ] {
        assert!(screen.contains(said), "{said}\n{screen}");
    }
    in_snapshots(|| insta::assert_snapshot!("diff_lines_asked_80x24", screen));
    h.press(KeyCode::Esc);
    assert!(
        !commands_of(&mut h)
            .iter()
            .any(|c| matches!(c, Command::Write(_))),
        "nothing was sent"
    );
    // The cursor is still there: the same lines, the same text.
    h.press(KeyCode::Char('c'));
    assert_eq!(draft(&mut h), "Why no lock here?");
    h.app.edited(Err("closed".into()));
    h.press(KeyCode::Char('k'));
    h.press(KeyCode::Char('c'));
    assert_eq!(draft(&mut h), "", "the text of other lines");
    h.app.edited(Ok("Here.".into()));
    h.screen(80, 24);
    h.press(KeyCode::Char('y'));
    let sent = commands_of(&mut h).into_iter().find_map(|c| match c {
        Command::Write(w) => Some(*w),
        _ => None,
    });
    let sent = sent.expect("y sends");
    assert_eq!(sent.kind, WriteKind::LineComment);
    let place = sent.target.place.clone().unwrap();
    assert_eq!(place.words(), "src/session.rs, line 84");
    // It was sent: the next comment there starts empty.
    h.app.update(&Update::Written {
        target: sent.target,
        kind: sent.kind,
        refresh_failed: None,
    });
    h.press(KeyCode::Char('c'));
    assert_eq!(draft(&mut h), "", "the comment that was sent");
}
