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
pub mod terminal;
pub mod theme;

use std::io;

use crossterm::event::EventStream;
use ngt_core::config::IconSet;
use ngt_core::{Error, Result};
use tokio::sync::mpsc;

use crate::app::App;
use crate::event::{Event, Events};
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

/// Run the TUI until the user quits or a signal asks us to stop.
pub async fn run(icons: IconSet) -> Result<Exit> {
    let mut tui = terminal::init().map_err(|e| Error::io("cannot set up the terminal", e))?;
    let result = main_loop(&mut tui, Theme::new(icons)).await;
    terminal::restore_if_active();
    result.map_err(|e| Error::io("terminal input or output failed", e))
}

async fn main_loop(tui: &mut Tui, theme: Theme) -> io::Result<Exit> {
    // Workers get clones of this sender. It lives as long as the loop.
    let (_workers, worker_rx) = mpsc::channel(WORKER_QUEUE);
    let mut events = Events::new(EventStream::new(), worker_rx)?;
    let mut app = App::new(theme);
    events.request_frame();

    while !app.should_quit() {
        match events.next().await? {
            Event::Key(key) => {
                app.handle_key(key);
                events.request_frame();
            }
            Event::Resize => events.request_frame(),
            Event::App(ev) => {
                app.update(&ev);
                events.request_frame();
            }
            // Unused until polling slows down when the user is away (ADR 0007).
            Event::FocusGained | Event::FocusLost => {}
            Event::Draw => terminal::draw_synced(tui, |frame| app.render(frame))?,
            Event::Quit => break,
            Event::Signal(status) => return Ok(Exit::Signal(status)),
        }
    }
    Ok(Exit::Quit)
}
