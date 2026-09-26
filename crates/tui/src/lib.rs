//! Terminal UI front-end.
//!
//! This crate never prints to stdout or stderr: the terminal belongs to the
//! TUI while it runs. Diagnostics go to the log. No I/O is awaited on the
//! render path; `clippy.toml` bans the blocking calls.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod action;
pub mod app;
pub mod components;
pub mod event;
pub mod format;
pub mod keys;
pub mod terminal;
pub mod theme;

use std::io;

use crossterm::event::EventStream;
use ngt_core::config::IconSet;
use ngt_core::{Error, Result};
use tokio::sync::mpsc;

use crate::app::App;
use ngt_core::session::Command;

use crate::event::{AppEvent, Event, Events};
use crate::terminal::Tui;
use crate::theme::Theme;

/// Room for worker results waiting for the UI. Workers wait when it is full.
const WORKER_QUEUE: usize = 256;

/// How the TUI ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// The user quit.
    Quit,
    /// A signal stopped it; exit with this status (128 + signal number), so
    /// scripts can tell a kill from a quit.
    Signal(u8),
}

/// The longest the first frame waits for the session's first update.
const FIRST_FRAME_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// Room for commands to the session. Keys never wait for the session.
const COMMAND_QUEUE: usize = 16;

/// Run the TUI until the user quits or a signal asks us to stop.
///
/// `sections` must be the list the session got, in the same order;
/// `aliases` are the config's command-bar aliases. `start`
/// starts the session worker: it gets the sender for updates to the UI and
/// the receiver for commands from it.
pub async fn run(
    icons: IconSet,
    color: bool,
    sections: Vec<ngt_core::session::Section>,
    aliases: std::collections::BTreeMap<String, String>,
    start: impl FnOnce(mpsc::Sender<AppEvent>, mpsc::Receiver<Command>),
) -> Result<Exit> {
    let (updates_tx, updates_rx) = mpsc::channel(WORKER_QUEUE);
    let (commands_tx, commands_rx) = mpsc::channel(COMMAND_QUEUE);
    let mut app = App::new(Theme::new(icons, color), sections, commands_tx);
    app.set_aliases(aliases);
    // Reads the system time-zone database: before the first frame, on the
    // blocking pool (ADR 0020). UTC if it cannot be read.
    let tz = tokio::task::spawn_blocking(|| {
        jiff::tz::TimeZone::try_system().unwrap_or_else(|e| {
            tracing::warn!("cannot read the time zone, showing UTC: {e}");
            jiff::tz::TimeZone::UTC
        })
    })
    .await
    .unwrap_or(jiff::tz::TimeZone::UTC);
    app.set_time_zone(tz);
    start(updates_tx, commands_rx);
    let mut tui = terminal::init().map_err(|e| Error::io("cannot set up the terminal", e))?;
    let result = main_loop(&mut tui, app, updates_rx).await;
    terminal::restore_if_active();
    terminal::release(tui);
    result.map_err(|e| Error::io("terminal input or output failed", e))
}

async fn main_loop(
    tui: &mut Tui,
    mut app: App,
    updates: mpsc::Receiver<AppEvent>,
) -> io::Result<Exit> {
    let mut events = Events::new(EventStream::new(), updates)?;
    // The session usually posts cached data within a few ms. Waiting briefly
    // for it avoids a flash of "Fetching…" before the cached list; 50 ms keeps
    // the first frame inside the 100 ms cold-start budget.
    events.request_frame_within(FIRST_FRAME_WAIT);

    while !app.should_quit() {
        match events.next().await? {
            Event::Key(key) => {
                app.set_now(ngt_core::time::now_ms());
                app.handle_key(key);
                if let Some(initial) = app.take_edit() {
                    let text = edit(tui, &mut events, initial).await?;
                    app.edited(text);
                }
                if app.take_suspend() {
                    // A fresh terminal repaints every cell after `fg`.
                    terminal::suspend(tui)?;
                }
                events.request_frame();
            }
            Event::Resize => events.request_frame(),
            Event::Paste(text) => {
                app.handle_paste(&text);
                events.request_frame();
            }
            Event::App(ev) => {
                app.update(&ev);
                // A prepared write that needs a text opens the editor.
                if let Some(initial) = app.take_edit() {
                    let text = edit(tui, &mut events, initial).await?;
                    app.edited(text);
                }
                events.request_frame();
            }
            Event::FocusGained => app.focus(true),
            Event::FocusLost => app.focus(false),
            Event::Tick => events.request_frame(),
            Event::Draw => {
                app.set_now(ngt_core::time::now_ms());
                terminal::draw_synced(tui, |frame| app.render(frame))?;
            }
            Event::Quit => break,
            Event::Signal(status) => return Ok(Exit::Signal(status)),
        }
    }
    Ok(Exit::Quit)
}

/// Hand the terminal to the user's editor for a write's text (NEX-37),
/// then take it back. The editor runs on the blocking pool; the input
/// stream is dropped first, so it cannot read the editor's keys.
async fn edit(
    tui: &mut Tui,
    events: &mut Events<EventStream>,
    initial: String,
) -> io::Result<std::result::Result<String, String>> {
    let command = match ngt_core::review::editor_command(|k| std::env::var(k).ok()) {
        Ok(c) => c,
        Err(e) => return Ok(Err(e)),
    };
    events.stop_terminal();
    terminal::restore_if_active();
    let text = tokio::task::spawn_blocking(move || ngt_core::review::edit_text(&command, &initial))
        .await
        .unwrap_or_else(|e| Err(format!("the editor stopped: {e}")));
    events.discard_interrupt();
    *tui = terminal::init()?;
    // Some terminals keep the old screen: clear it, so the first frame
    // (drawn on a fresh buffer) repaints every cell. No cursor query.
    ratatui::backend::Backend::clear(tui.backend_mut())?;
    events.start_terminal(EventStream::new());
    events.request_frame();
    Ok(text)
}
