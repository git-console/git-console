//! Terminal setup, restore and synchronized drawing.
//!
//! `restore_if_active` is safe to call from a panic hook at any time: it does
//! nothing unless the TUI changed the terminal. We do not use `ratatui::init`,
//! because its restore does not pop the keyboard flags.

use std::io::{self, Stdout, Write, stdout};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossterm::cursor::Show;
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen,
    disable_raw_mode, enable_raw_mode,
};
use crossterm::{execute, queue};
use ratatui::backend::CrosstermBackend;
use ratatui::layout::Rect;
use ratatui::{Frame, Terminal};

/// True while the terminal has changes that restore must undo.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// True while we have keyboard flags on the terminal's stack.
static KEYBOARD_PUSHED: AtomicBool = AtomicBool::new(false);
/// True while the terminal reports mouse buttons and the wheel to us.
static MOUSE_ON: AtomicBool = AtomicBool::new(false);

/// Report buttons and the wheel (1000), in SGR form (1006); no motion.
/// crossterm's `EnableMouseCapture` also asks for every mouse move (1003).
const MOUSE_START: &[u8] = b"\x1b[?1000h\x1b[?1006h";
const MOUSE_STOP: &[u8] = b"\x1b[?1006l\x1b[?1000l";

pub type Tui = Terminal<CrosstermBackend<Out>>;

/// The longest ngt waits for the answer to the keyboard probe. Codex uses
/// the same; crossterm's own probe waits 2 s (NEX-78).
pub const PROBE_WAIT: Duration = Duration::from_millis(250);

/// Enter raw mode and the alternate screen, and enable bracketed paste and
/// focus events. `kitty`: also turn on the kitty keyboard protocol; pass
/// what `read_probe` found (see `send_probe`). `mouse`: also ask for mouse
/// buttons and the wheel (NEX-97).
///
/// On failure, undo what was done and return the error.
pub fn init(kitty: bool, mouse: bool) -> io::Result<Tui> {
    // Set first, so that a restore after a partial init undoes that part.
    ACTIVE.store(true, Ordering::SeqCst);
    let result = enter(kitty, mouse);
    if result.is_err() {
        restore_if_active();
    }
    result
}

fn enter(kitty: bool, mouse: bool) -> io::Result<Tui> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(
        out,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    if mouse {
        // tmux with `mouse on` (the default from 3.8) gives the wheel only
        // to an app that asks for mouse events; it ignores alternate
        // scroll (1007).
        MOUSE_ON.store(true, Ordering::SeqCst);
        out.write_all(MOUSE_START)?;
        out.flush()?;
    }
    let mut tui = Terminal::new(CrosstermBackend::new(Out::new(out)))?;
    if kitty {
        use_kitty(&mut tui)?;
    }
    Ok(tui)
}

/// Turn on the kitty keyboard protocol: keys like Esc and Ctrl-I arrive
/// unambiguous. Never `REPORT_EVENT_TYPES`: its key releases reached the
/// shell after exit in Codex (#24026).
///
/// Only after entering the alternate screen: kitty keeps one flag stack
/// per screen, and restore pops before it leaves.
pub fn use_kitty(tui: &mut Tui) -> io::Result<()> {
    KEYBOARD_PUSHED.store(true, Ordering::SeqCst);
    execute!(
        tui.backend_mut(),
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
        )
    )
}

/// Ask whether the terminal speaks the kitty keyboard protocol: the flag
/// query, then a device attributes query that every terminal answers
/// (kitty's recommended detection). `read_probe` reads the answer on a
/// worker, so the first frame does not wait for it. Probe once per run: the
/// answer holds after the editor and after `fg`.
///
/// Pushing the flags always fails on Windows (crossterm #1022): there, do
/// not probe. tmux (3.6b checked) answers only the attributes query, so the
/// answer inside tmux is "no" on its own.
pub fn send_probe(tui: &mut Tui) -> io::Result<()> {
    let out = tui.backend_mut();
    out.write_all(PROBE)?;
    out.flush()
}

const PROBE: &[u8] = b"\x1b[?u\x1b[c";

/// Read the answer to `send_probe` until `deadline`; true if the terminal
/// reported its keyboard flags. Blocking: run it on a worker, while nothing
/// else reads the terminal (no `EventStream`).
///
/// A late answer is harmless: crossterm reads `CSI ? … u` and `CSI ? … c`
/// as internal events, never as keys. Keys typed before the answer arrives
/// come back as `Probe::typed` (NEX-114): over SSH the answer takes a
/// round trip, and a key typed at the first frame was lost every time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub kitty: bool,
    /// Keys read with the answer, in order.
    pub typed: Vec<crossterm::event::KeyEvent>,
}

