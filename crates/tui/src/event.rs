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

/// At most 120 frames per second (the Codex CLI frame limit).
pub const MIN_FRAME_INTERVAL: Duration = Duration::from_nanos(8_333_334);

/// Joins frame requests into one frame and keeps frames apart by at least
/// `MIN_FRAME_INTERVAL`.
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
        let wanted = at.max(earliest);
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
    /// Keys read with the keyboard probe's answer, to replay (NEX-114).
    typed: std::collections::VecDeque<crossterm::event::KeyEvent>,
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
        })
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

    pub fn request_frame(&mut self) {
        self.frames.request(Instant::now());
    }

    /// Ask for a frame no later than `delay` from now. An earlier request
    /// (for example when data arrives) draws sooner.
    pub fn request_frame_within(&mut self, delay: Duration) {
        self.frames.request(Instant::now() + delay);
    }

    /// Wait for the next event.
    pub async fn next(&mut self) -> io::Result<Event> {
        if let Some(key) = self.typed.pop_front() {
            return Ok(Event::Key(key));
        }
        let Self {
            terminal,
            workers,
            frames,
            signals,
            ticks,
            ..
        } = self;
        loop {
            let due = frames.due();
            tokio::select! {
                input = std::future::poll_fn(|cx| match terminal.as_mut() {
                    Some(t) => std::pin::Pin::new(t).poll_next(cx),
                    None => std::task::Poll::Pending,
                }) => {
                    match input {
                        Some(Ok(ev)) => {
                            if let Some(ev) = from_terminal(ev) {
                                return Ok(ev);
                            }
                        }
                        Some(Err(e)) => return Err(e),
                        None => return Ok(Event::Quit),
                    }
                }
                Some(ev) = workers.recv() => return Ok(Event::App(Box::new(ev))),
                () = sleep_until(due), if due.is_some() => {
                    frames.drawn(Instant::now());
                    return Ok(Event::Draw);
                }
                status = signals.recv() => return Ok(Event::Signal(status)),
                _ = ticks.tick() => return Ok(Event::Tick),
            }
        }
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
}
