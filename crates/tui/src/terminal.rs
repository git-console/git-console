//! Terminal setup, restore and synchronized drawing.
//!
//! `restore_if_active` is safe to call from a panic hook at any time: it does
//! nothing unless the TUI changed the terminal. We do not use `ratatui::init`,
//! because its restore does not pop the keyboard flags.

use std::io::{self, Stdout, Write, stdout};
use std::sync::atomic::{AtomicBool, Ordering};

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
use ratatui::{Frame, Terminal};

/// True while the terminal has changes that restore must undo.
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// True while we have keyboard flags on the terminal's stack.
static KEYBOARD_PUSHED: AtomicBool = AtomicBool::new(false);

pub type Tui = Terminal<CrosstermBackend<Stdout>>;

/// Enter raw mode and the alternate screen, and enable bracketed paste,
/// focus events and, where it works, the kitty keyboard protocol.
///
/// On failure, undo what was done and return the error.
pub fn init() -> io::Result<Tui> {
    // Set first, so that a restore after a partial init undoes that part.
    ACTIVE.store(true, Ordering::SeqCst);
    let result = enter();
    if result.is_err() {
        restore_if_active();
    }
    result
}

fn enter() -> io::Result<Tui> {
    enable_raw_mode()?;
    let mut out = stdout();
    execute!(
        out,
        EnterAlternateScreen,
        EnableBracketedPaste,
        EnableFocusChange
    )?;
    // Push after entering the alternate screen: kitty keeps one flag stack
    // per screen, and restore pops before it leaves.
    if keyboard_enhancement_supported() {
        KEYBOARD_PUSHED.store(true, Ordering::SeqCst);
        execute!(
            out,
            PushKeyboardEnhancementFlags(
                KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                    | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
            )
        )?;
    }
    Terminal::new(CrosstermBackend::new(out))
}

/// Probe for the kitty keyboard protocol.
///
/// crossterm sends the flag query and a device attributes query, and waits
/// at most 2 s. Terminals answer the device attributes query at once, so the
/// wait ends early when the flag reply does not come.
fn keyboard_enhancement_supported() -> bool {
    // Pushing the flags always fails on Windows (crossterm #1022).
    if cfg!(windows) {
        return false;
    }
    // tmux (3.6b checked) never answers the flag query, so the probe returns
    // false inside tmux on its own; no tmux check is needed.
    crossterm::terminal::supports_keyboard_enhancement().unwrap_or(false)
}

/// Ctrl-Z: give the terminal back to the shell, stop the job as the
/// terminal would for a normal program, and take the terminal again after
/// `fg`. The whole process group stops, so `ngt | tee log` stops as one job.
/// Windows has no job control; there it does nothing.
pub fn suspend(tui: &mut Tui) -> io::Result<()> {
    #[cfg(unix)]
    {
        restore_if_active();
        // Returns once the job is continued (`fg`, `bg`, SIGCONT).
        rustix::process::kill_current_process_group(rustix::process::Signal::TSTP)?;
        *tui = init()?;
    }
    #[cfg(not(unix))]
    let _ = tui;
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
