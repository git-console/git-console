//! One stream of events for the main loop.
//!
//! It merges terminal input, worker results, frame requests and signals.
//! There is no periodic tick: the loop sleeps until something happens.

use std::io;
use std::time::Duration;

use crossterm::event::{
    Event as TermEvent, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseEventKind,
};
use futures_core::Stream;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Results that workers post to the UI: the session's updates (NEX-11).
pub type AppEvent = ngt_core::session::Update;

/// Ages on screen change as time passes. A frame every 30 s keeps them true;
/// nothing else moves (healthy state stays static).
pub const AGE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub enum Event {
    /// A key press or repeat. Key releases are dropped. The mouse wheel
    /// arrives as the up and down keys.
    Key(KeyEvent),
    Resize,
    /// Bracketed paste: the pasted text in one piece.
    Paste(String),
    FocusGained,
    FocusLost,
    App(Box<AppEvent>),
    /// A frame is due.
    Draw,
    /// Time passed: redraw so ages stay true.
    Tick,
    /// Terminal input ended.
    Quit,
    /// A signal asked us to stop. The value is the conventional exit
    /// status, 128 + the signal number (SIGTERM 143, SIGHUP 129, SIGINT 130).
    Signal(u8),
}

/// At most 120 frames per second for worker updates (the Codex CLI frame
/// limit). Input does not wait for it (NEX-218).
pub const MIN_FRAME_INTERVAL: Duration = Duration::from_nanos(8_333_334);

/// Joins frame requests into one frame. Frames for updates keep at least
/// `MIN_FRAME_INTERVAL` apart; frames for input draw at once.
#[derive(Debug, Default)]
pub struct FrameScheduler {
    last_draw: Option<Instant>,
    due: Option<Instant>,
}

impl FrameScheduler {
    /// Ask for a frame at `at`. Requests join: a pending frame is only ever
    /// moved earlier, never later, and never closer than the frame limit.
    pub fn request(&mut self, at: Instant) {
        let earliest = self.last_draw.map_or(at, |last| last + MIN_FRAME_INTERVAL);
        self.join(at.max(earliest));
    }

    /// Ask for a frame at `at` for input: a key, a paste, a resize. The
    /// frame limit does not hold it (NEX-218): a key typed 1 ms after a
    /// frame waited 7 ms for the limit. A pending frame joins it, so
    /// the key and an update that came before it draw once.
    pub fn request_input(&mut self, at: Instant) {
        self.join(at);
    }

    fn join(&mut self, wanted: Instant) {
        self.due = Some(self.due.map_or(wanted, |due| due.min(wanted)));
    }

    /// When the pending frame is due, if one is pending.
    pub fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Record that a frame was drawn at `now`.
    pub fn drawn(&mut self, now: Instant) {
        self.last_draw = Some(now);
        self.due = None;
    }
}

/// The event source for the main loop. `S` is the terminal input stream:
/// crossterm's `EventStream` at run time, a fake stream in tests.
pub struct Events<S> {
    /// `None` while an editor or the keyboard probe has the terminal.
    terminal: Option<S>,
    workers: mpsc::Receiver<AppEvent>,
    frames: FrameScheduler,
    signals: Signals,
    ticks: tokio::time::Interval,
    /// Keys read with the keyboard probe's answer, to replay (NEX-114),
    /// and keys the late-answer guard handed on.
    typed: std::collections::VecDeque<crossterm::event::KeyEvent>,
    /// Watches for a late background answer (NEX-61).
    late: Option<LateReply>,
}

