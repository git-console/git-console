//! Frame tests. Views are drawn into a `TestBackend` and compared with insta
//! snapshots. Every view gets a snapshot at 80x24 and at 200x50, and at least
//! one with the ascii icon set (ADR 0005).

use std::cell::RefCell;
use std::io::{self, Write};
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyEvent};
use ngt_core::config::IconSet;
use ngt_tui::app::App;
use ngt_tui::terminal::draw_synced;
use ngt_tui::theme::Theme;
use ratatui::backend::{CrosstermBackend, TestBackend};
use ratatui::layout::Rect;
use ratatui::{Terminal, TerminalOptions, Viewport};

fn app(icons: IconSet) -> App {
    App::new(Theme::new(icons))
}

fn press(app: &mut App, code: KeyCode) {
    app.handle_key(KeyEvent::from(code));
}

/// The screen as text after one frame.
fn screen(app: &App, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| app.render(frame)).unwrap();
    terminal.backend().to_string()
}

fn screen_80x24(app: &App) -> String {
    screen(app, 80, 24)
}

fn screen_200x50(app: &App) -> String {
    screen(app, 200, 50)
}

#[test]
fn root_80x24() {
    insta::assert_snapshot!(screen_80x24(&app(IconSet::Unicode)));
}

#[test]
fn root_200x50() {
    insta::assert_snapshot!(screen_200x50(&app(IconSet::Unicode)));
}

#[test]
fn root_ascii_80x24() {
    let mut app = app(IconSet::Ascii);
    press(&mut app, KeyCode::Down);
    insta::assert_snapshot!(screen_80x24(&app));
}

#[test]
fn detail_80x24() {
    let mut app = app(IconSet::Unicode);
    press(&mut app, KeyCode::Down);
    press(&mut app, KeyCode::Enter);
    insta::assert_snapshot!(screen_80x24(&app));
}

#[test]
fn detail_200x50() {
    let mut app = app(IconSet::Unicode);
    press(&mut app, KeyCode::Enter);
    insta::assert_snapshot!(screen_200x50(&app));
}

/// A writer the test can read after the terminal has written to it.
#[derive(Clone, Default)]
struct Capture(Rc<RefCell<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const BEGIN: &[u8] = b"\x1b[?2026h";
const END: &[u8] = b"\x1b[?2026l";

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Split the output into frames. Fail if any byte sits outside a
/// `BEGIN … END` pair or if the markers nest.
fn frames(mut out: &[u8]) -> Vec<&[u8]> {
    let mut frames = Vec::new();
    while !out.is_empty() {
        assert!(out.starts_with(BEGIN), "bytes outside a frame: {out:?}");
        out = &out[BEGIN.len()..];
        let end = find(out, END).expect("frame without an end marker");
        let body = &out[..end];
        assert!(find(body, BEGIN).is_none(), "nested begin marker");
        frames.push(body);
        out = &out[end + END.len()..];
    }
    frames
}

#[test]
fn every_frame_is_inside_synchronized_output_markers() {
    let capture = Capture::default();
    let options = TerminalOptions {
        viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
    };
    let mut terminal =
        Terminal::with_options(CrosstermBackend::new(capture.clone()), options).unwrap();
    let mut app = app(IconSet::Unicode);

    draw_synced(&mut terminal, |frame| app.render(frame)).unwrap();
    press(&mut app, KeyCode::Enter);
    draw_synced(&mut terminal, |frame| app.render(frame)).unwrap();

    let out = capture.0.borrow();
    let frames = frames(&out);
    assert_eq!(frames.len(), 2);
    assert!(find(frames[0], b"Resources").is_some());
    assert!(find(frames[1], b"placeholder").is_some());
}
