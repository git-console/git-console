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
pub mod fx;
pub mod keys;
pub mod subject;
pub mod terminal;
pub mod theme;
pub mod themes;

use std::io;

use crossterm::event::EventStream;
use gic_core::config::{Background, Cursor, IconSet, Palette};
use gic_core::timing;
use gic_core::{Error, Result};
use tokio::sync::mpsc;

use crate::app::App;
use gic_core::session::Command;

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

/// How soon commands the session did not take go again (NEX-145). A full
/// queue means a stall of a fraction of a second: one frame per try is
/// cheap.
const RESEND_EVERY: std::time::Duration = std::time::Duration::from_millis(50);

/// How long quitting waits for the session to end, after the terminal is
/// back: it gives back the claims of syncs that did not end (NEX-96). A
/// SQLite write takes milliseconds; past this, the claims run out as after
/// a crash.
const SESSION_EXIT: std::time::Duration = std::time::Duration::from_millis(500);

/// How the TUI looks and what it may do.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub icons: IconSet,
    pub color: bool,
    /// Colours for states and the diff (NEX-85).
    pub palette: Palette,
    /// Where the cursor is when no input has it (NEX-85).
    pub cursor: Cursor,
    /// gic may use the kitty keyboard protocol if the terminal speaks it.
    pub kitty_keyboard: bool,
    /// gic asks for the mouse wheel (NEX-97).
    pub mouse: bool,
    /// Writes are off (NEX-82): the write keys say so and send nothing.
    pub read_only: bool,
    /// `gic demo` (ADR 0038): the session answers with demo data. The
    /// header says so on every screen, and writes are off.
    pub demo: bool,
    /// `[ui] background` (NEX-61): `auto` asks the terminal.
    pub background: Background,
    /// `[ui] motion` (NEX-255).
    pub motion: gic_core::config::Motion,
    /// `[ui] theme` and `[ui] transparent` (NEX-256).
    pub theme: gic_core::config::ThemeName,
    pub transparent: bool,
    /// `[ui] start` (NEX-453): the view gic opens with.
    pub start: gic_core::config::Start,
}

/// Run the TUI until the user quits or a signal asks us to stop.
///
/// `sections` must be the list the session got, in the same order;
/// `aliases` are the config's command-bar aliases; `scopes` its named
/// scopes (NEX-321); `issue_tabs` the issues view's tabs, as the session
/// got them (NEX-422). `start`
/// starts the session worker: it gets the sender for updates to the UI and
/// the receiver for commands from it, and returns the worker's task, which
/// quitting waits for.
pub async fn run(
    options: Options,
    sections: Vec<gic_core::session::Section>,
    aliases: std::collections::BTreeMap<String, String>,
    scopes: Vec<gic_core::scope::Scope>,
    issue_tabs: Vec<gic_core::issues::Tab>,
    start: impl FnOnce(mpsc::Sender<AppEvent>, mpsc::Receiver<Command>) -> tokio::task::JoinHandle<()>,
) -> Result<Exit> {
    let Options {
        icons,
        color,
        palette,
        cursor,
        kitty_keyboard,
        mouse,
        read_only,
        demo,
        background,
        motion,
        theme,
        transparent,
        start: first_view,
    } = options;
    let (updates_tx, updates_rx) = mpsc::channel(WORKER_QUEUE);
    let (commands_tx, commands_rx) = mpsc::channel(COMMAND_QUEUE);
    let env = |k: &str| std::env::var(k).ok();
    let mut app = App::new(
        Theme::new(icons, color)
            .palette(palette)
            .truecolor(terminal::truecolor(env))
            .motion(motion)
            .look(theme, transparent),
        sections,
        commands_tx,
    );
    // Ask the terminal only with `auto`, and only where it is safe
    // (NEX-61). The answer comes with the keyboard probe, which Windows
    // does not send.
    let ask_background = match background {
        Background::Auto => match terminal::may_ask_background(env) {
            Ok(()) if !cfg!(windows) => true,
            asked => {
                log_background(&app, asked.err().unwrap_or("Windows"));
                false
            }
        },
        Background::Dark | Background::Light => {
            // The config gives the kind only: tints, not tones.
            app.set_mode(background);
            log_background(&app, "config");
            false
        }
    };
    app.set_aliases(aliases);
    app.set_scopes(scopes);
    app.set_issue_tabs(issue_tabs);
    app.set_cursor(cursor);
    app.set_read_only(read_only);
    app.set_demo(demo);
    app.set_start(first_view);
    // Reads the system time-zone database: before the first frame, on the
    // blocking pool (ADR 0020). UTC if it cannot be read. The session
    // starts first: the cache's open and the first rows need no time zone,
    // and the first read of it takes about 1 ms (#722).
    let tz = tokio::task::spawn_blocking(|| {
        jiff::tz::TimeZone::try_system().unwrap_or_else(|e| {
            tracing::warn!("cannot read the time zone, showing UTC: {e}");
            jiff::tz::TimeZone::UTC
        })
    });
    let session = start(updates_tx, commands_rx);
    app.set_time_zone(tz.await.unwrap_or(jiff::tz::TimeZone::UTC));
    // On Windows crossterm reads input through the console API, not as
    // escape codes; the mouse needs a console mode there. Not checked.
    let mouse = mouse && !cfg!(windows);
    let mut tui =
        terminal::init(false, mouse).map_err(|e| Error::io("cannot set up the terminal", e))?;
    // The answer is read on a worker while the first frame draws (NEX-78).
    let kitty_keyboard = kitty_keyboard && !cfg!(windows);
    let probe = if kitty_keyboard || ask_background {
        terminal::send_probe(&mut tui, kitty_keyboard, ask_background)
            .map_err(|e| Error::io("cannot set up the terminal", e))?;
        let deadline = std::time::Instant::now() + terminal::PROBE_WAIT;
        Some(tokio::task::spawn_blocking(move || {
            terminal::read_probe(deadline, ask_background)
        }))
    } else {
        None
    };
    let asked = Asked {
        kitty: kitty_keyboard,
        background: ask_background,
        tmux: env("TMUX").is_some_and(|v| !v.trim().is_empty()),
        may_ask: terminal::may_ask_background(env).is_ok() && !cfg!(windows),
    };
    app.set_may_ask(asked.may_ask);
    let result = main_loop(&mut tui, &mut app, updates_rx, probe, asked, mouse).await;
    terminal::restore_if_active();
    terminal::release(tui);
    // The shell is back. What the user did that a busy session never took
    // goes now (NEX-145). Then the app and with it the commands' sender
    // go: the session sees the channel close, gives back its sync claims
    // and ends.
    let quit_at = tokio::time::Instant::now();
    app.hand_over(SESSION_EXIT).await;
    drop(app);
    if tokio::time::timeout_at(quit_at + SESSION_EXIT, session)
        .await
        .is_err()
    {
        tracing::info!(
            "the session did not end in time; its sync claims run out, and view choices \
             or visits still queued for saving can be lost"
        );
    }
    result.map_err(|e| Error::io("terminal input or output failed", e))
}