#[cfg(unix)]
pub fn read_probe(deadline: Instant) -> Probe {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::Errno;

    let stdin = io::stdin();
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    let done = |got: &[u8], kitty| Probe {
        kitty,
        typed: typed_keys(got),
    };
    loop {
        let answer = probe_answer(&got);
        if answer.done {
            return done(&got, answer.kitty);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        // A paste can arrive here; stop reading it after a little.
        if left.is_zero() || got.len() > 1024 {
            tracing::info!(bytes = got.len(), "no answer to the keyboard probe in time");
            return done(&got, answer.kitty);
        }
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        let wait = Timespec::try_from(left).ok();
        match poll(&mut fds, wait.as_ref()) {
            Ok(0) => {}
            Ok(_) => match rustix::io::read(&stdin, &mut buf) {
                Ok(0) => return done(&got, false),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(e) => {
                    tracing::warn!("cannot read the keyboard probe's answer: {e}");
                    return done(&got, false);
                }
            },
            Err(Errno::INTR) => {}
            Err(e) => {
                tracing::warn!("cannot wait for the keyboard probe's answer: {e}");
                return done(&got, false);
            }
        }
    }
}

#[cfg(not(unix))]
pub fn read_probe(_deadline: Instant) -> Probe {
    Probe::default()
}

/// The keys among bytes read with the probe's answer: printable ASCII,
/// Enter, Tab, Backspace, Esc, the arrows, Home, End and Ctrl+letter.
/// The answers and any other sequence are dropped (NEX-114), and so is
/// a bracketed paste: its text is not keys (NEX-139).
fn typed_keys(bytes: &[u8]) -> Vec<crossterm::event::KeyEvent> {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut out = Vec::new();
    let mut i = 0;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    while let Some(&b) = bytes.get(i) {
        i += 1;
        match b {
            0x1b if bytes.get(i) == Some(&b'[') => {
                // A CSI sequence: its parameters, then one final byte.
                let start = i + 1;
                let end = bytes[start..]
                    .iter()
                    .position(|c| (0x40..=0x7e).contains(c))
                    .map(|p| start + p);
                let Some(end) = end else { break };
                i = end + 1;
                if &bytes[start..=end] == b"200~" {
                    // Skip to the paste's end marker, or to the end.
                    let rest = &bytes[i..];
                    i += rest
                        .windows(6)
                        .position(|w| w == b"\x1b[201~")
                        .map_or(rest.len(), |p| p + 6);
                } else if end == start {
                    out.extend(match bytes[end] {
                        b'A' => Some(key(KeyCode::Up)),
                        b'B' => Some(key(KeyCode::Down)),
                        b'C' => Some(key(KeyCode::Right)),
                        b'D' => Some(key(KeyCode::Left)),
                        b'H' => Some(key(KeyCode::Home)),
                        b'F' => Some(key(KeyCode::End)),
                        _ => None,
                    });
                }
            }
            0x1b => out.push(key(KeyCode::Esc)),
            b'\r' | b'\n' => out.push(key(KeyCode::Enter)),
            b'\t' => out.push(key(KeyCode::Tab)),
            0x7f | 0x08 => out.push(key(KeyCode::Backspace)),
            0x01..=0x1a => out.push(KeyEvent::new(
                KeyCode::Char(char::from(b - 1 + b'a')),
                KeyModifiers::CONTROL,
            )),
            0x20..=0x7e => out.push(key(KeyCode::Char(char::from(b)))),
            // UTF-8 and other bytes: not replayed.
            _ => {}
        }
    }
    out
}

/// What the terminal has answered so far.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Answer {
    /// It reported keyboard flags (`CSI ? flags u`).
    kitty: bool,
    /// It answered the attributes query (`CSI ? … c`), which comes last.
    done: bool,
}

#[cfg(unix)]
fn probe_answer(bytes: &[u8]) -> Answer {
    let mut answer = Answer::default();
    let mut rest = bytes;
    while let Some(at) = rest.windows(3).position(|w| w == b"\x1b[?") {
        rest = &rest[at + 3..];
        let params = rest
            .iter()
            .take_while(|b| b.is_ascii_digit() || **b == b';')
            .count();
        match rest.get(params) {
            Some(b'u') if params > 0 => answer.kitty = true,
            Some(b'c') => answer.done = true,
            _ => {}
        }
    }
    answer
}