impl<S> Events<S>
where
    S: Stream<Item = io::Result<TermEvent>> + Unpin,
{
    /// `terminal`: `None` reads no keys until `start_terminal`.
    pub fn new(terminal: Option<S>, workers: mpsc::Receiver<AppEvent>) -> io::Result<Self> {
        Ok(Self {
            terminal,
            workers,
            frames: FrameScheduler::default(),
            signals: Signals::new()?,
            ticks: {
                let mut t = tokio::time::interval_at(Instant::now() + AGE_REFRESH, AGE_REFRESH);
                t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                t
            },
            typed: std::collections::VecDeque::new(),
            late: None,
        })
    }

    /// The probe asked for the background, and its answer can still come
    /// (NEX-61, `Probe::may_answer_late`): for `LATE_REPLY_WINDOW`, drop a
    /// background answer that arrives as keys. `cut`: where the probe's
    /// bytes stopped in one; its rest comes first.
    pub fn guard_late_reply(&mut self, cut: crate::terminal::Cut) {
        self.late = Some(LateReply::new(Instant::now(), cut));
    }

    /// Keys typed while the probe read the terminal: they come next.
    pub fn replay(&mut self, keys: Vec<crossterm::event::KeyEvent>) {
        self.typed.extend(keys);
    }

    /// Stop reading the terminal, so an editor that runs there gets every
    /// key. Dropping crossterm's `EventStream` wakes and ends its reader
    /// thread, which holds crossterm's global reader lock while it waits:
    /// a new stream can only be made after this.
    pub fn stop_terminal(&mut self) {
        self.terminal = None;
    }

    /// Read the terminal again, from a new stream.
    pub fn start_terminal(&mut self, terminal: S) {
        self.terminal = Some(terminal);
    }

    /// Drop a SIGINT that came while an editor ran: Ctrl-C there stops the
    /// editor, not ngt. SIGTERM and SIGHUP still count.
    pub fn discard_interrupt(&mut self) {
        self.signals.discard_interrupt();
    }

    /// Ask for a frame for a worker update or a timer: within the frame
    /// limit.
    pub fn request_frame(&mut self) {
        self.frames.request(Instant::now());
    }

    /// Ask for a frame for input (a key, a paste, a resize): at once.
    pub fn request_input_frame(&mut self) {
        self.frames.request_input(Instant::now());
    }

    /// Ask for a frame no later than `delay` from now. An earlier request
    /// (for example when data arrives) draws sooner.
    pub fn request_frame_within(&mut self, delay: Duration) {
        self.frames.request(Instant::now() + delay);
    }

    /// Wait for the next event.
    pub async fn next(&mut self) -> io::Result<Event> {
        let Self {
            terminal,
            workers,
            frames,
            signals,
            ticks,
            typed,
            late,
        } = self;
        loop {
            if let Some(key) = typed.pop_front() {
                return Ok(Event::Key(key));
            }
            let due = frames.due();
            // A frame due now draws without a timer, once no input is
            // ready: queued keys join into one frame. `sleep_until` needs a
            // tokio worker to turn the timer driver and wake this loop;
            // under CPU load that worker waits for the scheduler, and keys
            // took 27 to 139 ms at p95 (NEX-221).
            let due_now = due.is_some_and(|d| d <= Instant::now());
            let hold = late.as_ref().and_then(|l| l.wait);
            tokio::select! {
                biased;
                status = signals.recv() => return Ok(Event::Signal(status)),
                input = std::future::poll_fn(|cx| match terminal.as_mut() {
                    Some(t) => std::pin::Pin::new(t).poll_next(cx),
                    None => std::task::Poll::Pending,
                }) => {
                    match input {
                        Some(Ok(ev)) => match (from_terminal(ev), late.as_mut()) {
                            (Some(Event::Key(key)), Some(guard)) => {
                                let now = Instant::now();
                                if guard.over(now) {
                                    *late = None;
                                    return Ok(Event::Key(key));
                                }
                                typed.extend(guard.key(key, now));
                            }
                            (Some(ev), _) => return Ok(ev),
                            (None, _) => {}
                        },
                        Some(Err(e)) => return Err(e),
                        None => return Ok(Event::Quit),
                    }
                }
                () = std::future::ready(()), if due_now => {
                    frames.drawn(Instant::now());
                    return Ok(Event::Draw);
                }
                // Timers before workers: a burst of updates must not hold
                // a frame, the late-reply hold or the age tick.
                () = sleep_until(due), if due.is_some() => {
                    frames.drawn(Instant::now());
                    return Ok(Event::Draw);
                }
                () = sleep_until(hold), if hold.is_some() => {
                    if let Some(guard) = late.as_mut() {
                        typed.extend(guard.timeout());
                    }
                }
                _ = ticks.tick() => return Ok(Event::Tick),
                Some(ev) = workers.recv() => return Ok(Event::App(Box::new(ev))),
            }
        }
    }
}

/// How long ngt watches for a late background answer after a probe that
/// was not answered in time (NEX-61).
pub const LATE_REPLY_WINDOW: Duration = Duration::from_secs(10);
/// How long a key that may start such an answer waits for the next key.
/// A terminal sends its answer in one write; only the read can cut it.
const LATE_REPLY_HOLD: Duration = Duration::from_millis(100);
/// The most keys an answer's colour takes (`rgba:` and four channels of
/// 4 digits are 24).
const LATE_REPLY_CAP: usize = 64;

