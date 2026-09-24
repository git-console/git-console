//! Terminal state. NEX-13 adds entering raw mode and the alternate screen.
//!
//! `restore_if_active` is safe to call from a panic hook at any time: it does
//! nothing unless the TUI changed the terminal.

use std::sync::atomic::{AtomicBool, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Undo every terminal change the TUI made. Idempotent.
pub fn restore_if_active() {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        // NEX-13: leave the alternate screen, pop keyboard flags, disable raw
        // mode, show the cursor. Attempt every step even if one fails.
    }
}
