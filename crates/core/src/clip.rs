//! Copy a page's URL or ref to the clipboard (NEX-84). Only text ngt
//! builds from checked parts (`web::url`, `web::label`): never host text,
//! so a paste cannot carry a newline or an escape into a shell. The one
//! text with lines is the doctor report (NEX-153): each line is cleaned
//! (`text::clean`), so it holds no escape either.
//!
//! The clipboard is where the user sits. On this machine: its tool first
//! (pbcopy, wl-copy, xclip, xsel, clip.exe). Over SSH that would fill the
//! remote machine's clipboard, so there the terminal gets the text by OSC
//! 52, which the TUI writes: only the UI loop writes to the terminal. In
//! tmux, `tmux load-buffer -w -` sets tmux's buffer and sends it on to the
//! terminal; tmux drops an app's own OSC 52 unless `set-clipboard on`.
//! OSC 52 is write only: ngt never asks the terminal for the clipboard.

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

/// Longest text ngt copies. Refs and URLs are far shorter.
pub const MAX_BYTES: usize = 100_000;

/// How the text reached the clipboard.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Copied {
    /// A clipboard tool on this machine took it.
    Tool(String),
    /// tmux took it into its buffer and sends it on to the terminal.
    Tmux,
    /// Not yet: the terminal gets it by OSC 52, written by the TUI. No
    /// terminal answers, so it may ignore it.
    Terminal,
}

/// One way to copy, in the order they are tried.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Way {
    /// A program that reads the text on its standard input.
    Tool(Vec<String>),
    Tmux,
    Terminal,
}

/// What the choice depends on, read once per copy.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Env {
    pub tmux: bool,
    /// An SSH session: this machine's clipboard is not the user's.
    pub ssh: bool,
    pub wayland: bool,
    pub x11: bool,
    pub wsl: bool,
}

impl Env {
    pub fn read() -> Self {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        Self {
            tmux: set("TMUX"),
            ssh: set("SSH_TTY") || set("SSH_CONNECTION") || set("SSH_CLIENT"),
            wayland: set("WAYLAND_DISPLAY"),
            x11: set("DISPLAY"),
            wsl: set("WSL_DISTRO_NAME"),
        }
    }
}

/// The ways to try, best first. `on_path` says whether a program is on
/// `PATH`.
pub fn ways(env: Env, os: crate::web::Os, on_path: &dyn Fn(&str) -> bool) -> Vec<Way> {
    use crate::web::Os;
    let tool = |w: &[&str]| Way::Tool(w.iter().map(|s| (*s).to_owned()).collect());
    let mut out = Vec::new();
    if !env.ssh {
        match os {
            Os::Mac => out.push(tool(&["pbcopy"])),
            Os::Windows => out.push(tool(&["clip"])),
            Os::Linux => {
                let candidates: [(bool, &[&str]); 4] = [
                    (env.wsl, &["clip.exe"]),
                    (env.wayland, &["wl-copy"]),
                    (env.x11, &["xclip", "-selection", "clipboard"]),
                    (env.x11, &["xsel", "--clipboard", "--input"]),
                ];
                out.extend(
                    candidates
                        .iter()
                        .filter(|(when, w)| *when && on_path(w[0]))
                        .map(|(_, w)| tool(w)),
                );
            }
        }
    }
    if env.tmux {
        out.push(Way::Tmux);
    }
    out.push(Way::Terminal);
    out
}

/// Copy `text`, trying each way in turn. Blocking: run it in a worker.
/// `Ok(Copied::Terminal)`: the TUI must send `osc52(text)`.
pub fn copy(text: &str) -> Result<Copied, String> {
    if text.len() > MAX_BYTES {
        return Err("too long to copy".into());
    }
    let mut failed = Vec::new();
    for way in ways(Env::read(), crate::web::Os::this(), &crate::web::on_path) {
        let words = match &way {
            Way::Terminal => return Ok(Copied::Terminal),
            Way::Tool(words) => words.clone(),
            Way::Tmux => ["tmux", "load-buffer", "-w", "-"]
                .map(String::from)
                .to_vec(),
        };
        match run(&words, text, Duration::from_secs(2)) {
            Ok(()) => {
                return Ok(match way {
                    Way::Tmux => Copied::Tmux,
                    _ => Copied::Tool(words[0].clone()),
                });
            }
            Err(e) => {
                tracing::warn!("copying with `{}` failed: {e}", words[0]);
                failed.push(words[0].clone());
            }
        }
    }
    Err(format!("{} failed", failed.join(", ")))
}