/// The frame an update asks for, once `app` took it. Before the first
/// frame, only the rows of the view on screen draw at once: the account
/// comes first, and drawing then would show an empty list for a frame (NEX-111); the
/// first-frame wait still bounds it. The preview a key asked for ends
/// that key's work: it draws at once, as the key did (#412). Other
/// updates keep the frame limit. Public for the latency test.
pub fn frame_after_update<S>(events: &mut Events<S>, app: &mut App, ev: &AppEvent, drawn: bool)
where
    S: futures_core::Stream<Item = io::Result<crossterm::event::Event>> + Unpin,
{
    if app.take_answered() && drawn {
        events.request_input_frame();
    } else if drawn || app.brings_rows(ev) {
        events.request_frame();
    }
}

/// The background the views draw with, and why (NEX-61), and whether
/// the tones come from the terminal's colours (NEX-252) or a built-in
/// theme (NEX-256).
fn log_background(app: &App, why: &'static str) {
    let background = app.background().map_or("unknown", theme::Background::name);
    let tones = match (app.painted(), app.toned()) {
        (true, _) => app.look_name().name(),
        (false, true) => "terminal",
        (false, false) => "basic",
    };
    tracing::info!(background, tones, why, "terminal background");
}

/// What the terminal probe asked.
#[derive(Debug, Clone, Copy)]
struct Asked {
    kitty: bool,
    background: bool,
    /// Inside tmux (`TMUX`): no late colour answer comes (NEX-213).
    tmux: bool,
    /// The terminal may be asked for its colours (NEX-61).
    may_ask: bool,
}