/// Ctrl-Z: give the terminal back to the shell, stop the job as the
/// terminal would for a normal program, and take the terminal again after
/// `fg`. The whole process group stops, so `ngt | tee log` stops as one job.
/// Windows has no job control; there it does nothing.
pub fn suspend(tui: &mut Tui, kitty: bool, mouse: bool) -> io::Result<()> {
    #[cfg(unix)]
    {
        restore_if_active();
        // Returns once the job is continued (`fg`, `bg`, SIGCONT).
        rustix::process::kill_current_process_group(rustix::process::Signal::TSTP)?;
        *tui = init(kitty, mouse)?;
    }
    #[cfg(not(unix))]
    let _ = (tui, kitty, mouse);
    Ok(())
}

/// Drop the terminal at exit. ratatui's `Drop` shows a hidden cursor and,
/// if that fails, prints the error to stderr; printing to a terminal that
/// is gone panics (NEX-46). So show it here; if the terminal is gone, skip
/// the `Drop`: the process is ending, and there is nothing to restore.
pub fn release(mut tui: Tui) {
    if tui.show_cursor().is_err() {
        std::mem::forget(tui);
    }
}

/// Undo every terminal change the TUI made. Idempotent.
///
/// Every step runs even if an earlier one fails. Errors are ignored: there
/// is nothing better to do with them here.
pub fn restore_if_active() {
    if !ACTIVE.swap(false, Ordering::SeqCst) {
        return;
    }
    let mut out = stdout();
    // A panic during a draw can leave the terminal holding its output.
    let _ = execute!(out, EndSynchronizedUpdate);
    if KEYBOARD_PUSHED.swap(false, Ordering::SeqCst) {
        let _ = execute!(out, PopKeyboardEnhancementFlags);
    }
    if MOUSE_ON.swap(false, Ordering::SeqCst) {
        let _ = out.write_all(MOUSE_STOP).and_then(|()| out.flush());
    }
    let _ = execute!(out, DisableFocusChange);
    let _ = execute!(out, DisableBracketedPaste);
    let _ = execute!(out, LeaveAlternateScreen);
    let _ = disable_raw_mode();
    let _ = execute!(out, Show);
}

/// Draw one frame inside synchronized output markers (DEC 2026), so the
/// terminal shows the whole frame at once. ratatui does not send them.
///
/// This does what crossterm's `SynchronizedUpdate::sync_update` does. That
/// helper needs the writer while `draw` needs the terminal, so we cannot use
/// it here.
pub fn draw_synced<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    render: impl FnOnce(&mut Frame),
) -> io::Result<()> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    let drawn = terminal.draw(render).map(|_| ());
    // End the update even if the draw failed, so the screen does not freeze.
    let ended = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
    drawn.and(ended)
}

/// Set the terminal's clipboard to `text` (OSC 52, NEX-84): write only;
/// ngt never asks the terminal what its clipboard holds.
pub fn send_to_clipboard<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    text: &str,
) -> io::Result<()> {
    let out = terminal.backend_mut();
    out.write_all(ngt_core::clip::osc52(text).as_bytes())?;
    out.flush()
}

/// Make each drawn ref a link (OSC 8, NEX-84): the first cell of its label
/// holds the whole link and counts as its width; the cells it covers are
/// skipped, and differ from plain cells, so a link that goes away is drawn
/// again in full. Only the first place each label shows in its area, and
/// only when every cell of it looks alike. Call it after the views drew,
/// only for a real terminal: snapshots stay free of escapes.
pub fn link(buf: &mut ratatui::buffer::Buffer, links: &[(Rect, String, String)]) {
    use ratatui::buffer::CellDiffOption;
    for (area, label, url) in links {
        let Ok(w) = u16::try_from(label.len()) else {
            continue;
        };
        let Some(width) = std::num::NonZeroU16::new(w) else {
            continue;
        };
        if !ngt_core::web::is_built(url) || !label.bytes().all(|b| b.is_ascii_graphic()) {
            continue;
        }
        let area = area.intersection(buf.area);
        // A label inside a longer ref is not that ref (NEX-133): no cell
        // that could continue a ref may touch it.
        let joins = |x: u16, y: u16, set: &[u8]| {
            let s = buf[(x, y)].symbol().as_bytes();
            s.len() == 1 && (s[0].is_ascii_alphanumeric() || set.contains(&s[0]))
        };
        let found = (area.top()..area.bottom()).find_map(|y| {
            (area.left()..area.right().saturating_sub(w - 1))
                .find(|&x| {
                    let style = buf[(x, y)].style();
                    let alone = (x == area.left() || !joins(x - 1, y, b"-_./#@"))
                        && (x + w == area.right() || !joins(x + w, y, b"_"));
                    alone
                        && label.bytes().enumerate().all(|(i, b)| {
                            let cell = &buf[(x + i as u16, y)];
                            cell.symbol().as_bytes() == [b] && cell.style() == style
                        })
                })
                .map(|x| (x, y))
        });
        let Some((x, y)) = found else {
            continue;
        };
        buf[(x, y)]
            .set_symbol(&format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\"))
            .set_diff_option(CellDiffOption::ForcedWidth(width));
        for i in 1..w {
            buf[(x + i, y)].set_diff_option(CellDiffOption::Skip);
        }
    }
}

/// Tell the terminal that something needs the user (NEX-132): OSC 9 or
/// BEL, as `method` says. `text` is ngt's own, plain ASCII.
pub fn alert<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    method: ngt_core::alert::Method,
    text: &str,
) -> io::Result<()> {
    let out = terminal.backend_mut();
    out.write_all(method.bytes(text).as_bytes())?;
    out.flush()
}