/// crossterm 0.29 does not read OSC: a background answer that comes after
/// the probe stopped reading, `ESC ] 11 ; rgb:… ESC \`, arrives as
/// Alt+`]`, plain keys and Alt+`\` (Ctrl-G when it ends with BEL). When
/// ESC is the last byte of a read, Alt+`]` is Esc and `]`. Without this
/// guard the `:` in `rgb:` opened the bar and the rest was typed into it.
///
/// It holds a key that can start an answer. When the next keys spell
/// `11;` or `10;`, it drops them to the answer's end, or `LATE_REPLY_CAP` keys;
/// else it hands the held keys on, unchanged and in order. A held key
/// goes on after `LATE_REPLY_HOLD` without a next key.
#[derive(Debug)]
struct LateReply {
    until: Instant,
    held: Vec<KeyEvent>,
    /// Inside an answer: the keys dropped so far.
    inside: Option<usize>,
    /// Inside an answer, the last key was Esc: a read cut `ESC \`, and a
    /// plain `\` ends the answer.
    esc: bool,
    /// When the held keys go on, or the answer counts as ended.
    wait: Option<Instant>,
}

/// The two ways an answer starts.
fn starts(n: usize, key: &KeyEvent) -> [bool; 2] {
    let char_is =
        |c: char, mods: KeyModifiers| key.code == KeyCode::Char(c) && key.modifiers == mods;
    // `11;` (background) or `10;` (text colour, NEX-252).
    let rest = |n: usize| match n {
        1 => char_is('1', KeyModifiers::NONE),
        2 => char_is('1', KeyModifiers::NONE) || char_is('0', KeyModifiers::NONE),
        3 => char_is(';', KeyModifiers::NONE),
        _ => false,
    };
    [
        // Alt+], 1, 1, ;
        if n == 0 {
            char_is(']', KeyModifiers::ALT)
        } else {
            rest(n)
        },
        // Esc, ], 1, 1, ;
        match n {
            0 => key.code == KeyCode::Esc && key.modifiers == KeyModifiers::NONE,
            1 => char_is(']', KeyModifiers::NONE),
            _ => rest(n - 1),
        },
    ]
}

impl LateReply {
    fn new(now: Instant, cut: crate::terminal::Cut) -> Self {
        use crate::terminal::Cut;
        let mut guard = Self {
            until: now + LATE_REPLY_WINDOW,
            held: Vec::new(),
            inside: None,
            esc: false,
            wait: None,
        };
        match cut {
            Cut::None => {}
            Cut::Inside { esc } => {
                guard.inside = Some(0);
                guard.esc = esc;
                guard.wait = Some(now + LATE_REPLY_HOLD);
            }
            Cut::Esc => {
                guard
                    .held
                    .push(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
                guard.wait = Some(now + LATE_REPLY_HOLD);
            }
        }
        guard
    }

    /// The window has passed and nothing is held.
    fn over(&self, now: Instant) -> bool {
        now >= self.until && self.held.is_empty() && self.inside.is_none()
    }

    /// Take one key; return the keys to hand on.
    fn key(&mut self, key: KeyEvent, now: Instant) -> Vec<KeyEvent> {
        if let Some(n) = self.inside {
            let end = key == KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::ALT)
                || key == KeyEvent::new(KeyCode::Char('g'), KeyModifiers::CONTROL)
                || (self.esc && key == KeyEvent::new(KeyCode::Char('\\'), KeyModifiers::NONE));
            self.esc = key == KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
            if end || n + 1 >= LATE_REPLY_CAP {
                self.inside = None;
                self.esc = false;
                self.wait = None;
            } else {
                self.inside = Some(n + 1);
                self.wait = Some(now + LATE_REPLY_HOLD);
            }
            return Vec::new();
        }
        self.held.push(key);
        let fits: Vec<usize> = (0..2)
            .filter(|&way| self.held.iter().enumerate().all(|(n, k)| starts(n, k)[way]))
            .collect();
        let whole = [4, 5];
        let mut fitting = false;
        for way in fits {
            if self.held.len() == whole[way] {
                self.held.clear();
                self.inside = Some(0);
                self.wait = Some(now + LATE_REPLY_HOLD);
                return Vec::new();
            }
            fitting = true;
        }
        if fitting {
            self.wait = Some(now + LATE_REPLY_HOLD);
            return Vec::new();
        }
        // Not an answer. The last key can still start one.
        let mut out = std::mem::take(&mut self.held);
        let last = out.pop().expect("pushed above");
        if starts(0, &last).contains(&true) {
            self.held.push(last);
            self.wait = Some(now + LATE_REPLY_HOLD);
        } else {
            out.push(last);
            self.wait = None;
        }
        out
    }

