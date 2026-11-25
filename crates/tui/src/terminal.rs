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

/// Ask the terminal what it is: its text and background colours (OSC 10
/// and 11) when `background`, its kitty keyboard flags when `kitty`, then the device
/// attributes, which every terminal answers (kitty's recommended
/// detection). Terminals answer in order, so an answer that comes after
/// the attributes was never coming (terminal-colorsaurus). `read_probe`
/// reads the answers on a worker, so the first frame does not wait for
/// them. Probe once per run: the answer holds after the editor and after
/// `fg`. Only the colours are asked again, on focus (`ask_colours`).
///
/// Pushing the flags always fails on Windows (crossterm #1022): there, do
/// not probe. tmux (3.6b checked) answers only the attributes query, so the
/// answer inside tmux is "no" on its own. tmux 3.4 and later answers the
/// background query itself (NEX-61).
pub fn send_probe(tui: &mut Tui, kitty: bool, background: bool) -> io::Result<()> {
    let out = tui.backend_mut();
    out.write_all(&probe(kitty, background))?;
    out.flush()
}

/// Ask the terminal for its text and background colours again (NEX-284),
/// when the window gains focus: the OS may have switched between dark and
/// light, and the terminal with it. The answer comes as keys
/// (`Events::colours_asked` reads it). No attributes query: crossterm
/// reads its answer itself, so it cannot end the wait.
pub fn ask_colours(tui: &mut Tui) -> io::Result<()> {
    let out = tui.backend_mut();
    out.write_all(ASK_BACKGROUND)?;
    out.flush()
}

/// The colour queries, text then background, ended with BEL:
/// rxvt-unicode ends its answer to a query ended with ST (`ESC \`) with
/// a lone ESC, and every terminal that reads OSC takes BEL
/// (terminal-colorsaurus, Neovim). The text colour gives the tones their
/// ink (NEX-252); terminals that answer one answer both.
const ASK_BACKGROUND: &[u8] = b"\x1b]10;?\x07\x1b]11;?\x07";
const ASK_KITTY: &[u8] = b"\x1b[?u";
const ASK_ATTRIBUTES: &[u8] = b"\x1b[c";

fn probe(kitty: bool, background: bool) -> Vec<u8> {
    let mut out = Vec::new();
    if background {
        out.extend_from_slice(ASK_BACKGROUND);
    }
    if kitty {
        out.extend_from_slice(ASK_KITTY);
    }
    out.extend_from_slice(ASK_ATTRIBUTES);
    out
}

/// Whether ngt may ask the terminal for its background (NEX-61), or why
/// not. Only with 24-bit colour (`COLORTERM`), which tints need; never
/// with `TERM=dumb`; never in GNU screen (`STY`, or `TERM=screen*`
/// outside tmux, as terminal-colorsaurus does), which answers the
/// attributes itself and passes the colour answer on late, out of order.
/// The TUI runs only with stdin and stdout on a terminal, so that holds.
/// ngt never sends `CSI ? 996 n` (the theme report): crossterm 0.29 keeps
/// an answer it does not know in its buffer and then drops every key
/// until a `u` or a `c`. `env` reads a variable.
pub fn may_ask_background(env: impl Fn(&str) -> Option<String>) -> Result<(), &'static str> {
    let set = |k: &str| env(k).filter(|v| !v.trim().is_empty());
    if !truecolor(&env) {
        return Err("COLORTERM is not truecolor or 24bit");
    }
    if set("TERM").is_none_or(|t| t.trim() == "dumb") {
        return Err("TERM is dumb or not set");
    }
    if set("STY").is_some() {
        return Err("GNU screen (STY is set)");
    }
    // screen over SSH leaves no `STY`; tmux can set `TERM=screen` too.
    if set("TERM").is_some_and(|t| t.trim().starts_with("screen")) && set("TMUX").is_none() {
        return Err("TERM is screen, outside tmux");
    }
    Ok(())
}

/// The terminal says it draws 24-bit colour: `COLORTERM` is `truecolor`
/// or `24bit`.
pub fn truecolor(env: impl Fn(&str) -> Option<String>) -> bool {
    env("COLORTERM").is_some_and(|v| {
        let v = v.trim();
        v.eq_ignore_ascii_case("truecolor") || v.eq_ignore_ascii_case("24bit")
    })
}

/// Read the answer to `send_probe` until `deadline`. Blocking: run it on
/// a worker, while nothing else reads the terminal (no `EventStream`).
/// When the deadline comes in the middle of a background answer, it reads
/// on for `PROBE_EXTRA` at most.
///
/// A late keyboard or attributes answer is harmless: crossterm reads
/// `CSI ? … u` and `CSI ? … c` as internal events, never as keys. A late
/// background answer is not: crossterm 0.29 does not read OSC, and it
/// arrives as keys (`Events::guard_late_reply`). Keys typed before the
/// answer arrives come back as `Probe::typed` (NEX-114): over SSH the
/// answer takes a round trip, and a key typed at the first frame was lost
/// every time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probe {
    pub kitty: bool,
    /// The answer to the background query, if it came before the
    /// attributes (NEX-61).
    pub background: Heard,
    /// The text colour, if its answer came before the attributes and
    /// could be read (NEX-252).
    pub foreground: Option<[u8; 3]>,
    /// The attributes answer did not come in time: answers can still come.
    pub late: bool,
    /// Where the bytes read stop in a background answer: its rest comes
    /// as keys.
    pub cut: Cut,
    /// Keys read with the answer, in order.
    pub typed: Vec<crossterm::event::KeyEvent>,
}