async fn main_loop(
    tui: &mut Tui,
    app: &mut App,
    updates: mpsc::Receiver<AppEvent>,
    mut probe: Option<tokio::task::JoinHandle<terminal::Probe>>,
    mut asked: Asked,
    mouse: bool,
) -> io::Result<Exit> {
    // While the probe reads the terminal, nothing else may: keys are read
    // from when it ends.
    let mut events = Events::new(probe.is_none().then(EventStream::new), updates)?;
    // How alerts reach this terminal (NEX-132).
    let alert_method = gic_core::alert::Method::from_env(|k| std::env::var(k).ok());
    // The terminal speaks the kitty keyboard protocol, and gic uses it.
    let mut kitty = false;
    // When the process started, as a wall time: a section synced since is
    // fresh data (NEX-93).
    let started_ms =
        gic_core::time::now_ms() - i64::try_from(timing::since_start_ms()).unwrap_or_default();
    // The terminal's colours as it last said them (NEX-284): only a
    // terminal that answered is asked again.
    let mut backdrop: Option<theme::Backdrop> = None;
    // The first key since the last frame: key to frame ends at the next one.
    let mut key_at: Option<std::time::Instant> = None;
    // Time spent in steps (keys, updates) since that key (NEX-116).
    let mut busy = std::time::Duration::ZERO;
    // A frame is on screen.
    let mut drawn = false;
    // The session usually posts cached data within a few ms. Waiting briefly
    // for it avoids a flash of "Fetching…" before the cached list; 50 ms keeps
    // the first frame inside the 100 ms cold-start budget.
    events.request_frame_within(FIRST_FRAME_WAIT);

    while !app.should_quit() {
        let event = tokio::select! {
            answer = async { probe.as_mut().expect("checked").await }, if probe.is_some() => {
                probe = None;
                let answer = answer.unwrap_or_default();
                kitty = asked.kitty && answer.kitty;
                tracing::info!(kitty, typed = answer.typed.len(), "keyboard probe answered");
                if kitty {
                    terminal::use_kitty(tui)?;
                }
                if asked.background {
                    // Before the typed keys, so a diff they open has it.
                    let why;
                    (backdrop, why) = terminal::background_of(&answer);
                    app.set_background(
                        backdrop.map(|b| b.kind),
                        backdrop.and_then(|b| b.colours()),
                    );
                    log_background(app, why);
                }
                events.start_terminal(EventStream::new());
                if asked.background && answer.may_answer_late(asked.tmux) {
                    events.guard_late_reply(answer.cut, answer.foreground);
                }
                events.replay(answer.typed);
                continue;
            }
            event = events.next() => event?,
        };
        match event {
            Event::Key(key) => {
                if key_at.is_none() {
                    key_at = Some(std::time::Instant::now());
                    busy = std::time::Duration::ZERO;
                }
                app.set_now(gic_core::time::now_ms());
                let (view, at) = (app.view_name(), std::time::Instant::now());
                app.handle_key(key);
                busy += at.elapsed();
                slow_step("key", view, at.elapsed());
                if let Some(initial) = app.take_edit() {
                    let text = edit(tui, &mut events, initial, kitty, mouse).await?;
                    app.edited(text);
                    // The editor's time is not the key's.
                    key_at = None;
                }
                if app.take_suspend() {
                    // A fresh terminal repaints every cell after `fg`.
                    terminal::suspend(tui, kitty, mouse)?;
                    key_at = None;
                }
                // `:theme` turned the mode to auto in a run that set it
                // by hand: ask the terminal now (founder, 2026-11-05).
                if app.take_ask_colours() && asked.may_ask && probe.is_none() {
                    terminal::ask_colours(tui)?;
                    events.colours_asked();
                    app.colours_asked();
                    asked.background = true;
                }
                // Input draws at once; updates keep the frame limit
                // (NEX-218).
                events.request_input_frame();
            }
            Event::Resize => events.request_input_frame(),
            Event::Paste(text) => {
                app.handle_paste(&text);
                events.request_input_frame();
            }
            Event::App(ev) => {
                if app.brings_rows(&ev) {
                    timing::phase("first_rows");
                }
                if let AppEvent::Section(view) = &*ev {
                    let synced = view.sync.as_ref().and_then(|s| s.last_synced_at_ms);
                    if synced.is_some_and(|at| at >= started_ms) {
                        timing::phase("first_fresh");
                    }
                }
                let (kind, at) = (ev.kind(), std::time::Instant::now());
                // A message an update brings is timed from now (NEX-157).
                app.set_now(gic_core::time::now_ms());
                app.update(&ev);
                if key_at.is_some() {
                    busy += at.elapsed();
                }
                slow_step(kind, app.view_name(), at.elapsed());
                // A prepared write that needs a text opens the editor.
                if let Some(initial) = app.take_edit() {
                    let text = edit(tui, &mut events, initial, kitty, mouse).await?;
                    app.edited(text);
                }
                frame_after_update(&mut events, app, &ev, drawn);
            }
            Event::FocusGained => {
                app.focus(true);
                // The OS may have switched between dark and light while
                // the window was away (NEX-284). Never mode 2031: its
                // reports are `CSI ? 997 ; n n`, and crossterm drops keys
                // after an answer it does not know.
                if asked.background && probe.is_none() && backdrop.is_some() {
                    terminal::ask_colours(tui)?;
                    events.colours_asked();
                }
            }
            Event::Background(heard) => {
                if backdrop != Some(heard) {
                    backdrop = Some(heard);
                    app.set_background(Some(heard.kind), heard.colours());
                    log_background(app, "the terminal answered later");
                    events.request_frame();
                }
            }
            Event::FocusLost => app.focus(false),
            Event::Tick => events.request_frame(),
            Event::Draw => {
                app.set_now(gic_core::time::now_ms());
                if let Some(text) = app.take_clipboard() {
                    terminal::send_to_clipboard(tui, &text)?;
                }
                while let Some(text) = app.take_alert() {
                    terminal::alert(tui, alert_method, &text)?;
                }
                terminal::take_written();
                let start = std::time::Instant::now();
                terminal::draw_synced(tui, |frame| app.render_linked(frame))?;
                let took = start.elapsed();
                let written = terminal::take_written();
                drawn = true;
                timing::phase("first_frame");
                if timing::frame(took) {
                    // The log queue never waits for the disk.
                    let size = tui.size().unwrap_or_default();
                    tracing::warn!(
                        view = app.view_name(),
                        cols = size.width,
                        rows = size.height,
                        ms = took.as_secs_f64() * 1000.0,
                        // Drawing, or waiting for the terminal (NEX-116).
                        render_ms = took.saturating_sub(written.time).as_secs_f64() * 1000.0,
                        write_ms = written.time.as_secs_f64() * 1000.0,
                        bytes = written.bytes,
                        "slow frame"
                    );
                }
                if let Some(at) = key_at.take() {
                    let waited = at.elapsed();
                    if timing::key_to_frame(waited) {
                        // What the steps and this frame do not explain is
                        // time the loop waited or was not running (NEX-116).
                        tracing::warn!(
                            view = app.view_name(),
                            ms = waited.as_secs_f64() * 1000.0,
                            frame_ms = took.as_secs_f64() * 1000.0,
                            steps_ms = busy.as_secs_f64() * 1000.0,
                            "slow key to frame"
                        );
                    }
                }
                app.ask_prefetch();
                // The session was too busy for a command: try again soon,
                // whether or not anything else draws (NEX-145).
                if app.resend() {
                    events.request_frame_within(RESEND_EVERY);
                }
                // A tint's next step (NEX-255): frames only while one runs.
                if let Some(at) = app.next_frame_ms() {
                    let left = at - gic_core::time::now_ms();
                    events.request_frame_within(std::time::Duration::from_millis(
                        u64::try_from(left).unwrap_or(0),
                    ));
                }
                // The message goes after its time: one frame then, no
                // redraw before (NEX-157).
                if let Some(until) = app.message_until_ms() {
                    let left = until - gic_core::time::now_ms();
                    events.request_frame_within(std::time::Duration::from_millis(
                        u64::try_from(left).unwrap_or(0),
                    ));
                }
            }
            Event::Quit => {
                app.leave_views();
                break;
            }
            Event::Signal(status) => {
                app.leave_views();
                return Ok(Exit::Signal(status));
            }
        }
    }
    Ok(Exit::Quit)
}