    /// No key came in time: the held keys go on; an answer has ended.
    fn timeout(&mut self) -> Vec<KeyEvent> {
        self.inside = None;
        self.esc = false;
        self.wait = None;
        std::mem::take(&mut self.held)
    }
}

async fn sleep_until(due: Option<Instant>) {
    if let Some(due) = due {
        tokio::time::sleep_until(due).await;
    }
}

/// Keep the terminal events the app uses. Windows and the kitty protocol
/// also send key releases; those are dropped.
///
/// The wheel becomes the up and down keys: most terminals send those for
/// the wheel when the app asks for no mouse events, so the wheel does the
/// same with and without mouse reporting. Clicks are dropped (NEX-97).
fn from_terminal(ev: TermEvent) -> Option<Event> {
    match ev {
        TermEvent::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            Some(Event::Key(key))
        }
        TermEvent::Mouse(m) => {
            let code = match m.kind {
                MouseEventKind::ScrollUp => KeyCode::Up,
                MouseEventKind::ScrollDown => KeyCode::Down,
                _ => return None,
            };
            Some(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
        }
        TermEvent::Resize(..) => Some(Event::Resize),
        TermEvent::Paste(text) => Some(Event::Paste(text)),
        TermEvent::FocusGained => Some(Event::FocusGained),
        TermEvent::FocusLost => Some(Event::FocusLost),
        _ => None,
    }
}

/// SIGTERM, SIGHUP and SIGINT. Without these, `kill` or a closed terminal
/// window leaves the terminal in raw mode.
#[cfg(unix)]
struct Signals {
    term: tokio::signal::unix::Signal,
    hup: tokio::signal::unix::Signal,
    int: tokio::signal::unix::Signal,
}

#[cfg(unix)]
impl Signals {
    fn new() -> io::Result<Self> {
        use tokio::signal::unix::{SignalKind, signal};
        Ok(Self {
            term: signal(SignalKind::terminate())?,
            hup: signal(SignalKind::hangup())?,
            int: signal(SignalKind::interrupt())?,
        })
    }

    fn discard_interrupt(&mut self) {
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        while let std::task::Poll::Ready(Some(())) = self.int.poll_recv(&mut cx) {}
    }

    /// Wait for a signal; return 128 + its number.
    async fn recv(&mut self) -> u8 {
        tokio::select! {
            _ = self.term.recv() => 128 + 15,
            _ = self.hup.recv() => 128 + 1,
            _ = self.int.recv() => 128 + 2,
        }
    }
}

/// On Windows, Ctrl-C arrives as a key in raw mode.
#[cfg(not(unix))]
struct Signals;

#[cfg(not(unix))]
impl Signals {
    fn new() -> io::Result<Self> {
        Ok(Self)
    }

    fn discard_interrupt(&mut self) {}

    async fn recv(&mut self) -> u8 {
        std::future::pending::<u8>().await
    }
}

#[cfg(test)]
// `#[tokio::test]` expands to `Runtime::block_on`, which is fine in a test.
#[allow(clippy::disallowed_methods)]
mod tests {
    use std::collections::VecDeque;
    use std::pin::Pin;
    use std::task::{Context, Poll};

    use crossterm::event::{KeyEventState, MouseButton, MouseEvent};

    use super::*;
    use crate::terminal::Cut;

    #[test]
    fn an_earlier_request_pulls_a_pending_frame_forward() {
        let t0 = Instant::now();
        let mut f = FrameScheduler::default();
        f.request(t0 + Duration::from_millis(50));
        f.request(t0 + Duration::from_millis(5));
        assert_eq!(f.due(), Some(t0 + Duration::from_millis(5)));
        f.request(t0 + Duration::from_millis(40));
        assert_eq!(f.due(), Some(t0 + Duration::from_millis(5)), "never later");
    }