impl Probe {
    /// A background answer can still come as keys (NEX-61): the
    /// attributes answer was late, the bytes stop in an answer, or no
    /// answer came at all. A layer that answers the attributes itself
    /// (GNU screen over SSH) passes the colour answer on later. tmux
    /// (`tmux`: `TMUX` is set) answers the attributes itself and never
    /// passes the colour query on: from 3.4 it answers that itself too,
    /// before the attributes, and 3.2 to 3.3a never do. So in tmux an
    /// attributes answer in time with no colour answer means none comes;
    /// the guard held Esc 100 ms for the first 10 s there (NEX-213).
    pub fn may_answer_late(&self, tmux: bool) -> bool {
        self.late || self.cut != Cut::None || (self.background == Heard::Nothing && !tmux)
    }
}

/// Where the probe's bytes stop in a background answer (NEX-61).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Cut {
    /// Not in one.
    #[default]
    None,
    /// Inside the answer. `esc`: the last byte is the ESC of its end
    /// (`ESC \`), so a `\` ends it.
    Inside { esc: bool },
    /// The last byte is a lone ESC: the start of an answer, or the Esc
    /// key. It is not replayed as a key; the guard holds it.
    Esc,
}

/// What the terminal said about its background.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Heard {
    /// No answer before the attributes answer (or before the deadline).
    #[default]
    Nothing,
    /// An answer ngt cannot read.
    Unreadable,
    Colour(crate::theme::Backdrop),
}

/// How long `read_probe` reads on when the deadline comes in the middle
/// of a background answer.
pub const PROBE_EXTRA: Duration = Duration::from_millis(100);

/// `PROBE_EXTRA`; debug builds take `NGT_DEBUG_PROBE_EXTRA_MS`, so a test
/// has room to send the rest of an answer.
fn probe_extra() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("NGT_DEBUG_PROBE_EXTRA_MS")
        .ok()
        .and_then(|v| v.trim().parse().ok())
    {
        return Duration::from_millis(ms);
    }
    PROBE_EXTRA
}

/// `background`: the probe asked for the background.
#[cfg(unix)]
pub fn read_probe(deadline: Instant, background: bool) -> Probe {
    use rustix::event::{PollFd, PollFlags, Timespec, poll};
    use rustix::io::Errno;

    let stdin = io::stdin();
    let mut got = Vec::new();
    let mut buf = [0u8; 256];
    let mut deadline = deadline;
    let mut extended = false;
    let extra = probe_extra();
    loop {
        let answer = probe_answer(&got, background);
        if answer.done {
            return finish(&got, answer);
        }
        // A key is more urgent than capability detection. Keep one reader
        // of stdin, then replay the key through the normal event loop.
        // The existing guard still consumes a background answer sent late.
        if answer.cut == Cut::None && !typed_keys(&got).is_empty() {
            tracing::info!(bytes = got.len(), "terminal probe handed back for input");
            return finish(&got, answer);
        }
        let mut left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() && answer.cut != Cut::None && !extended {
            // The terminal may be in the middle of its answer (NEX-61).
            extended = true;
            deadline = Instant::now() + extra;
            left = extra;
        }
        // A paste can arrive here; stop reading it after a little.
        if left.is_zero() || got.len() > 1024 {
            tracing::info!(bytes = got.len(), "no answer to the terminal probe in time");
            return finish(&got, answer);
        }
        let mut fds = [PollFd::new(&stdin, PollFlags::IN)];
        let wait = Timespec::try_from(left).ok();
        let failed = |answer: Answer| Answer {
            kitty: false,
            done: false,
            ..answer
        };
        match poll(&mut fds, wait.as_ref()) {
            Ok(0) => {}
            Ok(_) => match rustix::io::read(&stdin, &mut buf) {
                Ok(0) => return finish(&got, failed(answer)),
                Ok(n) => got.extend_from_slice(&buf[..n]),
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(e) => {
                    tracing::warn!("cannot read the terminal probe's answer: {e}");
                    return finish(&got, failed(answer));
                }
            },
            Err(Errno::INTR) => {}
            Err(e) => {
                tracing::warn!("cannot wait for the terminal probe's answer: {e}");
                return finish(&got, failed(answer));
            }
        }
    }
}

/// The probe's result from the bytes read and what they answered. A
/// lone ESC at the end goes to the guard, not to the replayed keys.
#[cfg(unix)]
fn finish(got: &[u8], answer: Answer) -> Probe {
    let keys = match answer.cut {
        Cut::Esc => &got[..got.len() - 1],
        _ => got,
    };
    Probe {
        kitty: answer.kitty,
        background: answer.background,
        foreground: answer.foreground,
        late: !answer.done,
        cut: answer.cut,
        typed: typed_keys(keys),
    }
}

#[cfg(not(unix))]
pub fn read_probe(_deadline: Instant, _background: bool) -> Probe {
    Probe::default()
}

/// The background as the TUI uses it, and why, from the probe's answer
/// to a background query (NEX-61): its kind and colour, and the text
/// colour when the terminal said it too (NEX-252). Unknown is `None`: no
/// tint and no tones, never a guess.
pub fn background_of(probe: &Probe) -> (Option<crate::theme::Backdrop>, &'static str) {
    match probe.background {
        Heard::Colour(b) => (
            Some(crate::theme::Backdrop {
                fg: probe.foreground,
                ..b
            }),
            "the terminal answered",
        ),
        Heard::Unreadable => (None, "the terminal's answer is unreadable"),
        Heard::Nothing if probe.late => (None, "no answer in time"),
        Heard::Nothing => (None, "no answer before the device attributes"),
    }
}

