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
    start(updates_tx, commands_rx);
    let mut tui = terminal::init().map_err(|e| Error::io("cannot set up the terminal", e))?;
    let result = main_loop(&mut tui, app, updates_rx).await;
    terminal::restore_if_active();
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