    #[test]
    fn requests_join_and_frames_keep_the_minimum_interval() {
        let t0 = Instant::now();
        let mut f = FrameScheduler::default();
        f.request(t0);
        // A later request must not push the pending frame back, or steady
        // input would hold off every frame.
        f.request(t0 + Duration::from_millis(5));
        assert_eq!(f.due(), Some(t0));
        f.drawn(t0);
        assert_eq!(f.due(), None);

        let t1 = t0 + Duration::from_millis(1);
        f.request(t1);
        f.request(t1 + Duration::from_millis(1));
        assert_eq!(f.due(), Some(t0 + MIN_FRAME_INTERVAL));

        // After a long idle time, the next frame is due at once.
        f.drawn(t0 + MIN_FRAME_INTERVAL);
        let t2 = t0 + Duration::from_secs(1);
        f.request(t2);
        assert_eq!(f.due(), Some(t2));
    }

    /// NEX-218: input draws at once, also right after a frame; updates
    /// after it keep the frame limit. A key while an update's frame is
    /// pending draws that frame at once, as one frame.
    #[test]
    fn input_draws_at_once_and_updates_keep_the_limit() {
        let t0 = Instant::now();
        let mut f = FrameScheduler::default();
        f.drawn(t0);
        let key = t0 + Duration::from_millis(1);
        f.request_input(key);
        assert_eq!(f.due(), Some(key));
        f.drawn(key);
        f.request(key + Duration::from_millis(1));
        assert_eq!(f.due(), Some(key + MIN_FRAME_INTERVAL));
        let next = key + Duration::from_millis(2);
        f.request_input(next);
        assert_eq!(f.due(), Some(next));
        f.drawn(next);
        assert_eq!(f.due(), None);
    }

    /// Terminal input from a list. It stays pending when the list is empty.
    struct FakeInput(VecDeque<TermEvent>);

    impl Stream for FakeInput {
        type Item = io::Result<TermEvent>;
        fn poll_next(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            match self.0.pop_front() {
                Some(ev) => Poll::Ready(Some(Ok(ev))),
                None => Poll::Pending,
            }
        }
    }

    fn key(c: char, kind: KeyEventKind) -> TermEvent {
        TermEvent::Key(KeyEvent {
            code: KeyCode::Char(c),
            modifiers: KeyModifiers::NONE,
            kind,
            state: KeyEventState::NONE,
        })
    }

    fn events(input: Vec<TermEvent>) -> Events<FakeInput> {
        let (_tx, rx) = mpsc::channel(1);
        Events::new(Some(FakeInput(input.into())), rx).unwrap()
    }