/// Where an OSC string that starts at `body` (after `ESC ]`) ends: its
/// length and the bytes to skip with the terminator. BEL or ST
/// (`ESC \`) ends it; another ESC cuts it off, as in terminals. `None`:
/// not complete yet.
fn osc_end(body: &[u8]) -> Option<(usize, usize)> {
    let at = body.iter().position(|&b| b == 0x07 || b == 0x1b)?;
    match (body[at], body.get(at + 1)) {
        (0x07, _) => Some((at, at + 1)),
        (_, Some(b'\\')) => Some((at, at + 2)),
        (_, Some(_)) => Some((at, at)),
        (_, None) => None,
    }
}

/// The background colour of an OSC 11 answer: its colour (`colour`) and
/// its kind. Dark when its perceived lightness (CIE L*) is at most 50 of
/// 100.
pub(crate) fn background_colour(spec: &[u8]) -> Option<crate::theme::Backdrop> {
    let (rgb, unit) = colour(spec)?;
    // sRGB to linear light, relative luminance, then CIE L*.
    let linear = |c: f64| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let y = 0.2126 * linear(unit[0]) + 0.7152 * linear(unit[1]) + 0.0722 * linear(unit[2]);
    let lightness = if y <= 216.0 / 24389.0 {
        y * 24389.0 / 27.0
    } else {
        y.cbrt() * 116.0 - 16.0
    };
    let kind = if lightness <= 50.0 {
        crate::theme::Background::Dark
    } else {
        crate::theme::Background::Light
    };
    Some(crate::theme::Backdrop {
        kind,
        rgb,
        fg: None,
    })
}

/// A colour of an OSC 10 or 11 answer, `rgb:R/G/B` or `rgba:R/G/B/A`,
/// 1 to 4 hex digits per channel (XParseColor): as 8-bit sRGB, and as
/// channels from 0 to 1.
pub(crate) fn colour(spec: &[u8]) -> Option<([u8; 3], [f64; 3])> {
    let spec = std::str::from_utf8(spec).ok()?;
    let (kind, rest) = spec.split_once(':')?;
    let parts: Vec<&str> = rest.split('/').collect();
    let wanted = match kind {
        "rgb" => 3,
        "rgba" => 4,
        _ => return None,
    };
    if parts.len() != wanted {
        return None;
    }
    let channel = |p: &str| -> Option<f64> {
        if !(1..=4).contains(&p.len()) || !p.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let max = (1u32 << (4 * p.len())) - 1;
        Some(f64::from(u32::from_str_radix(p, 16).ok()?) / f64::from(max))
    };
    let unit = [channel(parts[0])?, channel(parts[1])?, channel(parts[2])?];
    if wanted == 4 {
        channel(parts[3])?;
    }
    let byte = |c: f64| (c * 255.0).round() as u8;
    Some(([byte(unit[0]), byte(unit[1]), byte(unit[2])], unit))
}

