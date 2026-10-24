//! Programs ngt runs and waits for: gh for the token, a clipboard tool
//! (NEX-148, NEX-133). ngt never waits longer than a limit and never
//! leaves one running: past the limit it stops the program and reaps it.
//! Std only; tokio's `process` feature stays off.

use std::io::{Read, Write};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// ngt exits: every program `run` waits for stops now.
static STOP: AtomicBool = AtomicBool::new(false);
/// Programs `run` waits for now.
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// ngt is about to exit: stop every program `run` still waits for, and
/// wait at most `within` until each is reaped. Without it, a gh that
/// waits on a locked keyring outlives ngt.
pub fn stop_all(within: Duration) {
    STOP.store(true, Ordering::SeqCst);
    let start = Instant::now();
    while RUNNING.load(Ordering::SeqCst) > 0 && start.elapsed() < within {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Counts a running program until it is reaped.
struct Running;

impl Running {
    fn new() -> Self {
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How a program ended.
#[derive(Debug)]
pub enum Ended {
    /// It exited; `stdout` holds at most the cap it was run with.
    Exited { status: ExitStatus, stdout: Vec<u8> },
    /// It did not end within the limit, or ngt exits: it was stopped and
    /// reaped.
    TimedOut,
}

/// Run `cmd` with `input` on its standard input (else none) and its
/// error output dropped. With `stdout_cap`, read at most that many bytes
/// of its output; else drop it. Wait at most `limit`.
///
/// After a stop ngt does not wait for the output: a program the child
/// started can hold the pipe open. A tool that leaves such a program
/// behind on purpose (xclip serves the clipboard) runs without
/// `stdout_cap`. The same holds for the input: a program the child
/// started that inherits its stdin and never reads it keeps the thread
/// that writes the input blocked; nothing joins that thread. A child
/// that exits right at the limit can be reported as `TimedOut`.
pub fn run(
    cmd: &mut Command,
    input: Option<&[u8]>,
    stdout_cap: Option<usize>,
    limit: Duration,
) -> std::io::Result<Ended> {
    let start = Instant::now();
    let mut child = cmd
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(if stdout_cap.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(Stdio::null())
        .spawn()?;
    let _running = Running::new();
    // The output is read on its own thread, so a full pipe never stops
    // the program and the wait below keeps its limit.
    let read = match (child.stdout.take(), stdout_cap) {
        (Some(out), Some(cap)) => {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let got = out.take(cap as u64).read_to_end(&mut buf).map(|_| buf);
                let _ = tx.send(got);
            });
            Some(rx)
        }
        _ => None,
    };
    // A clipboard tool can stop reading before the whole input fits in
    // its pipe. Write on a separate thread so the deadline still kills
    // and reaps the child. Dropping stdin after the write sends EOF.
    let written = match (child.stdin.take(), input) {
        (Some(mut stdin), Some(text)) => {
            let text = text.to_vec();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(stdin.write_all(&text));
            });
            Some(rx)
        }
        _ => None,
    };
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) if start.elapsed() < limit && !STOP.load(Ordering::SeqCst) => {
                std::thread::sleep(Duration::from_millis(20))
            }
            Ok(None) => break Err(None),
            Err(e) => break Err(Some(e)),
        }
    };
    let status = match status {
        Ok(status) => status,
        Err(e) => {
            // Never leave a child behind (NEX-133): stop it, and reap it.
            let _ = child.kill();
            let _ = child.wait();
            return match e {
                None => Ok(Ended::TimedOut),
                Some(e) => Err(e),
            };
        }
    };
    if let Some(rx) = written {
        match rx.recv_timeout(limit.saturating_sub(start.elapsed())) {
            Ok(result) => result?,
            Err(_) => return Ok(Ended::TimedOut),
        }
    }
    let stdout = match read {
        None => Vec::new(),
        Some(rx) => match rx.recv_timeout(limit.saturating_sub(start.elapsed())) {
            Ok(got) => got?,
            Err(_) => return Ok(Ended::TimedOut),
        },
    };
    Ok(Ended::Exited { status, stdout })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    #[test]
    fn output_is_read_up_to_its_cap() {
        let ended = run(
            &mut sh("printf 'token-123'; exit 3"),
            None,
            Some(5),
            Duration::from_secs(5),
        )
        .unwrap();
        let Ended::Exited { status, stdout } = ended else {
            panic!("{ended:?}");
        };
        assert_eq!(status.code(), Some(3));
        assert_eq!(stdout, b"token");
    }

    #[test]
    fn input_reaches_the_program() {
        let ended = run(
            &mut sh("read line; printf '%s' \"$line\""),
            Some(b"hello\n"),
            Some(64),
            Duration::from_secs(5),
        )
        .unwrap();
        assert!(matches!(ended, Ended::Exited { stdout, .. } if stdout == b"hello"));
    }

    #[test]
    #[ignore]
    fn child_input_helper() {
        std::thread::sleep(Duration::from_secs(2));
    }

    #[test]
    fn a_program_that_does_not_read_input_still_times_out() {
        // Run an ignored helper in this test binary. It does not read its
        // stdin, but it exits after two seconds, so the old implementation
        // is proven to wait rather than leaving an unbounded helper.
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        let helper = format!(
            "{}::child_input_helper",
            module_path!().split_once("::").unwrap().1
        );
        cmd.args(["--exact", &helper, "--ignored"]);
        let start = Instant::now();
        // The clipboard accepts up to 100,000 bytes, more than a pipe
        // holds when the program does not read it.
        let ended = run(
            &mut cmd,
            Some(&vec![b'x'; 100_000]),
            None,
            Duration::from_millis(100),
        )
        .unwrap();
        assert!(matches!(ended, Ended::TimedOut), "{ended:?}");
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    /// A program that hangs is stopped at the limit and reaped: no
    /// process is left (NEX-148).
    #[test]
    fn a_program_that_hangs_is_stopped_at_the_limit() {
        let pid_file = std::env::temp_dir().join(format!("ngt-child-{}", std::process::id()));
        // Not `sleep`: the clipboard test looks for sleeping children of
        // this test process, and tests run at the same time.
        let script = format!("echo $$ > '{}'; exec tail -f /dev/null", pid_file.display());
        let start = Instant::now();
        let ended = run(&mut sh(&script), None, Some(64), Duration::from_millis(300)).unwrap();
        assert!(matches!(ended, Ended::TimedOut), "{ended:?}");
        assert!(start.elapsed() < Duration::from_secs(5));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let _ = std::fs::remove_file(&pid_file);
        let alive = Command::new("kill")
            .args(["-0", pid.trim()])
            .status()
            .unwrap()
            .success();
        assert!(!alive, "process {} still runs", pid.trim());
    }
}