    /// NEX-221 review: a due frame draws without a timer, but only once
    /// no input is ready, so queued keys (a wheel notch, key repeat, an
    /// unbracketed paste) join into one frame.
    #[tokio::test]
    async fn queued_keys_join_into_one_frame() {
        let mut ev = events((0..10).map(|_| key('j', KeyEventKind::Press)).collect());
        let mut seen = String::new();
        for _ in 0..11 {
            match ev.next().await.unwrap() {
                Event::Key(_) => {
                    seen.push('K');
                    ev.request_input_frame();
                }
                Event::Draw => seen.push('D'),
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(seen, "KKKKKKKKKKD");
    }

    #[tokio::test]
    async fn key_releases_are_dropped() {
        let mut ev = events(vec![
            key('a', KeyEventKind::Release),
            key('b', KeyEventKind::Press),
            key('c', KeyEventKind::Repeat),
        ]);
        for want in ['b', 'c'] {
            match ev.next().await.unwrap() {
                Event::Key(k) => assert_eq!(k.code, KeyCode::Char(want)),
                other => panic!("expected key {want}, got {other:?}"),
            }
        }
    }

    fn mouse(kind: MouseEventKind) -> TermEvent {
        TermEvent::Mouse(MouseEvent {
            kind,
            column: 10,
            row: 5,
            modifiers: KeyModifiers::NONE,
        })
    }

    #[tokio::test]
    async fn the_wheel_moves_as_the_arrow_keys_and_clicks_are_dropped() {
        let mut ev = events(vec![
            mouse(MouseEventKind::Down(MouseButton::Left)),
            mouse(MouseEventKind::Up(MouseButton::Left)),
            mouse(MouseEventKind::Moved),
            mouse(MouseEventKind::ScrollLeft),
            mouse(MouseEventKind::ScrollDown),
            mouse(MouseEventKind::Drag(MouseButton::Left)),
            mouse(MouseEventKind::ScrollUp),
            key('x', KeyEventKind::Press),
        ]);
        for want in [KeyCode::Down, KeyCode::Up, KeyCode::Char('x')] {
            match ev.next().await.unwrap() {
                Event::Key(k) => {
                    assert_eq!(k.code, want);
                    assert_eq!(k.modifiers, KeyModifiers::NONE);
                    assert_eq!(k.kind, KeyEventKind::Press);
                }
                other => panic!("expected {want:?}, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_requested_frame_arrives_without_input() {
        let mut ev = events(vec![]);
        ev.request_frame();
        assert!(matches!(ev.next().await.unwrap(), Event::Draw));
    }

    fn press(code: KeyCode, modifiers: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, modifiers)
    }

    fn ch(c: char) -> KeyEvent {
        press(KeyCode::Char(c), KeyModifiers::NONE)
    }

    /// What crossterm 0.29 makes of `ESC ] <code> ; <spec> <end>`:
    /// Alt+`]`, or Esc and `]` when the read ends on the ESC. `code`: 11
    /// for the background, 10 for the text colour.
    fn late_answer(code: &str, esc_cut: bool, spec: &str, bel: bool) -> Vec<KeyEvent> {
        let mut keys = if esc_cut {
            vec![press(KeyCode::Esc, KeyModifiers::NONE), ch(']')]
        } else {
            vec![press(KeyCode::Char(']'), KeyModifiers::ALT)]
        };
        keys.extend(code.chars().chain([';']).chain(spec.chars()).map(ch));
        keys.push(if bel {
            press(KeyCode::Char('g'), KeyModifiers::CONTROL)
        } else {
            press(KeyCode::Char('\\'), KeyModifiers::ALT)
        });
        keys
    }

    fn feed(guard: &mut LateReply, keys: &[KeyEvent]) -> Vec<KeyEvent> {
        let now = Instant::now();
        keys.iter().flat_map(|k| guard.key(*k, now)).collect()
    }

    /// NEX-61, NEX-252: a late background or text colour answer never
    /// becomes keys, in either form and with either end; the key after it
    /// goes on.
    #[test]
    fn a_late_background_answer_is_dropped() {
        for code in ["11", "10"] {
            for esc_cut in [false, true] {
                for bel in [false, true] {
                    let mut guard = LateReply::new(Instant::now(), Cut::None);
                    let mut keys = late_answer(code, esc_cut, "rgb:1e1e/1e1e/2e2e", bel);
                    keys.push(ch('j'));
                    assert_eq!(feed(&mut guard, &keys), [ch('j')], "{code} {esc_cut} {bel}");
                }
            }
        }
        // Both answers late, one after the other.
        let mut guard = LateReply::new(Instant::now(), Cut::None);
        let mut keys = late_answer("10", false, "rgb:cdcd/d6d6/f4f4", true);
        keys.extend(late_answer("11", false, "rgb:1e1e/1e1e/2e2e", true));
        keys.push(ch('j'));
        assert_eq!(feed(&mut guard, &keys), [ch('j')]);
        // The probe read the answer's start: its rest comes first.
        let mut guard = LateReply::new(Instant::now(), Cut::Inside { esc: false });
        let rest = [
            ch('0'),
            ch('/'),
            press(KeyCode::Char('g'), KeyModifiers::CONTROL),
            ch('k'),
        ];
        assert_eq!(feed(&mut guard, &rest), [ch('k')]);
    }

    /// NEX-61: keys that only start like an answer go on unchanged and in
    /// order; an answer stops at the cap.
    #[test]
    fn keys_that_are_no_answer_go_on() {
        let alt = press(KeyCode::Char(']'), KeyModifiers::ALT);
        let esc = press(KeyCode::Esc, KeyModifiers::NONE);
        for keys in [
            vec![alt, ch('j')],
            vec![alt, ch('1'), ch('x')],
            vec![alt, ch('1'), ch('1'), ch('x')],
            vec![alt, ch('1'), ch('0'), ch('x')],
            vec![alt, ch('1'), ch('2'), ch(';')],
            vec![esc, ch('j')],
            vec![esc, ch(']'), ch('j')],
            vec![ch('1'), ch('1'), ch(';'), ch('r')],
        ] {
            let mut guard = LateReply::new(Instant::now(), Cut::None);
            assert_eq!(feed(&mut guard, &keys), keys);
        }
        // Esc twice: the second may start an answer, so it waits; with
        // no next key it goes on.
        let mut guard = LateReply::new(Instant::now(), Cut::None);
        assert_eq!(feed(&mut guard, &[esc, esc]), [esc]);
        assert!(guard.wait.is_some());
        assert_eq!(guard.timeout(), [esc]);
        assert_eq!(feed(&mut guard, &[ch('j')]), [ch('j')]);
        // An answer without an end stops at the cap.
        let mut guard = LateReply::new(Instant::now(), Cut::None);
        let mut keys = vec![alt, ch('1'), ch('1'), ch(';')];
        keys.extend(std::iter::repeat_n(ch('0'), LATE_REPLY_CAP));
        keys.push(ch('j'));
        assert_eq!(feed(&mut guard, &keys), [ch('j')]);
    }

    /// NEX-61: the guard ends after its window, and then takes no key.
    #[tokio::test]
    async fn the_guard_ends_after_its_window() {
        let alt = TermEvent::Key(press(KeyCode::Char(']'), KeyModifiers::ALT));
        let mut ev = events(vec![alt.clone(), key('1', KeyEventKind::Press)]);
        ev.guard_late_reply(Cut::None);
        ev.late.as_mut().unwrap().until = Instant::now();
        for want in [press(KeyCode::Char(']'), KeyModifiers::ALT), ch('1')] {
            match ev.next().await.unwrap() {
                Event::Key(k) => assert_eq!(k, want),
                other => panic!("expected {want:?}, got {other:?}"),
            }
        }
        assert!(ev.late.is_none());
        // Inside the window, a split answer is dropped and a lone Alt+]
        // goes on after the hold.
        let mut input = vec![key('k', KeyEventKind::Press)];
        input.extend(
            late_answer("11", false, "rgb:0/0/0", false)
                .into_iter()
                .map(TermEvent::Key),
        );
        input.push(alt);
        let mut ev = events(input);
        ev.guard_late_reply(Cut::None);
        for want in [ch('k'), press(KeyCode::Char(']'), KeyModifiers::ALT)] {
            match ev.next().await.unwrap() {
                Event::Key(k) => assert_eq!(k, want),
                other => panic!("expected {want:?}, got {other:?}"),
            }
        }
    }

    /// NEX-61: a read cut inside `ESC \` gives Esc, then a plain `\`;
    /// that ends the answer, and the next key goes on.
    #[test]
    fn a_plain_backslash_after_esc_ends_the_answer() {
        let esc = press(KeyCode::Esc, KeyModifiers::NONE);
        let mut guard = LateReply::new(Instant::now(), Cut::None);
        let mut keys = late_answer("11", false, "rgb:0/0/0", false);
        keys.pop();
        keys.extend([esc, ch('\\'), ch('j')]);
        assert_eq!(feed(&mut guard, &keys), [ch('j')]);
        // The probe read the ESC; the live rest is the `\`.
        let mut guard = LateReply::new(Instant::now(), Cut::Inside { esc: true });
        assert_eq!(feed(&mut guard, &[ch('\\'), ch('j')]), [ch('j')]);
        // A `\` that no Esc came before is part of the answer.
        let mut guard = LateReply::new(Instant::now(), Cut::Inside { esc: false });
        assert_eq!(feed(&mut guard, &[ch('\\'), ch('j')]), []);
    }

    /// NEX-61: the probe's bytes ended on a lone ESC. The guard holds it:
    /// with `]` after it, it is an answer; else it is the Esc key.
    #[test]
    fn a_lone_esc_from_the_probe_waits_in_the_guard() {
        let esc = press(KeyCode::Esc, KeyModifiers::NONE);
        let mut guard = LateReply::new(Instant::now(), Cut::Esc);
        let mut keys = late_answer("11", true, "rgb:0/0/0", true);
        keys.remove(0);
        keys.push(ch('j'));
        assert_eq!(feed(&mut guard, &keys), [ch('j')]);
        let mut guard = LateReply::new(Instant::now(), Cut::Esc);
        assert_eq!(feed(&mut guard, &[ch('j')]), [esc, ch('j')]);
        let mut guard = LateReply::new(Instant::now(), Cut::Esc);
        assert_eq!(guard.timeout(), [esc]);
    }
}