/// The keys among bytes read with the probe's answer: printable ASCII,
/// Enter, Tab, Backspace, Esc, the arrows, Home, End and Ctrl+letter.
/// The answers and any other sequence are dropped (NEX-114), and so is
/// a bracketed paste: its text is not keys (NEX-139), and an OSC answer,
/// whole or cut (NEX-61).
fn typed_keys(bytes: &[u8]) -> Vec<crossterm::event::KeyEvent> {
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    let mut out = Vec::new();
    let mut i = 0;
    let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
    while let Some(&b) = bytes.get(i) {
        i += 1;
        match b {
            0x1b if bytes.get(i) == Some(&b']') => {
                let Some((_, skip)) = osc_end(&bytes[i + 1..]) else {
                    break;
                };
                i += 1 + skip;
            }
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
    /// Its background answer (`OSC 11 ; … BEL` or `ST`), only if it came
    /// before the attributes answer (NEX-61).
    background: Heard,
    /// Its text colour (`OSC 10`), on the same terms (NEX-252).
    foreground: Option<[u8; 3]>,
    /// It answered the attributes query (`CSI ? … c`), which comes last.
    done: bool,
    /// Where the bytes stop in an answer.
    cut: Cut,
}

/// `background`: the probe asked for it, so a lone ESC at the end can
/// start its answer.
#[cfg(unix)]
fn probe_answer(bytes: &[u8], background: bool) -> Answer {
    let mut answer = Answer::default();
    let mut i = 0;
    while let Some(at) = bytes[i..].iter().position(|&b| b == 0x1b) {
        i += at + 1;
        match bytes.get(i) {
            Some(b']') => {
                let body = &bytes[i + 1..];
                let Some((len, skip)) = osc_end(body) else {
                    answer.cut = Cut::Inside {
                        esc: bytes.last() == Some(&0x1b),
                    };
                    break;
                };
                // An answer after the attributes is out of order: GNU
                // screen relays it late. Only the first counts.
                if let Some(colour) = body[..len].strip_prefix(b"11;")
                    && !answer.done
                    && answer.background == Heard::Nothing
                {
                    answer.background =
                        background_colour(colour).map_or(Heard::Unreadable, Heard::Colour);
                }
                if let Some(spec) = body[..len].strip_prefix(b"10;")
                    && !answer.done
                    && answer.foreground.is_none()
                {
                    answer.foreground = colour(spec).map(|(rgb, _)| rgb);
                }
                i += 1 + skip;
            }
            Some(b'[') if bytes.get(i + 1) == Some(&b'?') => {
                let rest = &bytes[i + 2..];
                let params = rest
                    .iter()
                    .take_while(|b| b.is_ascii_digit() || **b == b';')
                    .count();
                match rest.get(params) {
                    Some(b'u') if params > 0 => answer.kitty = true,
                    Some(b'c') => answer.done = true,
                    _ => {}
                }
                i += 2 + params;
            }
            None if background => answer.cut = Cut::Esc,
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
///
/// With `Out` the whole frame, end marker included, reaches the terminal
/// in one write (NEX-218): ratatui flushes after its cursor commands,
/// inside the frame, and `Out` holds those flushes. A frame with no
/// change is not written (doc 56).
pub fn draw_synced<W: Write>(
    terminal: &mut Terminal<CrosstermBackend<W>>,
    render: impl FnOnce(&mut Frame),
) -> io::Result<()> {
    queue!(terminal.backend_mut(), BeginSynchronizedUpdate)?;
    let drawn = {
        let _open = FrameOpen::new();
        terminal.draw(render).map(|_| ())
    };
    // End the update even if the draw failed, so the screen does not freeze.
    let ended = execute!(terminal.backend_mut(), EndSynchronizedUpdate);
    drawn.and(ended)
}

thread_local! {
    /// `draw_synced` draws a frame on this thread: `Out` keeps its bytes
    /// until the end marker.
    static FRAME_OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Marks a frame as open while it lives, also when the render panics.
struct FrameOpen(bool);

impl FrameOpen {
    fn new() -> Self {
        Self(FRAME_OPEN.replace(true))
    }
}

impl Drop for FrameOpen {
    fn drop(&mut self) {
        FRAME_OPEN.set(self.0);
    }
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
/// only when every cell of it looks alike. A label is plain ASCII, with
/// the cut mark of a cut ref (#643). Call it after the views drew,
/// only for a real terminal: snapshots stay free of escapes.
pub fn link(buf: &mut ratatui::buffer::Buffer, links: &[(Rect, String, String)]) {
    use ratatui::buffer::CellDiffOption;
    let mark = crate::theme::Icons::for_set(ngt_core::config::IconSet::Unicode).ellipsis;
    for (area, label, url) in links {
        // One cell a char, as the check below makes sure.
        let chars: Vec<char> = label.chars().collect();
        let Ok(w) = u16::try_from(chars.len()) else {
            continue;
        };
        let Some(width) = std::num::NonZeroU16::new(w) else {
            continue;
        };
        if !ngt_core::web::is_built(url)
            || !chars
                .iter()
                .all(|c| *c == ' ' || c.is_ascii_graphic() || mark.chars().eq([*c]))
        {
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
                        && chars.iter().enumerate().all(|(i, c)| {
                            let cell = &buf[(x + i as u16, y)];
                            cell.symbol().chars().eq([*c]) && cell.style() == style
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
/// and the time the terminal took to take them (NEX-116).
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

/// The terminal's writer, counting what each frame writes. It keeps the
/// bytes and writes them at `flush`, in one write (NEX-218): a frame went
/// out in about 9 writes of 1 KB, the size of `Stdout`'s own buffer.
/// Every path that writes flushes (`execute!`, ratatui's draw,
/// `draw_synced`). A write that waits for the terminal waits in `flush`,
/// and the time shows it. A frame's render time is its total minus this
/// time.
///
/// A frame that changes nothing on screen does not reach the terminal at
/// all (doc 56): most updates of an idle session draw one.
pub struct Out<W = Stdout> {
    inner: W,
    kept: Vec<u8>,
    marks: Marks,
    /// What the last frame that was sent said of the cursor. `None`: not
    /// a frame, so the next frame is sent whatever it holds.
    cursor: Option<Vec<u8>>,
}

/// The bytes around the parts of a frame, as the backend writes them.
struct Marks {
    begin: Vec<u8>,
    end: Vec<u8>,
    /// After the last changed cell; alone when no cell changed.
    resets: Vec<u8>,
}

impl Marks {
    fn new() -> Self {
        use ratatui::backend::Backend;
        let (mut begin, mut end, mut resets) = (Vec::new(), Vec::new(), Vec::new());
        // A `Vec` takes every write.
        let _ = queue!(begin, BeginSynchronizedUpdate);
        let _ = queue!(end, EndSynchronizedUpdate);
        let _ = CrosstermBackend::new(&mut resets).draw(std::iter::empty());
        Self { begin, end, resets }
    }

    /// Of a whole frame: whether a cell changed, and what it says of the
    /// cursor. `None`: these bytes are something else.
    fn frame<'a>(&self, bytes: &'a [u8]) -> Option<(bool, &'a [u8])> {
        let inner = bytes.strip_prefix(&self.begin[..])?;
        let inner = inner.strip_suffix(&self.end[..])?;
        let n = self.resets.len();
        if n == 0 {
            return None;
        }
        // Near the end: only the cursor comes after it.
        let at = inner.windows(n).rposition(|w| w == self.resets)?;
        Some((at > 0, &inner[at + n..]))
    }
}

/// A 200x50 frame of the full list is about 9 KB; one that repaints every
/// cell in 24-bit colour is larger. The buffer grows as needed.
const OUT_CAPACITY: usize = 32 * 1024;

impl<W: Write> Out<W> {
    pub fn new(inner: W) -> Self {
        Self {
            inner,
            kept: Vec::with_capacity(OUT_CAPACITY),
            marks: Marks::new(),
            cursor: None,
        }
    }

    /// The kept bytes are a frame like the one before it: no cell changed,
    /// and the cursor is where it was.
    fn changes_nothing(&mut self) -> bool {
        if self.kept.is_empty() {
            return false;
        }
        let Some((drew, cursor)) = self.marks.frame(&self.kept) else {
            self.cursor = None;
            return false;
        };
        if !drew && self.cursor.as_deref() == Some(cursor) {
            return true;
        }
        self.cursor = Some(cursor.to_vec());
        false
    }

    fn count(start: Instant, bytes: usize) {
        let ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
        WRITTEN_NS.fetch_add(ns, Ordering::Relaxed);
        WRITTEN_BYTES.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

impl<W: Write> Write for Out<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.kept.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        // Inside a frame: the end marker's flush writes it whole.
        if FRAME_OPEN.get() {
            return Ok(());
        }
        // A panic restored the terminal first (the panic hook). The rest
        // of a frame, or ratatui's `Drop`, must not reach the shell's
        // screen: a start marker without its end freezes the screen.
        if std::thread::panicking() {
            self.kept.clear();
            return Ok(());
        }
        if self.changes_nothing() {
            self.kept.clear();
            return Ok(());
        }
        let start = Instant::now();
        let written = if self.kept.is_empty() {
            Ok(())
        } else {
            self.inner.write_all(&self.kept)
        };
        let done = written.and_then(|()| self.inner.flush());
        if done.is_err() {
            // The terminal may not have it.
            self.cursor = None;
        }
        Self::count(start, self.kept.len());
        // After a failed write the bytes are not sent again: the next
        // frame draws on its own.
        self.kept.clear();
        // One repaint of a huge screen in 24-bit colour can be MBs; do
        // not keep that for the rest of the run.
        if self.kept.capacity() > 4 * OUT_CAPACITY {
            self.kept.shrink_to(OUT_CAPACITY);
        }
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

    /// The written counts are one per process: tests that write through
    /// `Out` run one at a time.
    static COUNTED: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // Test only: the lock orders whole tests, never a frame.
    #[allow(clippy::disallowed_methods)]
    fn counted() -> std::sync::MutexGuard<'static, ()> {
        COUNTED.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[test]
    fn the_writer_counts_bytes_and_the_time_the_terminal_took() {
        let _one_at_a_time = counted();
        let mut out = Out::new(Slow(Vec::new()));
        take_written();
        out.write_all(b"frame one").unwrap();
        out.flush().unwrap();
        let first = take_written();
        assert_eq!(first.bytes, 9);
        assert!(first.time >= Duration::from_millis(10), "{first:?}");
        assert_eq!(take_written(), Written::default());
        out.write_all(b"two").unwrap();
        assert_eq!(take_written().bytes, 0, "kept until the flush");
        assert_eq!(out.inner.0, b"frame one");
        out.flush().unwrap();
        assert_eq!(take_written().bytes, 3);
        assert_eq!(out.inner.0, b"frame onetwo");
    }

    /// Each write that reaches the terminal, in order.
    #[derive(Clone, Default)]
    struct Writes(std::rc::Rc<std::cell::RefCell<Vec<Vec<u8>>>>);

    impl Write for Writes {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0.borrow_mut().push(buf.to_vec());
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    const BEGIN: &[u8] = b"\x1b[?2026h";
    const END: &[u8] = b"\x1b[?2026l";

    fn fixed(out: Out<impl Write>) -> Terminal<CrosstermBackend<Out<impl Write>>> {
        let viewport = ratatui::Viewport::Fixed(Rect::new(0, 0, 200, 50));
        Terminal::with_options(
            CrosstermBackend::new(out),
            ratatui::TerminalOptions { viewport },
        )
        .unwrap()
    }

    /// Every cell, in a colour of its own: a frame of more than 20 KB.
    fn fill(frame: &mut Frame, c: char) {
        let area = frame.area();
        let buf = frame.buffer_mut();
        for y in area.top()..area.bottom() {
            for x in area.left()..area.right() {
                let colour = ratatui::style::Color::Indexed(((x + y) % 200) as u8);
                buf[(x, y)].set_char(c).set_fg(colour);
            }
        }
    }

    /// NEX-218: a frame reaches the terminal in one write, between its
    /// markers, also when the frame shows the cursor (`[ui] cursor =
    /// "selection"`). `Stdout` holds a `LineWriter` of 1 KB, as here.
    #[test]
    fn a_frame_reaches_the_terminal_in_one_write() {
        let _one_at_a_time = counted();
        let writes = Writes::default();
        let mut term = fixed(Out::new(io::LineWriter::new(writes.clone())));
        for (c, cursor) in [('a', None), ('b', Some((1, 3))), ('c', None)] {
            writes.0.borrow_mut().clear();
            draw_synced(&mut term, |frame| {
                fill(frame, c);
                if let Some((x, y)) = cursor {
                    frame.set_cursor_position((x, y));
                }
            })
            .unwrap();
            let writes = writes.0.borrow();
            assert_eq!(writes.len(), 1, "frame {c}: {} writes", writes.len());
            let frame = &writes[0];
            assert!(frame.len() > 20_000, "frame {c}: {} bytes", frame.len());
            assert!(
                frame.starts_with(BEGIN) && frame.ends_with(END),
                "frame {c}"
            );
            assert_eq!(find(frame, END), Some(frame.len() - END.len()), "frame {c}");
        }
    }

    /// A frame that changes nothing is not written and not flushed (doc
    /// 56); one that changes a cell, its colours or the cursor alone is,
    /// and so is the first after other bytes.
    #[test]
    fn a_frame_that_changes_nothing_is_not_written() {
        let _one_at_a_time = counted();
        #[derive(Clone, Default)]
        struct Both(Writes, std::rc::Rc<std::cell::Cell<usize>>);
        impl Write for Both {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.1.set(self.1.get() + 1);
                Ok(())
            }
        }
        let both = Both::default();
        let mut term = fixed(Out::new(both.clone()));
        type Cursor = Option<(u16, u16)>;
        let mut draw = |text: &str, red: bool, cursor: Cursor| -> (usize, usize, u64) {
            let before = (both.0.0.borrow().len(), both.1.get());
            take_written();
            draw_synced(&mut term, |frame| {
                let area = frame.area();
                let mut style = ratatui::style::Style::new();
                if red {
                    style = style.fg(ratatui::style::Color::Red);
                }
                frame.buffer_mut().set_string(area.x, area.y, text, style);
                if let Some(at) = cursor {
                    frame.set_cursor_position(at);
                }
            })
            .unwrap();
            let after = (both.0.0.borrow().len(), both.1.get());
            let bytes = take_written().bytes;
            (after.0 - before.0, after.1 - before.1, bytes)
        };
        let none = (0, 0, 0);
        let one = |got: (usize, usize, u64)| assert!(got.0 == 1 && got.2 > 0, "{got:?}");
        one(draw("", false, None));
        assert_eq!(draw("", false, None), none, "an empty first frame");
        one(draw("a", false, None));
        assert_eq!(draw("a", false, None), none);
        assert_eq!(draw("a", false, None), none, "and again");
        one(draw("b", false, None));
        one(draw("b", true, None));
        assert_eq!(draw("b", true, None), none);
        // The cursor alone: shown, moved, and hidden again.
        for cursor in [Some((1, 0)), Some((2, 0)), None] {
            one(draw("b", true, cursor));
            assert_eq!(draw("b", true, cursor), none, "{cursor:?}");
        }
        // Back to what it was two frames ago.
        one(draw("a", true, None));
        one(draw("b", true, None));
        assert_eq!(draw("b", true, None), none);
        // After other bytes (the clipboard) the next frame is sent.
        send_to_clipboard(&mut term, "text").unwrap();
        let mut draw = |text: &str| -> usize {
            let before = both.0.0.borrow().len();
            let style = ratatui::style::Style::new().fg(ratatui::style::Color::Red);
            draw_synced(&mut term, |frame| {
                frame.buffer_mut().set_string(0, 0, text, style);
            })
            .unwrap();
            both.0.0.borrow().len() - before
        };
        assert_eq!(draw("b"), 1);
        assert_eq!(draw("b"), 0);
    }

    /// A frame whose write failed is not taken as sent.
    #[test]
    fn a_frame_after_a_failed_write_is_written() {
        let _one_at_a_time = counted();
        #[derive(Clone, Default)]
        struct Fails(Writes, std::rc::Rc<std::cell::Cell<bool>>);
        impl Write for Fails {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                if self.1.get() {
                    return Err(io::Error::other("gone"));
                }
                self.0.write(buf)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let fails = Fails::default();
        let mut term = fixed(Out::new(fails.clone()));
        draw_synced(&mut term, |frame| fill(frame, 'a')).unwrap();
        fails.1.set(true);
        assert!(draw_synced(&mut term, |frame| fill(frame, 'b')).is_err());
        fails.1.set(false);
        let before = fails.0.0.borrow().len();
        draw_synced(&mut term, |frame| fill(frame, 'b')).unwrap();
        assert_eq!(fails.0.0.borrow().len() - before, 1);
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }

    /// NEX-218: a render that panics leaves its start marker unsent. The
    /// panic hook restored the terminal; ratatui's `Drop` then shows the
    /// cursor, and that flush must not send the rest of the frame.
    #[test]
    fn a_panic_in_a_frame_sends_none_of_it() {
        let _one_at_a_time = counted();
        let writes = Writes::default();
        let mut term = fixed(Out::new(writes.clone()));
        draw_synced(&mut term, |frame| fill(frame, 'a')).unwrap();
        assert_eq!(writes.0.borrow().len(), 1);
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            draw_synced(&mut term, |_| panic!("a view failed")).unwrap();
        }));
        assert!(caught.is_err());
        assert_eq!(writes.0.borrow().len(), 1, "sent after the panic");
        assert!(!FRAME_OPEN.get());
    }

    #[test]
    fn the_probe_answer_is_read_from_the_terminals_bytes() {
        let read = |b: &[u8]| probe_answer(b, false);
        let kitty = Answer {
            kitty: true,
            done: true,
            ..Answer::default()
        };
        let legacy = Answer {
            done: true,
            ..Answer::default()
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
                ..Answer::default()
            }
        );
        assert_eq!(read(b"\x1b[?"), Answer::default());
        assert_eq!(read(b""), Answer::default());
        // `CSI ? u` without flags is the query, never an answer.
        assert_eq!(read(b"\x1b[?u\x1b[?1;2c"), legacy);
    }

    use crate::theme::Backdrop;
    use crate::theme::Background::{Dark, Light};

    /// NEX-61: the background query goes first, so its answer comes
    /// before the attributes answer, which comes last.
    #[test]
    fn the_probe_asks_for_the_background_first() {
        assert_eq!(
            probe(true, true),
            b"\x1b]10;?\x07\x1b]11;?\x07\x1b[?u\x1b[c"
        );
        assert_eq!(probe(false, true), b"\x1b]10;?\x07\x1b]11;?\x07\x1b[c");
        assert_eq!(probe(true, false), b"\x1b[?u\x1b[c");
    }

    /// NEX-61: BEL or ST ends the answer; channels have 1 to 4 digits;
    /// anything else is unreadable, never a guess.
    #[test]
    fn the_background_answer_is_read_with_either_end() {
        let heard = |b: &[u8]| {
            let a = probe_answer(b, true);
            assert!(
                a.done && a.cut == Cut::None,
                "{:?}",
                String::from_utf8_lossy(b)
            );
            a.background
        };
        // Terminal.app ends with BEL; xterm and kitty end as asked.
        assert_eq!(
            heard(b"\x1b]11;rgb:0000/0000/0000\x07\x1b[?1;2c"),
            Heard::Colour(Backdrop {
                kind: Dark,
                rgb: [0, 0, 0],
                fg: None
            })
        );
        assert_eq!(
            heard(b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\\x1b[?0u\x1b[?62;22c"),
            Heard::Colour(Backdrop {
                kind: Light,
                rgb: [255, 255, 255],
                fg: None
            })
        );
        assert_eq!(heard(b"\x1b]11;foo\x07\x1b[?1;2c"), Heard::Unreadable);
        // No answer: the terminal does not read OSC 11.
        assert_eq!(heard(b"\x1b[?1;2c"), Heard::Nothing);
        for (spec, want) in [
            ("rgb:f/f/f", Some(Light)),
            ("rgb:00/00/00", Some(Dark)),
            ("rgb:fff/fff/fff", Some(Light)),
            // Catppuccin Mocha and Solarized Light.
            ("rgb:1e1e/1e1e/2e2e", Some(Dark)),
            ("rgb:fdfd/f6f6/e3e3", Some(Light)),
            // Either side of L* 50.
            ("rgb:7777/7777/7777", Some(Light)),
            ("rgb:7676/7676/7676", Some(Dark)),
            ("rgba:0000/0000/0000/ffff", Some(Dark)),
            ("RGB:0/0/0", None),
            ("rgb:gg/00/00", None),
            ("rgb:00/00", None),
            ("rgb:00/00/00/00", None),
            ("rgba:00/00/00", None),
            ("rgb:12345/0/0", None),
            ("rgb:/0/0", None),
            ("#000000", None),
            ("", None),
        ] {
            assert_eq!(
                background_colour(spec.as_bytes()).map(|b| b.kind),
                want,
                "{spec}"
            );
        }
    }

    /// NEX-252: the text colour answer (OSC 10) comes with the
    /// background's; both give the tones. Channels of 1 to 4 digits scale
    /// to 8 bits; a text colour after the attributes does not count.
    #[test]
    fn the_text_colour_comes_with_the_background() {
        let a = probe_answer(
            b"\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\\x1b]11;rgb:1e1e/1e1e/2e2e\x07\x1b[?1;2c",
            true,
        );
        assert!(a.done);
        assert_eq!(a.foreground, Some([0xcd, 0xd6, 0xf4]));
        let probe = Probe {
            background: a.background,
            foreground: a.foreground,
            ..Probe::default()
        };
        let (backdrop, _) = background_of(&probe);
        let backdrop = backdrop.expect("answered");
        assert_eq!(backdrop.kind, Dark);
        assert_eq!(
            backdrop.colours(),
            Some(crate::theme::Colours {
                fg: [0xcd, 0xd6, 0xf4],
                bg: [0x1e, 0x1e, 0x2e]
            })
        );
        // No text colour: the kind, but no colours for the tones.
        let a = probe_answer(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x07\x1b[?1;2c", true);
        assert_eq!(a.foreground, None);
        let late = probe_answer(
            b"\x1b]11;rgb:0/0/0\x07\x1b[?1;2c\x1b]10;rgb:f/f/f\x07",
            true,
        );
        assert_eq!(late.foreground, None);
        for (spec, want) in [
            ("rgb:1/8/f", [0x11, 0x88, 0xff]),
            ("rgb:15/19/1f", [0x15, 0x19, 0x1f]),
            ("rgb:151/191/1f1", [0x15, 0x19, 0x1f]),
            ("rgb:1515/1919/1f1f", [0x15, 0x19, 0x1f]),
        ] {
            assert_eq!(colour(spec.as_bytes()).map(|c| c.0), Some(want), "{spec}");
        }
    }

    /// NEX-61: an answer after the attributes answer is out of order (GNU
    /// screen relays it late) and does not count.
    #[test]
    fn a_background_answer_after_the_attributes_is_ignored() {
        let a = probe_answer(b"\x1b[?1;2c\x1b]11;rgb:0000/0000/0000\x07", true);
        assert!(a.done);
        assert_eq!(a.background, Heard::Nothing);
        let probe = Probe {
            background: a.background,
            late: !a.done,
            ..Probe::default()
        };
        assert_eq!(
            background_of(&probe),
            (None, "no answer before the device attributes")
        );
        let late = Probe {
            late: true,
            ..Probe::default()
        };
        assert_eq!(background_of(&late), (None, "no answer in time"));
        let found = Probe {
            background: Heard::Colour(Backdrop {
                kind: Light,
                rgb: [255, 255, 255],
                fg: None,
            }),
            ..Probe::default()
        };
        assert_eq!(
            background_of(&found),
            (
                Some(Backdrop {
                    kind: Light,
                    rgb: [255, 255, 255],
                    fg: None
                }),
                "the terminal answered"
            )
        );
    }

    /// NEX-61: a read that ends inside the answer, even on its ESC, waits
    /// for the rest.
    #[test]
    fn a_cut_background_answer_is_open() {
        for cut in [
            &b"\x1b]11;rgb:00"[..],
            b"\x1b]11;rgb:0000/0000/0000\x1b",
            b"\x1b]",
        ] {
            let a = probe_answer(cut, true);
            assert!(
                matches!(a.cut, Cut::Inside { .. }) && !a.done,
                "{:?}",
                String::from_utf8_lossy(cut)
            );
        }
        let a = probe_answer(b"\x1b]11;rgb:0000/0000/0000\x1b\\", true);
        assert_eq!(
            (a.cut, a.background),
            (
                Cut::None,
                Heard::Colour(Backdrop {
                    kind: Dark,
                    rgb: [0, 0, 0],
                    fg: None
                })
            )
        );
        // A read cut between the ESC and the `\` of the end.
        let a = probe_answer(b"\x1b]11;rgb:0/0/0\x1b", true);
        assert_eq!(a.cut, Cut::Inside { esc: true });
        assert_eq!(
            probe_answer(b"\x1b]11;rgb:0", true).cut,
            Cut::Inside { esc: false }
        );
    }

    /// NEX-61 review: a read that stops just after the answer's first ESC.
    /// That ESC is held for the guard, never replayed as the Esc key;
    /// without the background query it is the Esc key.
    #[test]
    fn a_lone_esc_at_the_end_goes_to_the_guard() {
        let a = probe_answer(b"j\x1b", true);
        assert_eq!((a.cut, a.done), (Cut::Esc, false));
        let probe = finish(b"j\x1b", a);
        let j = crossterm::event::KeyEvent::new(
            crossterm::event::KeyCode::Char('j'),
            crossterm::event::KeyModifiers::NONE,
        );
        assert_eq!(probe.typed, [j]);
        assert_eq!(probe.cut, Cut::Esc);
        assert!(probe.may_answer_late(false));
        // After the attributes answer, too: a layer may relay it late.
        assert_eq!(probe_answer(b"\x1b[?1;2c\x1b", true).cut, Cut::Esc);
        let a = probe_answer(b"j\x1b", false);
        assert_eq!(a.cut, Cut::None);
        assert_eq!(finish(b"j\x1b", a).typed.len(), 2, "j and Esc");
    }

    /// NEX-61 review: the guard is needed whenever an answer can still
    /// come: a late attributes answer, a cut answer, or none at all (GNU
    /// screen over SSH answers the attributes at once and relays the
    /// colour later).
    #[test]
    fn a_late_answer_is_expected_unless_one_came_whole() {
        let probe = |b: &[u8]| finish(b, probe_answer(b, true));
        assert!(
            probe(b"\x1b[?1;2c").may_answer_late(false),
            "attributes only"
        );
        assert!(probe(b"").may_answer_late(false), "nothing in time");
        assert!(
            probe(b"\x1b[?1;2c\x1b]11;rgb:0").may_answer_late(false),
            "cut after"
        );
        // NEX-213: tmux never passes the colour query on, so attributes
        // in time with no colour answer mean none comes. A cut answer or
        // late attributes still can.
        assert!(!probe(b"\x1b[?1;2c").may_answer_late(true), "tmux");
        assert!(probe(b"").may_answer_late(true), "tmux, nothing in time");
        assert!(
            probe(b"\x1b[?1;2c\x1b]11;rgb:0").may_answer_late(true),
            "tmux, cut after"
        );
        assert!(!probe(b"\x1b]11;rgb:0/0/0\x07\x1b[?1;2c").may_answer_late(false));
        assert!(!probe(b"\x1b]11;nope\x07\x1b[?1;2c").may_answer_late(false));
    }

    /// NEX-61: ngt asks only with 24-bit colour, a real `TERM` and
    /// outside GNU screen.
    #[test]
    fn the_background_is_asked_only_where_it_is_safe() {
        let with = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        let ok: &[_] = &[("COLORTERM", "truecolor"), ("TERM", "xterm-256color")];
        assert_eq!(may_ask_background(with(ok)), Ok(()));
        assert_eq!(
            may_ask_background(with(&[("COLORTERM", "24bit"), ("TERM", "tmux-256color")])),
            Ok(())
        );
        for (env, why) in [
            (&[("TERM", "xterm-256color")][..], "COLORTERM"),
            (&[("COLORTERM", "yes"), ("TERM", "xterm")][..], "COLORTERM"),
            (&[("COLORTERM", "truecolor"), ("TERM", "dumb")][..], "TERM"),
            (&[("COLORTERM", "truecolor")][..], "TERM"),
            (
                &[
                    ("COLORTERM", "truecolor"),
                    ("TERM", "screen"),
                    ("STY", "1.pts"),
                ][..],
                "STY",
            ),
            (
                &[
                    ("COLORTERM", "truecolor"),
                    ("TERM", "screen.xterm-256color"),
                ][..],
                "screen",
            ),
        ] {
            let got = may_ask_background(with(env)).unwrap_err();
            assert!(got.contains(why), "{env:?}: {got}");
        }
        // tmux may say `TERM=screen`; it answers in order itself.
        assert_eq!(
            may_ask_background(with(&[
                ("COLORTERM", "truecolor"),
                ("TERM", "screen-256color"),
                ("TMUX", "/tmp/tmux-501/default,1,0"),
            ])),
            Ok(())
        );
        assert!(truecolor(with(&[("COLORTERM", " TrueColor ")])));
        assert!(!truecolor(with(&[("COLORTERM", "")])));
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

    /// #643: a cut ref keeps its link.
    #[test]
    fn a_cut_ref_is_one_link() {
        let b = linked(" o\u{22ef}/web-app#7 x ", "o\u{22ef}/web-app#7", URL);
        assert_eq!(
            b[(1, 0)].diff_option,
            CellDiffOption::ForcedWidth(std::num::NonZeroU16::new(12).unwrap())
        );
        assert_eq!(b[(12, 0)].diff_option, CellDiffOption::Skip);
        assert_eq!(b[(13, 0)].symbol(), " ");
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
        let wide = Buffer::with_lines([" \u{e9}#7 y "]);
        assert_eq!(linked(" \u{e9}#7 y ", "\u{e9}#7", URL), wide, "not ASCII");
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

    /// NEX-61: a background answer is not keys, whole or cut, with
    /// either end.
    #[test]
    fn a_background_answer_is_not_typed() {
        let none = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let got = typed_keys(
            b"j\x1b]11;rgb:1e1e/1e1e/2e2e\x07k\x1b]11;rgb:ff/ff/ff\x1b\\l\x1b[?1;2c\x1b]11;rgb:00",
        );
        assert_eq!(got, [none('j'), none('k'), none('l')]);
    }
}
