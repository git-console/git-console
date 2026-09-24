//! Terminal UI front-end. The app shell arrives in NEX-13.
//!
//! This crate never prints to stdout or stderr: the terminal belongs to the
//! TUI while it runs. Diagnostics go to the log.
#![deny(clippy::print_stdout, clippy::print_stderr)]

pub mod terminal;

use ngt_core::{Error, Result};

/// Run the TUI until the user quits.
pub async fn run() -> Result<()> {
    Err(Error::NotImplemented("the TUI (NEX-13)"))
}