/// One step on the UI loop that alone takes a frame's budget: a key or a
/// session update (NEX-116). It names the step and the view, never the key:
/// keys can be typed text.
fn slow_step(step: &'static str, view: &'static str, took: std::time::Duration) {
    if took > timing::frame_budget() {
        tracing::warn!(step, view, ms = took.as_secs_f64() * 1000.0, "slow step");
    }
}

/// Hand the terminal to the user's editor for a write's text (NEX-37),
/// then take it back. The editor runs on the blocking pool; the input
/// stream is dropped first, so it cannot read the editor's keys.
async fn edit(
    tui: &mut Tui,
    events: &mut Events<EventStream>,
    initial: String,
    kitty: bool,
    mouse: bool,
) -> io::Result<std::result::Result<String, String>> {
    // gh's order (NEX-245): asking gh for its `editor` setting runs gh,
    // so the choice is made on the blocking pool too.
    events.stop_terminal();
    terminal::restore_if_active();
    let text = tokio::task::spawn_blocking(move || {
        let command = gic_core::review::editor_command(
            |k| std::env::var(k).ok(),
            || gic_core::review::gh_editor("gh".as_ref()),
        )?;
        gic_core::review::edit_text(&command, &initial)
    })
    .await
    .unwrap_or_else(|e| Err(format!("the editor stopped: {e}")));
    events.discard_interrupt();
    *tui = terminal::init(kitty, mouse)?;
    // Some terminals keep the old screen: clear it, so the first frame
    // (drawn on a fresh buffer) repaints every cell. No cursor query.
    ratatui::backend::Backend::clear(tui.backend_mut())?;
    events.start_terminal(EventStream::new());
    events.request_frame();
    Ok(text)
}
