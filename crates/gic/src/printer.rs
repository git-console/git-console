//! The records of `gic watch` go to stdout through a thread of its own
//! (#1006). A reader that keeps the pipe open and stops reading blocks the
//! write: on the loop's thread that write also held Ctrl-C and `--timeout`,
//! so only SIGKILL ended the process.

use std::time::Duration;

use gic_cli::output::{self, OutputMode};
use gic_core::{Error, Result};
use tokio::sync::mpsc;

/// Lines that wait for the reader. Few: the loop then waits for room, as
/// it waited for the write before.
const QUEUE: usize = 16;
/// How long the end waits for the lines still in the queue.
const LAST_LINES: Duration = Duration::from_secs(2);

pub struct Printer {
    lines: mpsc::Sender<String>,
    /// Closes when the thread has ended.
    ended: std::sync::mpsc::Receiver<()>,
}

impl Printer {
    pub fn start(out: OutputMode) -> Result<Self> {
        let (lines, mut queue) = mpsc::channel::<String>(QUEUE);
        let (alive, ended) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("gic-print".into())
            .spawn(move || {
                let _alive = alive;
                while let Some(line) = queue.blocking_recv() {
                    if output::print(&line, out).is_err() {
                        // Nobody reads: the next `print` says so.
                        break;
                    }
                }
            })
            .map_err(|e| Error::io("cannot start the output thread", e))?;
        Ok(Self { lines, ended })
    }

    /// Print one line, in order. It waits while the queue is full; dropped
    /// then, the line is not printed. `false`: nobody reads any more.
    pub async fn print(&self, line: String) -> bool {
        self.lines.send(line).await.is_ok()
    }

    /// Wait for the last lines, but not for a reader that does not read.
    pub fn finish(self) {
        drop(self.lines);
        if self.ended.recv_timeout(LAST_LINES) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            tracing::warn!("watch: nobody read the last records in time");
        }
    }
}
