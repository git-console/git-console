//! One stream of events for the main loop.
//!
//! It merges terminal input, worker results, frame requests and signals.
//! There is no periodic tick: the loop sleeps until something happens.

use std::io;
use std::time::Duration;

use crossterm::event::{Event as TermEvent, KeyEvent, KeyEventKind};
use futures_core::Stream;
use tokio::sync::mpsc;
use tokio::time::Instant;

/// Results that workers post to the UI. Workers arrive in later issues.
#[derive(Debug)]
pub enum AppEvent {}

#[derive(Debug)]
pub enum Event {
    /// A key press or repeat. Key releases are dropped.
    Key(KeyEvent),
    Resize,
    FocusGained,
    FocusLost,
    App(AppEvent),
    /// A frame is due.
    Draw,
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
    /// Ask for a frame. A request while a frame is pending adds nothing.
    pub fn request(&mut self, now: Instant) {
        if self.due.is_none() {
            let earliest = self.last_draw.map_or(now, |last| last + MIN_FRAME_INTERVAL);
            self.due = Some(now.max(earliest));
        }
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
    terminal: S,
    workers: mpsc::Receiver<AppEvent>,
    frames: FrameScheduler,
    signals: Signals,
}

impl<S> Events<S>
where
    S: Stream<Item = io::Result<TermEvent>> + Unpin,
{
    pub fn new(terminal: S, workers: mpsc::Receiver<AppEvent>) -> io::Result<Self> {
        Ok(Self {
            terminal,
            workers,
            frames: FrameScheduler::default(),
            signals: Signals::new()?,
        })
    }

    pub fn request_frame(&mut self) {
        self.frames.request(Instant::now());
    }

    /// Wait for the next event.
    pub async fn next(&mut self) -> io::Result<Event> {
        let Self {
            terminal,
            workers,
            frames,
            signals,
        } = self;
        loop {
            let due = frames.due();
            tokio::select! {
                input = std::future::poll_fn(|cx| std::pin::Pin::new(&mut *terminal).poll_next(cx)) => {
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
                Some(ev) = workers.recv() => return Ok(Event::App(ev)),
                () = sleep_until(due), if due.is_some() => {
                    frames.drawn(Instant::now());
                    return Ok(Event::Draw);
                }
                status = signals.recv() => return Ok(Event::Signal(status)),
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
fn from_terminal(ev: TermEvent) -> Option<Event> {
    match ev {
        TermEvent::Key(key) if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) => {
            Some(Event::Key(key))
        }
        TermEvent::Resize(..) => Some(Event::Resize),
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

    use crossterm::event::{KeyCode, KeyEventState, KeyModifiers};

    use super::*;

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
        Events::new(FakeInput(input.into()), rx).unwrap()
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

    #[tokio::test]
    async fn a_requested_frame_arrives_without_input() {
        let mut ev = events(vec![]);
        ev.request_frame();
        assert!(matches!(ev.next().await.unwrap(), Event::Draw));
    }
}