/// What the terminal had to take since the last `take_written`: bytes,
/// and the time spent in `write` and `flush` (NEX-116).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Written {
    pub bytes: u64,
    pub time: Duration,
}

/// There is one terminal per process, like `ACTIVE` and `MOUSE_ON`.
static WRITTEN_BYTES: AtomicU64 = AtomicU64::new(0);
static WRITTEN_NS: AtomicU64 = AtomicU64::new(0);

/// What was written to the terminal since the last call.
pub fn take_written() -> Written {
    Written {
        bytes: WRITTEN_BYTES.swap(0, Ordering::Relaxed),
        time: Duration::from_nanos(WRITTEN_NS.swap(0, Ordering::Relaxed)),
    }
}

/// The terminal's writer, counting what each frame writes. It adds no
/// buffer: a write that waits for the terminal waits here, and the time
/// shows it. A frame's render time is its total minus this time.
pub struct Out<W = Stdout>(W);

impl<W: Write> Out<W> {
    pub fn new(inner: W) -> Self {
        Self(inner)
    }

    fn count(start: Instant, bytes: usize) {
        let ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        WRITTEN_NS.fetch_add(ns, Ordering::Relaxed);
        WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

impl<W: Write> Write for Out<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let start = Instant::now();
        let n = self.0.write(buf);
        Self::count(start, *n.as_ref().unwrap_or(&0));
        n
    }

    fn flush(&mut self) -> io::Result<()> {
        let start = Instant::now();
        let done = self.0.flush();
        Self::count(start, 0);
        done
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A terminal that takes 5 ms for each write and each flush.
    struct Slow(Vec<u8>);

    // The sleep stands for a terminal that reads slowly; no render thread.
    #[allow(clippy::disallowed_methods)]
    impl Write for Slow {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            std::thread::sleep(Duration::from_millis(5));
            self.0.extend_from_slice(buf);
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            std::thread::sleep(Duration::from_millis(5));
            Ok(())
        }
    }

    #[test]
    fn the_writer_counts_bytes_and_the_time_the_terminal_took() {
        let mut out = Out::new(Slow(Vec::new()));
        take_written();
        out.write_all(b"frame one").unwrap();
        out.flush().unwrap();
        let first = take_written();
        assert_eq!(first.bytes, 9);
        assert!(first.time >= Duration::from_millis(10), "{first:?}");
        assert_eq!(take_written(), Written::default());
        out.write_all(b"two").unwrap();
        assert_eq!(take_written().bytes, 3);
        assert_eq!(out.0.0, b"frame onetwo");
    }

    #[test]
    fn the_probe_answer_is_read_from_the_terminals_bytes() {
        let read = |b: &[u8]| probe_answer(b);
        let kitty = Answer {
            kitty: true,
            done: true,
        };
        let legacy = Answer {
            kitty: false,
            done: true,
        };
        // kitty, WezTerm, Ghostty: flags, then attributes.
        assert_eq!(read(b"\x1b[?0u\x1b[?62;22;52c"), kitty);
        // Terminal.app, tmux: attributes only.
        assert_eq!(read(b"\x1b[?1;2c"), legacy);
        // A focus report and a typed key before the answer.
        assert_eq!(read(b"\x1b[Ij\x1b[?1u\x1b[?64;1c"), kitty);
        // Not yet complete: split reads.
        assert_eq!(
            read(b"\x1b[?1u\x1b[?6"),
            Answer {
                kitty: true,
                done: false
            }
        );
        assert_eq!(read(b"\x1b[?"), Answer::default());
        assert_eq!(read(b""), Answer::default());
        // `CSI ? u` without flags is the query, never an answer.
        assert_eq!(read(b"\x1b[?u\x1b[?1;2c"), legacy);
    }
}