/// Run `words` with `text` on its standard input; no terminal. Waits up
/// to 2 s: xclip and wl-copy stay in the background to serve the text,
/// but their first process exits at once.
fn run(words: &[String], text: &str, limit: Duration) -> Result<(), String> {
    let (program, args) = words.split_first().ok_or("no command")?;
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    // The input closes at the end of this statement: the tool sees EOF.
    let written = match child.stdin.take() {
        Some(mut input) => input.write_all(text.as_bytes()).map_err(|e| e.to_string()),
        None => Err("no input".into()),
    };
    let start = std::time::Instant::now();
    let outcome = match written {
        Err(e) => Err(e),
        Ok(()) => loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return Err(status.to_string()),
                Ok(None) if start.elapsed() < limit => {
                    std::thread::sleep(Duration::from_millis(50))
                }
                Ok(None) => break Err(format!("did not finish within {} s", limit.as_secs())),
                Err(e) => break Err(e.to_string()),
            }
        },
    };
    // Never leave a child behind (NEX-133): stop it, and reap it.
    let _ = child.kill();
    let _ = child.wait();
    outcome
}

/// The OSC 52 sequence that sets the terminal's clipboard to `text`. The
/// text goes base64-encoded, so no byte of it can end the sequence.
pub fn osc52(text: &str) -> String {
    format!("\x1b]52;c;{}\x07", base64(text.as_bytes()))
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ABC[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::web::Os;

    #[test]
    fn base64_matches_the_standard() {
        // RFC 4648, section 10.
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
        assert_eq!(
            osc52("cli/cli#1"),
            "\x1b]52;c;Y2xpL2NsaSMx\x07",
            "ends with BEL, no escape inside"
        );
    }

    /// This machine's tool first; over SSH never (it would fill the remote
    /// clipboard); tmux before the terminal; the terminal always last.
    #[test]
    fn the_ways_follow_where_the_user_sits() {
        let all = |_: &str| true;
        let none = |_: &str| false;
        let names = |ways: Vec<Way>| -> Vec<String> {
            ways.into_iter()
                .map(|w| match w {
                    Way::Tool(words) => words[0].clone(),
                    Way::Tmux => "tmux".into(),
                    Way::Terminal => "osc52".into(),
                })
                .collect()
        };
        let env = Env::default();
        assert_eq!(names(ways(env, Os::Mac, &all)), ["pbcopy", "osc52"]);
        assert_eq!(names(ways(env, Os::Windows, &all)), ["clip", "osc52"]);
        let tmux = Env { tmux: true, ..env };
        assert_eq!(
            names(ways(tmux, Os::Mac, &all)),
            ["pbcopy", "tmux", "osc52"]
        );
        let ssh = Env { ssh: true, ..env };
        assert_eq!(names(ways(ssh, Os::Mac, &all)), ["osc52"]);
        let ssh_tmux = Env {
            ssh: true,
            tmux: true,
            ..env
        };
        assert_eq!(names(ways(ssh_tmux, Os::Linux, &all)), ["tmux", "osc52"]);
        let x11 = Env { x11: true, ..env };
        assert_eq!(
            names(ways(x11, Os::Linux, &all)),
            ["xclip", "xsel", "osc52"]
        );
        assert_eq!(
            names(ways(x11, Os::Linux, &none)),
            ["osc52"],
            "no tool installed"
        );
        let wayland = Env {
            wayland: true,
            ..env
        };
        assert_eq!(names(ways(wayland, Os::Linux, &all)), ["wl-copy", "osc52"]);
        let wsl = Env { wsl: true, ..env };
        assert_eq!(names(ways(wsl, Os::Linux, &all)), ["clip.exe", "osc52"]);
        assert_eq!(names(ways(env, Os::Linux, &all)), ["osc52"], "no display");
    }

    /// NEX-133: a tool that does not finish is stopped and reaped: no
    /// child of ngt is left behind.
    #[cfg(unix)]
    #[test]
    fn a_tool_that_hangs_is_stopped_and_reaped() {
        let words = ["sleep", "30"].map(String::from);
        let started = std::time::Instant::now();
        let got = run(&words, "x", Duration::from_millis(100));
        assert!(got.is_err(), "{got:?}");
        assert!(started.elapsed() < Duration::from_secs(5));
        let ps = Command::new("ps")
            .args(["-A", "-o", "ppid=,stat=,comm="])
            .output()
            .unwrap();
        let me = std::process::id().to_string();
        let left: Vec<String> = String::from_utf8_lossy(&ps.stdout)
            .lines()
            .filter(|l| {
                let mut f = l.split_whitespace();
                f.next() == Some(me.as_str())
                    // A zombie reads `Z <defunct>` on macOS.
                    && (f.next().is_some_and(|s| s.starts_with('Z')) || l.contains("sleep"))
            })
            .map(str::to_owned)
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_long_text_is_refused() {
        assert!(copy(&"x".repeat(MAX_BYTES + 1)).is_err());
    }
}