/// NEX-84: the link pass.
#[cfg(test)]
mod link_tests {
    use super::*;
    use ratatui::buffer::{Buffer, CellDiffOption};
    use ratatui::style::{Color, Style};

    const URL: &str = "https://github.com/cli/cli/pull/7";

    fn linked(text: &str, label: &str, url: &str) -> Buffer {
        let mut b = Buffer::with_lines([text]);
        let area = b.area;
        link(&mut b, &[(area, label.into(), url.into())]);
        b
    }

    /// The first place the label shows becomes one cell holding the whole
    /// link; the next frame without it draws every cell again.
    #[test]
    fn a_label_becomes_one_link_cell() {
        let b = linked(" x #7 title #7 ", "#7", URL);
        assert_eq!(
            b[(3, 0)].symbol(),
            "\x1b]8;;https://github.com/cli/cli/pull/7\x1b\\#7\x1b]8;;\x1b\\"
        );
        assert_eq!(
            b[(3, 0)].diff_option,
            CellDiffOption::ForcedWidth(std::num::NonZeroU16::new(2).unwrap())
        );
        assert_eq!(b[(4, 0)].diff_option, CellDiffOption::Skip);
        assert_eq!(b[(12, 0)].symbol(), "#", "only the first place");
        let plain = Buffer::with_lines([" x #7 title #7 "]);
        let redrawn: Vec<u16> = b.diff(&plain).iter().map(|(x, _, _)| *x).collect();
        assert_eq!(redrawn, [3, 4]);
    }

    /// NEX-133: a label inside a longer ref stays plain; one that ends
    /// at punctuation or a space links.
    #[test]
    fn a_label_inside_a_longer_ref_is_not_linked() {
        for text in [
            " dup of cli/cli#12345 ",
            " xcli/cli#1234 ",
            " cli/cli#1234_a ",
        ] {
            let plain = Buffer::with_lines([text]);
            assert_eq!(linked(text, "cli/cli#1234", URL), plain, "{text}");
        }
        for text in [" see cli/cli#1234, ", "cli/cli#1234", " (cli/cli#1234). "] {
            let b = linked(text, "cli/cli#1234", URL);
            assert!(
                b.content.iter().any(|c| c.symbol().starts_with("\x1b]8;;")),
                "{text}"
            );
        }
    }

    /// Only URLs of ngt's shape, and labels of plain cells that look
    /// alike: no escape can ride in, and no style is lost.
    #[test]
    fn only_built_urls_and_plain_labels_link() {
        let plain = Buffer::with_lines([" x #7 y "]);
        for url in [
            "http://github.com/cli/cli/pull/7",
            "https://github.com/cli/cli/pull/7\x1b]8;;https://evil.example",
            "https://github.com/a b",
        ] {
            assert_eq!(linked(" x #7 y ", "#7", url), plain, "{url:?}");
        }
        assert_eq!(linked(" x #7 y ", "#8", URL), plain, "not drawn");
        let mut two = Buffer::with_lines([" x #7 y "]);
        two[(4, 0)].set_style(Style::new().fg(Color::Red));
        let before = two.clone();
        let area = two.area;
        link(&mut two, &[(area, "#7".into(), URL.into())]);
        assert_eq!(two, before, "a label in two styles");
    }
}

/// NEX-114: keys typed before the probe's answer.
#[cfg(test)]
mod typed_tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn keys_around_the_answer_are_kept_in_order() {
        let none = |c| KeyEvent::new(c, KeyModifiers::NONE);
        let got = typed_keys(b"j\x1b[?0u\x1b[Bk\x1b[?1;2c/\r\x1b\x03\x1b[1;5A");
        assert_eq!(
            got,
            [
                none(KeyCode::Char('j')),
                none(KeyCode::Down),
                none(KeyCode::Char('k')),
                none(KeyCode::Char('/')),
                none(KeyCode::Enter),
                none(KeyCode::Esc),
                KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
            ]
        );
        assert!(typed_keys(b"\x1b[?1;2c").is_empty(), "the answer alone");
        assert_eq!(
            typed_keys(b"j\x1b[200~foo\r\x1b[201~k\x1b[200~bar"),
            [none(KeyCode::Char('j')), none(KeyCode::Char('k'))],
            "a paste, whole or cut, is not keys"
        );
        assert!(
            typed_keys("é\x1b[".as_bytes()).is_empty(),
            "UTF-8 and a cut sequence"
        );
    }
}
