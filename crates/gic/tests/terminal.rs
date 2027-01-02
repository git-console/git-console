//! The real binary in a real terminal (NEX-12, ADR 0014).
//!
//! - Cold start: from spawn to the first frame that shows the cached list,
//!   with 2,000 PRs in the cache. Budget: median < 100 ms; p95 stall gate < 500 ms.
//! - Smoke: the list draws, every frame is inside synchronized output
//!   markers, `q` quits with status 0 and restores the terminal.
//! - The same smoke run inside tmux (`GIC_REQUIRE_TMUX=1` makes a missing
//!   tmux an error; CI sets it); tmux sees that gic wants the wheel.
//!
//! CI's speed job runs these tests optimized (the bench profile, NEX-359),
//! the check job in debug (NEX-147). The cold start of a debug binary is within about 25 % of
//! release (SQLite is always optimized); key to frame is not.
//! Tests in one binary run in parallel and would compete for the CPU with
//! the timing runs, so every test here holds `SERIAL`.
//!
//! Unix only: it drives a pty.
#![cfg(unix)]

mod fixture;

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

const COLS: u16 = 200;
const ROWS: u16 = 50;
/// The fixture's section holds 2,000 PRs; the list loads the first 1,000.
const LOADED: &str = "(1000 of 2000)";

/// One test at a time: the timing test must not share the CPU.
static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn serial() -> std::sync::MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

const RUNS: usize = 30;
const KEYS: usize = 60;
/// 16 ms is the budget (brief), gated in release by CI's speed job
/// (NEX-147). A debug build is slower (median 7 ms here, 12 ms on CI);
/// there the gate is coarse and catches a late frame, not a slow one.
const KEY_BUDGET: Duration = Duration::from_millis(if cfg!(debug_assertions) { 50 } else { 16 });
/// The cold start budget (brief): the median of 30 starts must keep it.
const MEDIAN_BUDGET: Duration = Duration::from_millis(100);
/// The queue comes after two reads, and a debug build is slow at both: on
/// CI its median was 103 ms, against 30 ms in release (#1074). In debug the
/// gate is coarse, so a slower queue shows only in the speed job.
const QUEUE_MEDIAN_BUDGET: Duration = if cfg!(debug_assertions) {
    Duration::from_millis(200)
} else {
    MEDIAN_BUDGET
};
/// A coarse gate against stalls, not the budget (NEX-74). Of 30 starts
/// the p95 is the second slowest, and one hiccup of a shared runner sets
/// it: CI saw 172 to 256 ms with a median of 24 to 35 ms and no change
/// in gic (local runs: p95 under 40 ms). A real regression moves the
/// median; a stall of the app (a blocking call, a lost wake-up) still
/// passes 500 ms.
const P95_BUDGET: Duration = Duration::from_millis(500);

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    /// Private directories with a fresh 2,000-PR cache as the last account.
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gic-term-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("empty-bin")).unwrap();
        fixture::write(&root.join("cache"), &root.join("state"), 2_000);
        let sb = Self { root };
        sb.config("");
        sb
    }

    /// The config `text` (`[ui]` keys first), with the PR list as the
    /// start view: most tests here drive the list.
    fn config(&self, text: &str) {
        std::fs::write(
            self.root.join("config/config.toml"),
            format!("[ui]\nstart = \"prs\"\n{text}"),
        )
        .unwrap();
    }

    /// No config, as on a first run: gic starts on the queue (NEX-453).
    fn starts_on_the_queue(self) -> Self {
        std::fs::remove_file(self.root.join("config/config.toml")).unwrap();
        self
    }

    /// Private directories with no cache: the test writes its own.
    fn bare(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("gic-term-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("config")).unwrap();
        std::fs::create_dir_all(root.join("empty-bin")).unwrap();
        let sb = Self { root };
        sb.config("");
        sb
    }

    /// An empty PATH: `gh` is not found, so the session never reaches the
    /// network. Without PATH the system would search /bin and /usr/bin.
    fn env(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("PATH", self.root.join("empty-bin")),
            ("HOME", self.root.clone()),
            ("GIC_CONFIG_DIR", self.root.join("config")),
            ("GIC_CACHE_DIR", self.root.join("cache")),
            ("GIC_STATE_DIR", self.root.join("state")),
            ("TERM", "xterm-256color".into()),
            // No real request to GitHub in a timing test (NEX-191); the
            // update test turns the check on again.
            ("GIC_NO_UPDATE_NOTIFIER", "1".into()),
        ]
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// `gic` on a new pseudo-terminal. A reader thread forwards its output.
struct Pty {
    child: Child,
    master: std::fs::File,
    output: mpsc::Receiver<Vec<u8>>,
    screen: vt100::Parser,
    /// Every byte the app wrote, for the marker check.
    bytes: Vec<u8>,
    /// The answer to the keyboard probe; `None` never answers.
    answer: Option<&'static [u8]>,
}

impl Pty {
    fn spawn(sb: &Sandbox) -> Self {
        Self::spawn_with(sb, &[])
    }

    /// With `env` over the sandbox's environment; an empty value unsets.
    fn spawn_with(sb: &Sandbox, env: &[(&str, &str)]) -> Self {
        Self::spawn_args(sb, &[], env)
    }

    /// `gic` with `args`, and `env` as in `spawn_with`.
    fn spawn_args(sb: &Sandbox, args: &[&str], env: &[(&str, &str)]) -> Self {
        Self::spawn_program(Path::new(env!("CARGO_BIN_EXE_gic")), sb, args, env)
    }

    /// `program` (a copy of gic, or a link to one) as in `spawn_args`.
    fn spawn_program(program: &Path, sb: &Sandbox, args: &[&str], env: &[(&str, &str)]) -> Self {
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        // Neither end may pass to the app: with its own copy of the master
        // it never sees a hang-up, and outlives a failed test (NEX-113).
        // macOS has no close-on-exec flag for `openpt`.
        rustix::io::fcntl_setfd(&master, rustix::io::FdFlags::CLOEXEC).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let slave: OwnedFd = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .unwrap();
        rustix::termios::tcsetwinsize(
            &slave,
            Winsize {
                ws_row: ROWS,
                ws_col: COLS,
                ws_xpixel: 0,
                ws_ypixel: 0,
            },
        )
        .unwrap();
        // The app finds its terminal through stdin and stdout; it does not
        // need the pty as its controlling terminal.
        let mut cmd = Command::new(program);
        cmd.args(args);
        // Its own process group, as a shell gives each job: Ctrl-Z stops
        // the group, and must never stop the test runner.
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        cmd.env_clear().envs(sb.env());
        for (k, v) in env {
            if v.is_empty() {
                cmd.env_remove(k);
            } else {
                cmd.env(k, v);
            }
        }
        cmd.stdin(Stdio::from(slave.try_clone().unwrap()))
            .stdout(Stdio::from(slave.try_clone().unwrap()))
            .stderr(Stdio::from(slave));
        let child = cmd.spawn().unwrap();
        drop(cmd); // closes our copies of the slave, so reads end at exit

        let master = std::fs::File::from(master);
        let mut reader = master.try_clone().unwrap();
        let (tx, output) = mpsc::channel();
        std::thread::spawn(move || {
            let mut buf = [0u8; 65536];
            // Linux returns EIO once the child is gone; either way we stop.
            while let Ok(n @ 1..) = reader.read(&mut buf) {
                if tx.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            master,
            output,
            screen: vt100::Parser::new(
                std::num::NonZeroU16::new(ROWS).expect("test rows are non-zero"),
                std::num::NonZeroU16::new(COLS).expect("test columns are non-zero"),
                0,
            ),
            bytes: Vec::new(),
            answer: Some(LEGACY),
        }
    }

    /// Read output until a complete frame satisfies `done`, answering the
    /// terminal probe on the way. Returns false on timeout.
    fn until(&mut self, timeout: Duration, done: impl Fn(&vt100::Screen) -> bool) -> bool {
        let end = Instant::now() + timeout;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Ok(chunk) = self.output.recv_timeout(left) else {
                return false;
            };
            let from = self.bytes.len();
            self.screen.process(&chunk);
            self.bytes.extend_from_slice(&chunk);
            // crossterm's keyboard probe ends with a device attributes query.
            if let Some(answer) = self.answer
                && arrived(&self.bytes, from, b"\x1b[c")
            {
                self.master.write_all(answer).unwrap();
            }
            if arrived(&self.bytes, from, b"\x1b[?2026l") && done(self.screen.screen()) {
                return true;
            }
        }
        false
    }

    /// Press `q` and return the exit status.
    fn quit(mut self) -> (Option<i32>, Vec<u8>) {
        self.master.write_all(b"q").unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status.code();
            }
            if Instant::now() > end {
                let _ = self.child.kill();
                panic!("gic did not quit within 5 s");
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        while let Ok(chunk) = self.output.recv_timeout(Duration::from_millis(200)) {
            self.bytes.extend_from_slice(&chunk);
        }
        (status, std::mem::take(&mut self.bytes))
    }
}

/// A test that fails never reaches `quit`: end the app here.
impl Drop for Pty {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A terminal without the kitty keyboard protocol: device attributes only.
const LEGACY: &[u8] = b"\x1b[?1;2c";
/// A kitty-protocol terminal: its flags, then the device attributes.
const KITTY: &[u8] = b"\x1b[?0u\x1b[?62;22c";
/// The flags gic pushes: disambiguate (1) and alternate keys (4).
const PUSH: &[u8] = b"\x1b[>5u";
const POP: &[u8] = b"\x1b[<1u";
/// Mouse buttons and the wheel in SGR form, and back off (NEX-97).
const MOUSE_START: &[u8] = b"\x1b[?1000h\x1b[?1006h";
const MOUSE_STOP: &[u8] = b"\x1b[?1006l\x1b[?1000l";

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// `marker` ends in the bytes from `from` on, also when a read split it:
/// its start may lie in the bytes before (NEX-211). A frame's end marker
/// split over two reads was missed, and the test then took a later frame.
fn arrived(bytes: &[u8], from: usize, marker: &[u8]) -> bool {
    let start = from.saturating_sub(marker.len() - 1);
    find(&bytes[start..], marker).is_some()
}

/// NEX-211: a marker found whole, split over two reads, or not yet whole.
#[test]
fn a_marker_split_over_two_reads_is_found() {
    let end = b"\x1b[?2026l";
    let bytes = [b"frame".as_slice(), end].concat();
    for cut in 1..end.len() {
        assert!(arrived(&bytes, 5 + cut, end), "cut at {cut}");
    }
    assert!(arrived(&bytes, 0, end));
    assert!(!arrived(&bytes, bytes.len(), end), "nothing new");
    assert!(!arrived(&bytes[..bytes.len() - 1], 3, end), "not whole yet");
}

fn row(screen: &vt100::Screen, n: u16) -> String {
    screen.rows(0, COLS).nth(usize::from(n)).unwrap_or_default()
}

/// The selected PR's repo and number: the number from the first list
/// row, the repo from the preview beside it (NEX-254), which names it in
/// full; the list's repo column is too narrow for that.
fn selected_ref(screen: &vt100::Screen) -> (String, u64) {
    let line = row(screen, first_row(screen));
    let list = line.split('│').next().unwrap_or_default();
    let number: u64 = list
        .split_whitespace()
        .find_map(|w| w.strip_prefix('#')?.parse().ok())
        .expect("a number on the first row");
    let tail = format!("#{number}");
    let repo = screen
        .rows(0, COLS)
        .flat_map(|r| {
            r.split_whitespace()
                .filter_map(|w| w.strip_suffix(tail.as_str()).map(str::to_owned))
                .collect::<Vec<_>>()
        })
        .find(|w| w.starts_with("example-org/"))
        .expect("the preview names the selected PR's repo");
    (repo, number)
}

/// The rows of the header at `COLS`x`ROWS`: its line and a blank row
/// (NEX-450). The list's section line is the first row under it.
const HEADER_ROWS: u16 = 2;
/// The screen row of the first PR in the list.
const FIRST_ROW: u16 = HEADER_ROWS + 2;

/// The screen row of the list's first PR: under its column heads, which
/// move down a line while a banner says the sync failed (NEX-254; the
/// sandbox has no token).
fn first_row(screen: &vt100::Screen) -> u16 {
    (HEADER_ROWS..ROWS)
        .find(|&r| row(screen, r).starts_with(" C R"))
        .map_or(FIRST_ROW, |r| r + 1)
}

/// The screen row of the selected list row: in reverse video, or on the
/// selection tone once the terminal has said its background colour
/// (NEX-252).
fn selected_row(screen: &vt100::Screen) -> Option<u16> {
    (first_row(screen)..ROWS).find(|&r| {
        screen
            .cell(r, 1)
            .is_some_and(|c| c.inverse() || c.bgcolor() != vt100::Color::Default)
    })
}

/// The selected row as if the list started at `FIRST_ROW`, so a banner
/// does not move it.
fn selected(screen: &vt100::Screen) -> Option<u16> {
    let first = first_row(screen);
    selected_row(screen).map(|r| FIRST_ROW + (r - first))
}

/// The fixture's first PR, on the list's first row; each next row holds
/// the next number.
const FIRST_NUMBER: u64 = 10_000;

/// The selected row shows `number` (`"#10001 "`).
fn shows_selected(screen: &vt100::Screen, number: &str) -> bool {
    selected_row(screen).is_some_and(|r| row(screen, r).contains(number))
}

/// The section line is the first row under the header, or under the
/// banner that says why gic is not connected (#774).
fn shows_the_list(screen: &vt100::Screen) -> bool {
    (HEADER_ROWS..HEADER_ROWS + 3).any(|r| row(screen, r).contains(LOADED))
}

/// The queue shows rows, with the lane of the reviews that others ask for.
fn shows_the_queue(screen: &vt100::Screen) -> bool {
    screen.contents().contains("WAITING ON ME")
}

#[test]
fn cold_start_paints_the_cached_list_within_budget() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("cold");
    cold_start("the list", &sb, shows_the_list, MEDIAN_BUDGET);
}

/// NEX-453: gic starts on the queue, and in release its rows come within
/// the same budget.
#[test]
fn cold_start_paints_the_queue_within_budget() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("cold-queue").starts_on_the_queue();
    cold_start("the queue", &sb, shows_the_queue, QUEUE_MEDIAN_BUDGET);
}

/// `RUNS` starts of gic in `sb`, from the command to a screen that
/// `shows` its rows: the median must be under `budget`.
#[allow(clippy::print_stderr)]
fn cold_start(what: &str, sb: &Sandbox, shows: fn(&vt100::Screen) -> bool, budget: Duration) {
    // One warm-up run: the first launch of a new binary is slow on macOS.
    let mut times = Vec::with_capacity(RUNS);
    for run in 0..=RUNS {
        let start = Instant::now();
        let mut pty = Pty::spawn(sb);
        assert!(
            pty.until(Duration::from_secs(5), shows),
            "run {run}: not {what} within 5 s:\n{}",
            pty.screen.screen().contents()
        );
        let took = start.elapsed();
        if run == 0 {
            // The smoke checks, once.
            let screen = pty.screen.screen();
            // The top line names the places (NEX-450).
            let line = row(screen, 0);
            assert!(line.contains("queue  I issues"), "{}", screen.contents());
            assert!(screen.contents().contains("#10"), "{}", screen.contents());
            let (status, bytes) = pty.quit();
            assert_eq!(status, Some(0));
            assert_frames_are_synced(&bytes);
            let restored = find(&bytes, b"\x1b[?1049l").expect("alternate screen never left");
            assert!(restored > find(&bytes, b"\x1b[?1049h").unwrap());
        } else {
            times.push(took);
            assert_eq!(pty.quit().0, Some(0));
        }
    }
    times.sort();
    let median = times[RUNS / 2];
    let p95 = times[RUNS * 95 / 100];
    eprintln!(
        "cold start to {what}: median {median:?}, p95 {p95:?}, max {:?}",
        times[RUNS - 1]
    );
    assert!(median < budget, "median {median:?} ≥ {budget:?}");
    assert!(p95 < P95_BUDGET, "p95 {p95:?} ≥ {P95_BUDGET:?}");
}

/// NEX-22: Ctrl-Z gives the screen back and stops the job; after SIGCONT
/// (what `fg` sends) the app takes the terminal again, repaints the list and
/// still quits cleanly.
#[test]
fn ctrl_z_suspends_and_resumes() {
    let _one_at_a_time = serial();
    use rustix::process::{Pid, Signal, WaitOptions, kill_process, waitpid};
    let sb = Sandbox::new("suspend");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let pid = Pid::from_child(&pty.child);

    let typed_at = pty.bytes.len();
    pty.master.write_all(b"\x1a").unwrap(); // Ctrl-Z
    let end = Instant::now() + Duration::from_secs(5);
    let stopped = loop {
        let status = waitpid(Some(pid), WaitOptions::UNTRACED | WaitOptions::NOHANG).unwrap();
        if let Some((_, s)) = status {
            break s.stopped();
        }
        if Instant::now() >= end {
            // It failed twice on CI in two weeks and never here (macOS and
            // Linux, loaded or not): say what gic did, for the next time.
            while let Ok(chunk) = pty.output.try_recv() {
                pty.bytes.extend_from_slice(&chunk);
            }
            let left = find(&pty.bytes[typed_at..], b"\x1b[?1049l").is_some();
            let state = std::fs::read_to_string(format!("/proc/{}/stat", pid.as_raw_nonzero()))
                .unwrap_or_else(|_| "no /proc".into());
            let log = sb.log();
            let tail: Vec<&str> = log.lines().rev().take(15).collect();
            panic!(
                "gic did not stop; it left the alternate screen after Ctrl-Z: {left}; \
                 /proc stat: {state}\nlog, newest first:\n{}",
                tail.join("\n")
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(stopped, "gic ended instead of stopping");
    // It left the alternate screen before it stopped.
    while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(100)) {
        pty.bytes.extend_from_slice(&chunk);
        pty.screen.process(&chunk);
    }
    let left = find(&pty.bytes, b"\x1b[?1049l").expect("the screen was not given back");
    assert!(left > find(&pty.bytes, b"\x1b[?1049h").unwrap());
    let stopped = find(&pty.bytes, MOUSE_STOP).expect("the mouse was not given back");
    assert!(find(&pty.bytes, MOUSE_START).unwrap() < stopped && stopped < left);

    kill_process(pid, Signal::CONT).unwrap();
    let resumed_from = pty.bytes.len();
    assert!(
        pty.until(Duration::from_secs(5), shows_the_list),
        "no repaint after fg:\n{}",
        pty.screen.screen().contents()
    );
    assert!(
        find(&pty.bytes[resumed_from..], b"\x1b[?1049h").is_some(),
        "alternate screen not re-entered"
    );
    assert!(
        find(&pty.bytes[resumed_from..], MOUSE_START).is_some(),
        "the mouse not asked for again"
    );
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
}

/// NEX-113: a test that fails drops its `Pty` without `quit`. The app
/// must not live on: it held its own copy of the pty, so it never saw a
/// hang-up, and ran until someone killed it.
#[test]
fn a_dropped_terminal_leaves_no_gic_behind() {
    let _one_at_a_time = serial();
    use rustix::process::{Pid, Signal, kill_process, test_kill_process};
    let sb = Sandbox::new("dropped");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let pid = Pid::from_child(&pty.child);
    drop(pty);
    let end = Instant::now() + Duration::from_secs(5);
    while test_kill_process(pid).is_ok() {
        if Instant::now() > end {
            let _ = kill_process(pid, Signal::KILL);
            panic!("gic still runs after its terminal was dropped");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// NEX-78: a terminal that never answers the keyboard probe (some SSH
/// set-ups, serial consoles, test harnesses). crossterm's probe waited 2 s
/// before the first frame. gic paints first, stops waiting after 250 ms,
/// and then reads keys.
///
/// The log proves the order on any runner: the first frame comes before
/// the probe gives up. The time is the cold start budget in release (the
/// speed gates job); a debug build on a shared runner took 185 to 231 ms
/// in three of five starts with no change in gic (NEX-214), so there it
/// is the stall gate.
#[test]
fn a_terminal_that_never_answers_still_starts_at_once() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("silent");
    // One warm-up run: the first launch of a new binary is slow on macOS.
    let mut warm = Pty::spawn(&sb);
    assert!(warm.until(Duration::from_secs(5), shows_the_list));
    assert_eq!(warm.quit().0, Some(0));
    let mut times = Vec::new();
    for run in 0..5 {
        sb.clear_log();
        let start = Instant::now();
        let mut pty = Pty::spawn(&sb);
        pty.answer = None;
        assert!(
            pty.until(Duration::from_secs(5), shows_the_list),
            "run {run}: no list within 5 s:\n{}",
            pty.screen.screen().contents()
        );
        times.push(start.elapsed());
        // Keys work once the probe stopped waiting.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(pty.quit().0, Some(0), "run {run}");
        let log = sb.log();
        let at = |what: &str| log.find(what);
        let (frame, gave_up) = (
            at("phase=\"first_frame\""),
            at("no answer to the terminal probe in time"),
        );
        assert!(
            frame.is_some() && gave_up.is_some() && frame < gave_up,
            "run {run}: the first frame waited for the probe:\n{log}"
        );
    }
    times.sort();
    let median = times[times.len() / 2];
    eprintln!("silent terminal, start to list: {times:?}");
    let budget = if cfg!(debug_assertions) {
        P95_BUDGET
    } else {
        MEDIAN_BUDGET
    };
    assert!(median < budget, "median {median:?} ≥ {budget:?}");
}

/// NEX-114: a key typed at the first frame, before the keyboard probe's
/// answer, is not lost: over SSH the answer takes a round trip, and such
/// a key was lost every time. Also when the terminal never answers.
#[test]
fn a_key_typed_before_the_probe_answer_is_kept() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("probe-keys");
    let mut warm = Pty::spawn(&sb);
    assert!(warm.until(Duration::from_secs(5), shows_the_list));
    assert_eq!(warm.quit().0, Some(0));
    // The answer 50 ms after the key, as over SSH; then none at all.
    for late in [Some(LEGACY), None] {
        let mut pty = Pty::spawn(&sb);
        pty.answer = None;
        assert!(pty.until(Duration::from_secs(5), shows_the_list));
        pty.master.write_all(b"j").unwrap();
        if let Some(answer) = late {
            std::thread::sleep(Duration::from_millis(50));
            pty.master.write_all(answer).unwrap();
        }
        assert!(
            pty.until(Duration::from_secs(2), |s| selected(s)
                == Some(FIRST_ROW + 1)),
            "answer {late:?}: the key was lost"
        );
        assert_eq!(pty.quit().0, Some(0));
    }
}

/// A silent terminal must not make the first key wait for the full
/// capability-probe timeout.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_key_after_the_first_frame_is_ready_without_probe_reply() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("probe-ready");
    let mut warm = Pty::spawn(&sb);
    assert!(warm.until(Duration::from_secs(5), shows_the_list));
    assert_eq!(warm.quit().0, Some(0));

    let mut pty = Pty::spawn(&sb);
    pty.answer = None;
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let start = Instant::now();
    pty.master.write_all(b"j").unwrap();
    assert!(
        pty.until(Duration::from_secs(1), |s| selected(s)
            == Some(FIRST_ROW + 1)),
        "the key did not reach the list:\n{}",
        pty.screen.screen().contents()
    );
    let elapsed = start.elapsed();
    eprintln!("first key without probe reply: {elapsed:?}");
    assert!(
        elapsed < KEY_BUDGET,
        "key to frame: {elapsed:?} ≥ {KEY_BUDGET:?}"
    );
    assert_eq!(pty.quit().0, Some(0));
}

/// NEX-78: from a key written to the pty to the end of the frame that
/// shows it, in the real binary. In-process benches miss what only the
/// whole program does: the input thread, the event loop, a frame asked for
/// later than at once, the pty. `j` moves the selection in the 2,000-PR
/// list.
#[test]
fn a_key_reaches_the_screen_within_budget() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("keys");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    // Let the start settle: the session's first updates, the probe.
    pty.until(Duration::from_millis(500), |_| false);
    let mut times = Vec::with_capacity(KEYS);
    for i in 0..KEYS {
        // Type as a person does: the frame limit (120 per second) must not
        // count.
        pty.until(Duration::from_millis(20), |_| false);
        let start = Instant::now();
        pty.master.write_all(b"j").unwrap();
        // The key's frame selects the next PR, also once the list
        // scrolls: any changed screen (a sync's frame) is not the key's.
        let next = format!("#{} ", FIRST_NUMBER + i as u64 + 1);
        assert!(
            pty.until(Duration::from_secs(2), |s| shows_selected(s, &next)),
            "key {i}: {next} not selected:\n{}",
            pty.screen.screen().contents()
        );
        times.push(start.elapsed());
    }
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
    times.sort();
    let (median, p95) = (times[KEYS / 2], times[KEYS * 95 / 100]);
    eprintln!(
        "key to frame: median {median:?}, p95 {p95:?}, max {:?}",
        times[KEYS - 1]
    );
    assert!(p95 < KEY_BUDGET, "p95 {p95:?} ≥ {KEY_BUDGET:?}");
}

/// The number of the queue's selected PR: its mark is the row's first
/// cell. One pass over the screen: `row` builds every line above its own,
/// and a call for each line made a key low on the screen look 4 ms slower.
fn selected_in_the_queue(screen: &vt100::Screen) -> Option<u64> {
    let line = screen.rows(0, COLS).find(|r| r.starts_with('›'))?;
    let digits = line.split('#').nth(1)?;
    let end = digits.find(|c: char| !c.is_ascii_digit())?;
    digits[..end].parse().ok()
}

/// The same for the queue, the view gic starts on (NEX-453). A first walk
/// learns the order of its rows; then each key must select the next one.
#[test]
fn a_key_moves_the_queue_within_budget() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("queue-keys").starts_on_the_queue();
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_queue));
    pty.until(Duration::from_millis(500), |_| false);
    let mut order = vec![selected_in_the_queue(pty.screen.screen()).expect("a selected PR")];
    while order.len() <= KEYS {
        pty.master.write_all(b"j").unwrap();
        let last = order.last().copied();
        assert!(
            pty.until(Duration::from_secs(2), |s| {
                let now = selected_in_the_queue(s);
                now.is_some() && now != last
            }),
            "`j` stays on {last:?}"
        );
        order.extend(selected_in_the_queue(pty.screen.screen()));
    }
    pty.master.write_all(b"g").unwrap();
    let top = |s: &vt100::Screen| selected_in_the_queue(s) == Some(order[0]);
    assert!(pty.until(Duration::from_secs(2), top));
    let mut times = Vec::with_capacity(KEYS);
    for &next in &order[1..] {
        pty.until(Duration::from_millis(20), |_| false);
        let start = Instant::now();
        pty.master.write_all(b"j").unwrap();
        let there = |s: &vt100::Screen| selected_in_the_queue(s) == Some(next);
        assert!(
            pty.until(Duration::from_secs(2), there),
            "#{next} not selected:\n{}",
            pty.screen.screen().contents()
        );
        times.push(start.elapsed());
    }
    assert_eq!(pty.quit().0, Some(0));
    times.sort();
    let (median, p95) = (times[KEYS / 2], times[KEYS * 95 / 100]);
    eprintln!(
        "key to frame in the queue: median {median:?}, p95 {p95:?}, max {:?}",
        times[KEYS - 1]
    );
    assert!(p95 < KEY_BUDGET, "p95 {p95:?} ≥ {KEY_BUDGET:?}");
}

/// The number of the selected PR on screen.
fn selected_number(screen: &vt100::Screen) -> Option<u64> {
    let text = row(screen, selected_row(screen)?);
    let digits: String = text
        .split('#')
        .nth(1)?
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// NEX-211: keys typed faster than frames, at 60 a second, as a held key
/// repeats. Each key reaches the screen within the budget, timed to the
/// first frame that selects its PR or one after it (a frame may hold
/// several keys), and the last frame selects the last key's PR.
#[test]
fn a_burst_of_keys_reaches_the_screen_within_budget() {
    let _one_at_a_time = serial();
    const BURST: usize = 30;
    let sb = Sandbox::new("burst");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    // Let the start settle: the session's first updates, the probe.
    pty.until(Duration::from_millis(500), |_| false);
    let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::with_capacity(BURST)));
    let writer = {
        let (mut master, sent) = (pty.master.try_clone().unwrap(), sent.clone());
        std::thread::spawn(move || {
            for _ in 0..BURST {
                master.write_all(b"j").unwrap();
                sent.lock().unwrap().push(Instant::now());
                std::thread::sleep(Duration::from_micros(16_667));
            }
        })
    };
    let times = std::cell::RefCell::new(Vec::with_capacity(BURST));
    let last = FIRST_NUMBER + BURST as u64;
    let done = pty.until(Duration::from_secs(5), |s| {
        let now = Instant::now();
        let reached = selected_number(s).map_or(0, |n| n.saturating_sub(FIRST_NUMBER) as usize);
        let sent = sent.lock().unwrap();
        let mut times = times.borrow_mut();
        while times.len() < reached.min(sent.len()) {
            let at = sent[times.len()];
            times.push(now - at);
        }
        times.len() == BURST
    });
    writer.join().unwrap();
    assert!(
        done,
        "#{last} never selected:\n{}",
        pty.screen.screen().contents()
    );
    // A frame after the last one would move nothing: nothing is left over.
    pty.until(Duration::from_millis(200), |_| false);
    assert_eq!(selected_number(pty.screen.screen()), Some(last));
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
    let mut times = times.into_inner();
    times.sort();
    let (median, p95) = (times[BURST / 2], times[BURST * 95 / 100]);
    eprintln!(
        "burst key to frame: median {median:?}, p95 {p95:?}, max {:?}",
        times[BURST - 1]
    );
    assert!(p95 < KEY_BUDGET, "p95 {p95:?} ≥ {KEY_BUDGET:?}");
}

/// A key that comes right after a frame (NEX-218): a list frame takes
/// about 1 ms in release. With the frame limit on keys the p95 was 9.8
/// to 11.2 ms; without it 1.7 to 3.8 ms, also at a load average of 17.
/// 6 ms leaves room on both sides.
const RIGHT_AFTER_BUDGET: Duration = Duration::from_millis(6);

/// NEX-218: input draws at once; only updates wait for the frame limit
/// (120 frames a second). Each key goes 1 ms after the frame before it
/// reached the screen, when the limit held the next frame for 7 ms more
/// (median 9.4 ms before). `j` and `k` take turns, so the selection moves
/// between two rows and the list never scrolls: the frame that counts is
/// the one that moved it.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_key_right_after_a_frame_draws_at_once() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("key-after-frame");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    // Let the start settle: the session's first updates, the probe.
    pty.until(Duration::from_millis(500), |_| false);
    let first = selected(pty.screen.screen()).expect("the list has a selected row");
    let mut times = Vec::with_capacity(KEYS);
    for i in 0..KEYS {
        let (key, want) = if i % 2 == 0 {
            (b"j", first + 1)
        } else {
            (b"k", first)
        };
        // The last `until` returned at the end of a frame.
        std::thread::sleep(Duration::from_millis(1));
        let start = Instant::now();
        pty.master.write_all(key).unwrap();
        assert!(
            pty.until(Duration::from_secs(2), |s| selected(s) == Some(want)),
            "key {i}: the selection did not move to row {want}"
        );
        times.push(start.elapsed());
    }
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
    eprintln!(
        "key after a frame, ms: {:?}",
        times
            .iter()
            .map(|t| t.as_secs_f64() * 1000.0)
            .map(|ms| (ms * 100.0).round() / 100.0)
            .collect::<Vec<_>>()
    );
    times.sort();
    let (median, p95) = (times[KEYS / 2], times[KEYS * 95 / 100]);
    eprintln!(
        "key after a frame: median {median:?}, p95 {p95:?}, max {:?}",
        times[KEYS - 1]
    );
    assert!(
        p95 < RIGHT_AFTER_BUDGET,
        "p95 {p95:?} ≥ {RIGHT_AFTER_BUDGET:?}"
    );
}

/// A key's median under CPU load (NEX-221). Two busy threads per core:
/// through the frame timer the median was 16 to 26 ms (p95 82 to 139);
/// without it 1.5 to 1.7 ms (p95 2 to 4). The p95 is no gate: with one
/// busy thread per core it moved between 2 and 15 ms in the fixed build,
/// as the test's own threads wait for the CPU too.
const UNDER_LOAD_BUDGET: Duration = Duration::from_millis(8);

/// NEX-221: a frame that is due draws without a timer. Through a tokio
/// timer it needs a worker thread to wake the UI loop, and under CPU load
/// that worker waits for the scheduler. Two threads per core spin here
/// while keys go in; the key itself wakes the loop.
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn a_key_draws_at_once_under_cpu_load() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("key-under-load");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(500), |_| false);
    let first = selected(pty.screen.screen()).expect("the list has a selected row");
    // Stops the busy threads also when an assert fails, so the next
    // timing tests do not run beside them.
    struct Stop(std::sync::Arc<std::sync::atomic::AtomicBool>);
    impl Drop for Stop {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    }
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let stopper = Stop(stop.clone());
    let busy = 2 * std::thread::available_parallelism().map_or(4, |n| n.get());
    let hogs: Vec<_> = (0..busy)
        .map(|_| {
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            })
        })
        .collect();
    let mut times = Vec::with_capacity(KEYS);
    for i in 0..KEYS {
        let (key, want) = if i % 2 == 0 {
            (b"j", first + 1)
        } else {
            (b"k", first)
        };
        // Past the frame limit: only the timer can hold the frame.
        pty.until(Duration::from_millis(20), |_| false);
        let start = Instant::now();
        pty.master.write_all(key).unwrap();
        assert!(
            pty.until(Duration::from_secs(2), |s| selected(s) == Some(want)),
            "key {i}: the selection did not move to row {want}"
        );
        times.push(start.elapsed());
    }
    drop(stopper);
    for hog in hogs {
        hog.join().unwrap();
    }
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
    times.sort();
    let (median, p95) = (times[KEYS / 2], times[KEYS * 95 / 100]);
    eprintln!(
        "key under load ({busy} busy threads): median {median:?}, p95 {p95:?}, max {:?}",
        times[KEYS - 1]
    );
    assert!(
        median < UNDER_LOAD_BUDGET,
        "median {median:?} ≥ {UNDER_LOAD_BUDGET:?}"
    );
}

/// NEX-78: the kitty keyboard protocol is used when the terminal speaks
/// it, popped at exit, and never used when `GIC_KITTY_KEYBOARD=0` (then
/// gic does not even ask).
#[test]
fn the_kitty_protocol_follows_the_answer_and_the_switch() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("kitty");
    let run = |answer, env: &[(&'static str, &str)]| {
        let mut pty = Pty::spawn_with(&sb, env);
        pty.answer = Some(answer);
        assert!(pty.until(Duration::from_secs(5), shows_the_list));
        // The flags are pushed once the answer is read, after the first frame.
        std::thread::sleep(Duration::from_millis(300));
        let (status, bytes) = pty.quit();
        assert_eq!(status, Some(0));
        bytes
    };
    let bytes = run(KITTY, &[]);
    let pushed = find(&bytes, PUSH).expect("flags not pushed");
    let popped = find(&bytes, POP).expect("flags not popped");
    assert!(pushed < popped && popped < find(&bytes, b"\x1b[?1049l").unwrap());

    let bytes = run(LEGACY, &[]);
    assert!(find(&bytes, b"\x1b[?u").is_some(), "no probe sent");
    assert!(find(&bytes, PUSH).is_none() && find(&bytes, POP).is_none());

    for off in ["0", "off"] {
        let bytes = run(KITTY, &[("GIC_KITTY_KEYBOARD", off)]);
        assert!(find(&bytes, b"\x1b[?u").is_none(), "probe sent with {off}");
        assert!(find(&bytes, PUSH).is_none(), "flags pushed with {off}");
    }
}

/// The background query (NEX-61).
/// The colour queries: text, then background (NEX-61, NEX-252).
const ASK_BACKGROUND: &[u8] = b"\x1b]10;?\x07\x1b]11;?\x07";
/// A dark background (Catppuccin Mocha), then the device attributes.
const DARK: &[u8] = b"\x1b]10;rgb:cdcd/d6d6/f4f4\x1b\\\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[?1;2c";

impl Sandbox {
    /// The log so far; `clear_log` starts it again.
    fn log(&self) -> String {
        std::fs::read_dir(self.root.join("state/logs"))
            .map(|dir| {
                dir.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = std::fs::remove_dir_all(self.root.join("state/logs"));
    }
}

/// NEX-61: gic asks the terminal for its background only with 24-bit
/// colour and `[ui] background = "auto"`, before the keyboard query, and
/// logs what it found and why.
#[test]
fn the_background_comes_from_the_terminal_or_the_config() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("background");
    let run = |answer, env: &[(&'static str, &str)]| {
        sb.clear_log();
        let mut pty = Pty::spawn_with(&sb, env);
        pty.answer = Some(answer);
        assert!(pty.until(Duration::from_secs(5), shows_the_list));
        std::thread::sleep(Duration::from_millis(300));
        let (status, bytes) = pty.quit();
        assert_eq!(status, Some(0));
        let log = sb.log();
        let line = log
            .lines()
            .find(|l| l.contains("terminal background"))
            .unwrap_or_else(|| panic!("no background line in the log:\n{log}"))
            .to_owned();
        (bytes, line)
    };
    let truecolor = ("COLORTERM", "truecolor");
    let (bytes, line) = run(DARK, &[truecolor]);
    let asked = find(&bytes, ASK_BACKGROUND).expect("background not asked");
    assert!(asked < find(&bytes, b"\x1b[?u").unwrap() && asked < find(&bytes, b"\x1b[c").unwrap());
    assert!(
        line.contains("background=\"dark\"")
            && line.contains("tones=\"terminal\"")
            && line.contains("the terminal answered"),
        "{line}"
    );
    // Without the kitty query too.
    let (bytes, line) = run(DARK, &[truecolor, ("GIC_KITTY_KEYBOARD", "0")]);
    assert!(find(&bytes, b"\x1b]11;?\x07\x1b[c").is_some() && find(&bytes, b"\x1b[?u").is_none());
    assert!(line.contains("background=\"dark\""), "{line}");
    // A terminal that does not read OSC 11 answers only the attributes.
    let (_, line) = run(LEGACY, &[truecolor]);
    assert!(
        line.contains("background=\"unknown\"")
            && line.contains("tones=\"basic\"")
            && line.contains("before the device attributes"),
        "{line}"
    );
    for (env, why) in [
        (&[][..], "COLORTERM"),
        (&[truecolor, ("STY", "1.pts-0.host")][..], "GNU screen"),
    ] {
        let (bytes, line) = run(DARK, env);
        assert!(find(&bytes, ASK_BACKGROUND).is_none(), "asked with {env:?}");
        assert!(
            line.contains("background=\"unknown\"") && line.contains(why),
            "{line}"
        );
    }
    sb.config("background = \"light\"\n");
    let (bytes, line) = run(DARK, &[truecolor]);
    assert!(
        find(&bytes, ASK_BACKGROUND).is_none(),
        "asked with a configured background"
    );
    // The config gives the kind only: no colours, so no tones.
    assert!(
        line.contains("background=\"light\"")
            && line.contains("tones=\"basic\"")
            && line.contains("config"),
        "{line}"
    );
}

/// NEX-61: a background answer that comes after the probe stopped
/// reading arrives as keys in crossterm 0.29. The `:` of `rgb:` opened
/// the bar, and later keys went into it. The guard drops the answer.
#[test]
fn a_late_background_answer_is_not_keys() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("late-background");
    let mut pty = Pty::spawn_with(&sb, &[("COLORTERM", "truecolor")]);
    pty.answer = None;
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    // Past the probe's 250 ms.
    pty.until(Duration::from_millis(400), |_| false);
    pty.master.write_all(DARK).unwrap();
    pty.master.write_all(b"j").unwrap();
    assert!(
        pty.until(Duration::from_secs(2), |s| selected(s)
            == Some(FIRST_ROW + 1)),
        "the answer became keys:\n{}",
        pty.screen.screen().contents()
    );
    pty.until(Duration::from_millis(300), |_| false);
    let screen = pty.screen.screen();
    assert_eq!(
        selected(screen),
        Some(FIRST_ROW + 1),
        "{}",
        screen.contents()
    );
    assert!(shows_the_list(screen), "{}", screen.contents());
    // NEX-284: the late answer sets the colours: the selection's tone.
    let cell = screen.cell(selected_row(screen).unwrap(), 1).cloned();
    assert!(
        cell.as_ref()
            .is_some_and(|c| !c.inverse() && matches!(c.bgcolor(), vt100::Color::Rgb(..))),
        "{cell:?}"
    );
    assert_eq!(pty.quit().0, Some(0));
    let log = sb.log();
    assert!(log.contains("no answer in time"), "{log}");
    assert!(
        log.lines().any(|l| l.contains("background=\"dark\"")
            && l.contains("tones=\"terminal\"")
            && l.contains("answered later")),
        "{log}"
    );
}

/// NEX-61: the probe's deadline came while the terminal was in the middle
/// of its background answer, or just after its first ESC: gic reads on
/// to its end. A debug build reads on for 3 s here, not 100 ms, so a slow
/// runner cannot miss the window.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "needs GIC_DEBUG_PROBE_EXTRA_MS")]
fn a_background_answer_cut_at_the_deadline_is_read_whole() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("cut-background");
    // Inside the colour, and after the answer's first ESC.
    for cut in [18, 1] {
        sb.clear_log();
        let mut pty = Pty::spawn_with(
            &sb,
            &[
                ("COLORTERM", "truecolor"),
                ("GIC_DEBUG_PROBE_EXTRA_MS", "3000"),
            ],
        );
        pty.answer = None;
        let end = Instant::now() + Duration::from_secs(5);
        let asked = loop {
            let left = end
                .checked_duration_since(Instant::now())
                .expect("no probe within 5 s");
            let chunk = pty.output.recv_timeout(left).unwrap();
            pty.screen.process(&chunk);
            pty.bytes.extend_from_slice(&chunk);
            if find(&pty.bytes, b"\x1b[c").is_some() {
                break Instant::now();
            }
        };
        let (first, rest) = DARK.split_at(cut);
        pty.master.write_all(first).unwrap();
        // Well after the 250 ms deadline, well inside the 3 s it reads on.
        std::thread::sleep(
            (asked + Duration::from_millis(700)).saturating_duration_since(Instant::now()),
        );
        pty.master.write_all(rest).unwrap();
        pty.master.write_all(b"j").unwrap();
        assert!(
            pty.until(Duration::from_secs(5), |s| shows_the_list(s)
                && selected(s) == Some(FIRST_ROW + 1)),
            "cut at {cut}: the answer became keys:\n{}",
            pty.screen.screen().contents()
        );
        // NEX-252: the answer's colour gives the selection its tone.
        let screen = pty.screen.screen();
        let cell = screen.cell(first_row(screen) + 1, 1).cloned();
        assert!(
            cell.as_ref()
                .is_some_and(|c| !c.inverse() && matches!(c.bgcolor(), vt100::Color::Rgb(..))),
            "cut at {cut}: {cell:?}"
        );
        assert_eq!(pty.quit().0, Some(0));
        let log = sb.log();
        let line = log
            .lines()
            .find(|l| l.contains("terminal background"))
            .unwrap_or_default();
        assert!(line.contains("background=\"dark\""), "cut at {cut}: {log}");
    }
}

/// NEX-61 review: a layer that answers the attributes at once and relays
/// the colour answer later (GNU screen over SSH, where `STY` is not set).
/// The `1` of the answer switched the section, its `:` opened the bar.
#[test]
fn a_background_answer_after_the_attributes_is_not_keys() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("relayed-background");
    let mut pty = Pty::spawn_with(&sb, &[("COLORTERM", "truecolor")]);
    pty.answer = Some(LEGACY);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(400), |_| false);
    pty.master
        .write_all(b"\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\")
        .unwrap();
    pty.master.write_all(b"j").unwrap();
    assert!(
        pty.until(Duration::from_secs(2), |s| selected(s)
            == Some(FIRST_ROW + 1)),
        "the answer became keys:\n{}",
        pty.screen.screen().contents()
    );
    pty.until(Duration::from_millis(300), |_| false);
    let screen = pty.screen.screen();
    assert_eq!(
        selected(screen),
        Some(FIRST_ROW + 1),
        "{}",
        screen.contents()
    );
    assert!(shows_the_list(screen), "{}", screen.contents());
    assert_eq!(pty.quit().0, Some(0));
    assert!(sb.log().contains("before the device attributes"));
}

/// NEX-284: when the window gains focus, gic asks the terminal for its
/// colours again (the OS may have switched between dark and light), and
/// draws with the answer. It sends no attributes query, so the harness
/// does not answer; the test does. The key after the answer stays a key.
/// A terminal that never said its colours is not asked again.
#[test]
fn a_focus_in_asks_the_colours_again() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("focus-colours");
    let asked = |bytes: &[u8]| {
        bytes
            .windows(ASK_BACKGROUND.len())
            .filter(|w| *w == ASK_BACKGROUND)
            .count()
    };
    let tone = |s: &vt100::Screen| {
        let row = selected_row(s)?;
        match s.cell(row, 1)?.bgcolor() {
            vt100::Color::Rgb(r, g, b) => Some(u32::from(r) + u32::from(g) + u32::from(b)),
            _ => None,
        }
    };
    let mut pty = Pty::spawn_with(&sb, &[("COLORTERM", "truecolor")]);
    pty.answer = Some(DARK);
    assert!(pty.until(Duration::from_secs(5), |s| shows_the_list(s)
        && tone(s).is_some_and(|t| t < 3 * 128)));
    pty.until(Duration::from_millis(300), |_| false);
    assert_eq!(asked(&pty.bytes), 1);
    pty.master.write_all(b"\x1b[I").unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while asked(&pty.bytes) < 2 {
        let left = end
            .checked_duration_since(Instant::now())
            .expect("not asked again within 5 s");
        let chunk = pty.output.recv_timeout(left).unwrap();
        pty.screen.process(&chunk);
        pty.bytes.extend_from_slice(&chunk);
    }
    // Catppuccin Latte, then a key.
    pty.master
        .write_all(b"\x1b]10;rgb:4c4c/4f4f/6969\x1b\\\x1b]11;rgb:efef/f1f1/f5f5\x07j")
        .unwrap();
    assert!(
        pty.until(Duration::from_secs(5), |s| selected(s)
            == Some(FIRST_ROW + 1)
            && tone(s).is_some_and(|t| t > 3 * 128)),
        "no light tone, or the answer became keys:\n{}",
        pty.screen.screen().contents()
    );
    assert!(shows_the_list(pty.screen.screen()));
    assert_eq!(pty.quit().0, Some(0));
    let log = sb.log();
    assert!(
        log.lines().any(|l| l.contains("background=\"light\"")
            && l.contains("tones=\"terminal\"")
            && l.contains("answered later")),
        "{log}"
    );

    // No colour answer at the start: no question on focus.
    sb.clear_log();
    let mut pty = Pty::spawn_with(&sb, &[("COLORTERM", "truecolor")]);
    pty.answer = Some(LEGACY);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(300), |_| false);
    pty.master.write_all(b"\x1b[Ij").unwrap();
    assert!(pty.until(Duration::from_secs(2), |s| selected(s)
        == Some(FIRST_ROW + 1)));
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    assert_eq!(asked(&bytes), 1);
}

/// Founder, 2026-11-05: `:theme auto` in a run whose config set the mode
/// asks the terminal then, once, and draws with its answer: the tones of
/// a light terminal. It writes `background = "auto"` and keeps the rest
/// of the file.
#[test]
fn theme_auto_asks_a_terminal_the_config_did_not() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("theme-auto");
    let config = sb.root.join("config/config.toml");
    std::fs::write(
        &config,
        "# mine\n[ui]\nstart = \"prs\"\nbackground = \"dark\"  # by hand\n",
    )
    .unwrap();
    let asked = |bytes: &[u8]| {
        bytes
            .windows(ASK_BACKGROUND.len())
            .filter(|w| *w == ASK_BACKGROUND)
            .count()
    };
    let tone = |s: &vt100::Screen| {
        let row = selected_row(s)?;
        match s.cell(row, 1)?.bgcolor() {
            vt100::Color::Rgb(r, g, b) => Some(u32::from(r) + u32::from(g) + u32::from(b)),
            _ => None,
        }
    };
    let mut pty = Pty::spawn_with(&sb, &[("COLORTERM", "truecolor")]);
    pty.answer = Some(LEGACY);
    // A set mode gives no colours: no tones yet.
    assert!(pty.until(Duration::from_secs(5), |s| shows_the_list(s)
        && tone(s).is_none()));
    pty.until(Duration::from_millis(300), |_| false);
    assert_eq!(asked(&pty.bytes), 0, "the config said dark");
    let row = selected(pty.screen.screen()).expect("a selected row");
    pty.master.write_all(b":theme auto\r").unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while asked(&pty.bytes) < 1 {
        let left = end
            .checked_duration_since(Instant::now())
            .expect("not asked within 5 s");
        let chunk = pty.output.recv_timeout(left).unwrap();
        pty.screen.process(&chunk);
        pty.bytes.extend_from_slice(&chunk);
    }
    // Catppuccin Latte, then a key.
    pty.master
        .write_all(b"\x1b]10;rgb:4c4c/4f4f/6969\x1b\\\x1b]11;rgb:efef/f1f1/f5f5\x07")
        .unwrap();
    assert!(
        pty.until(Duration::from_secs(5), |s| tone(s)
            .is_some_and(|t| t > 3 * 128)),
        "no light tone:\n{}",
        pty.screen.screen().contents()
    );
    // The answer did not become keys: the bar is closed, and keys work.
    pty.master.write_all(b"j").unwrap();
    assert!(
        pty.until(Duration::from_secs(5), |s| selected(s) == Some(row + 1)),
        "{:?}:\n{}",
        selected(pty.screen.screen()),
        pty.screen.screen().contents()
    );
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    assert_eq!(asked(&bytes), 1, "asked once");
    assert_eq!(
        std::fs::read_to_string(&config).unwrap(),
        "# mine\n[ui]\nstart = \"prs\"\nbackground = \"auto\"  # by hand\n"
    );
}

/// NEX-213: tmux answers the device attributes itself and never passes
/// the colour query on, so no late colour answer can come. Esc is not
/// held there; it was held 100 ms for the first 10 s (tmux 3.2 and 3.3a
/// do not answer the colour query at all).
#[test]
#[cfg_attr(debug_assertions, ignore = "timing needs a release build")]
fn esc_is_not_held_in_tmux() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("tmux-esc");
    let mut pty = Pty::spawn_with(
        &sb,
        &[
            ("COLORTERM", "truecolor"),
            ("TMUX", "/tmp/tmux-501/default,1,0"),
        ],
    );
    pty.answer = Some(LEGACY);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(400), |_| false);
    let mut times = Vec::new();
    // Well inside the guard's first 10 s.
    for _ in 0..5 {
        pty.master.write_all(b"\r").unwrap();
        assert!(
            pty.until(Duration::from_secs(2), |s| !shows_the_list(s)),
            "Enter opened no PR:\n{}",
            pty.screen.screen().contents()
        );
        pty.until(Duration::from_millis(20), |_| false);
        let start = Instant::now();
        pty.master.write_all(b"\x1b").unwrap();
        assert!(
            pty.until(Duration::from_secs(2), shows_the_list),
            "Esc did not go back:\n{}",
            pty.screen.screen().contents()
        );
        times.push(start.elapsed());
    }
    assert_eq!(pty.quit().0, Some(0));
    times.sort();
    eprintln!("Esc in tmux: {times:?}");
    assert!(times[2] < KEY_BUDGET, "median {:?}", times[2]);
}

/// NEX-97: gic asks for mouse buttons and the wheel, never motion. The
/// wheel moves the selection as the arrow keys do; a click does nothing.
/// Quitting turns the mouse off before it leaves the alternate screen, and
/// `[ui] mouse = false` never turns it on.
#[test]
fn the_wheel_moves_the_list_and_the_switch_turns_it_off() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("mouse");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    // Let the start settle: the session's first updates, the probe.
    pty.until(Duration::from_millis(500), |_| false);
    assert_eq!(selected(pty.screen.screen()), Some(FIRST_ROW));
    // SGR wheel down (65) and up (64) at column 10, row 5.
    let wheel = |pty: &mut Pty, bytes: &[u8], want: u16| {
        pty.master.write_all(bytes).unwrap();
        let moved = pty.until(Duration::from_secs(2), |s| selected(s) == Some(want));
        assert!(
            moved,
            "{:?}: the selection is on {:?}",
            String::from_utf8_lossy(bytes),
            selected(pty.screen.screen())
        );
    };
    wheel(&mut pty, b"\x1b[<65;10;5M", FIRST_ROW + 1);
    wheel(&mut pty, b"\x1b[<64;10;5M", FIRST_ROW);
    // A left click (press and release) on another row, then the wheel: the
    // selection moves one row from the top, not from the click.
    wheel(
        &mut pty,
        b"\x1b[<0;10;9M\x1b[<0;10;9m\x1b[<65;10;5M",
        FIRST_ROW + 1,
    );
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    let started = find(&bytes, MOUSE_START).expect("the mouse not asked for");
    let stopped = find(&bytes, MOUSE_STOP).expect("the mouse not turned off");
    assert!(find(&bytes, b"\x1b[?1049h").unwrap() < started);
    assert!(started < stopped && stopped < find(&bytes, b"\x1b[?1049l").unwrap());
    // Motion (1002, 1003) floods the app; the urxvt form (1015) is not
    // needed with SGR.
    for mode in [&b"\x1b[?1002h"[..], b"\x1b[?1003h", b"\x1b[?1015h"] {
        assert!(
            find(&bytes, mode).is_none(),
            "{:?}",
            String::from_utf8_lossy(mode)
        );
    }

    sb.config("mouse = false\n");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    assert!(
        find(&bytes, b"\x1b[?1000h").is_none(),
        "the mouse asked for"
    );
    assert!(find(&bytes, MOUSE_STOP).is_none());
}

/// NEX-85: with `[ui] cursor = "selection"` the terminal's cursor sits on
/// the selected row and follows it, for screen readers and magnifiers. By
/// default it stays hidden.
#[test]
fn the_cursor_follows_the_selection_when_asked() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("cursor");
    // The row the cursor is on, when it shows on a selected cell.
    let on_selection = |s: &vt100::Screen| {
        let (r, c) = s.cursor_position();
        let selected = s.cell(r, c).is_some_and(|cell| cell.inverse());
        (!s.hide_cursor() && selected).then_some(r)
    };
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(500), |_| false);
    assert!(pty.screen.screen().hide_cursor(), "hidden by default");
    assert_eq!(pty.quit().0, Some(0));

    sb.config("cursor = \"selection\"\n");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(500), |_| false);
    let at = pty.screen.screen().cursor_position();
    let screen = pty.screen.screen();
    assert_eq!(
        (on_selection(screen), selected(screen)),
        (selected_row(screen), Some(FIRST_ROW)),
        "cursor at {at:?}"
    );
    pty.master.write_all(b"j").unwrap();
    let moved = pty.until(Duration::from_secs(2), |s| {
        on_selection(s) == selected_row(s) && selected(s) == Some(FIRST_ROW + 1)
    });
    assert!(
        moved,
        "cursor at {:?}",
        pty.screen.screen().cursor_position()
    );
    assert_eq!(pty.quit().0, Some(0));
}

/// NEX-84: over SSH, `y` Enter (the copy menu's first row, NEX-158) and
/// `Y` send the selected PR's URL and ref to the terminal's clipboard
/// (OSC 52). Snapshots cannot show these bytes.
/// The empty PATH and `SSH_TTY` keep every clipboard tool out, so the test
/// never touches this machine's clipboard.
#[test]
fn y_and_y_send_the_url_and_ref_to_the_terminal_clipboard() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("copy");
    let mut pty = Pty::spawn_with(&sb, &[("SSH_TTY", "/dev/pts/9")]);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.until(Duration::from_millis(500), |_| false);
    let (repo, number) = selected_ref(pty.screen.screen());
    for (key, text) in [
        (
            &b"y\r"[..],
            format!("https://github.com/{repo}/pull/{number}"),
        ),
        (&b"Y"[..], format!("{repo}#{number}")),
    ] {
        let start = pty.bytes.len();
        pty.master.write_all(key).unwrap();
        // The status line shows the sandbox's missing token over other
        // notices; the bytes are what this test is for.
        let osc = gic_core::clip::osc52(&text);
        let end = Instant::now() + Duration::from_secs(5);
        while find(&pty.bytes[start..], osc.as_bytes()).is_none() && Instant::now() < end {
            pty.until(Duration::from_millis(100), |_| false);
        }
        assert!(
            find(&pty.bytes[start..], osc.as_bytes()).is_some(),
            "{text}: no OSC 52 sequence"
        );
    }
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    // Write only: gic never asks the terminal for its clipboard.
    assert!(find(&bytes, b"\x1b]52;c;?").is_none());
}

/// NEX-254: at 200x50 the selected PR's preview shows beside the list,
/// and the session answers its cache read: "Reading" goes away. `p`
/// hides it.
#[test]
fn the_preview_reads_the_cache_beside_the_list() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("preview");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let read = pty.until(Duration::from_secs(5), |s| {
        let text = s.contents();
        text.contains("── DESCRIPTION") && !text.contains("Reading the description")
    });
    assert!(read, "{}", pty.screen.screen().contents());
    pty.master.write_all(b"p").unwrap();
    let hidden = pty.until(Duration::from_secs(2), |s| {
        !s.contents().contains("── DESCRIPTION")
    });
    assert!(hidden, "{}", pty.screen.screen().contents());
    assert_eq!(pty.quit().0, Some(0));
}

/// NEX-84: each row's number is a link to its PR (OSC 8), with the URL
/// gic builds. Snapshots cannot show these bytes.
#[test]
fn refs_are_links_in_the_terminal() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("links");
    let mut pty = Pty::spawn(&sb);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    let (repo, number) = selected_ref(pty.screen.screen());
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    let link =
        format!("\x1b]8;;https://github.com/{repo}/pull/{number}\x1b\\#{number}\x1b]8;;\x1b\\");
    assert!(
        find(&bytes, link.as_bytes()).is_some(),
        "no link for #{number}"
    );
}

/// NEX-93: a run logs its startup phases, each slow frame with its view
/// and size, and its frame and key times at exit; `gic doctor` shows them.
/// Debug builds take the budget from `GIC_DEBUG_FRAME_BUDGET_MS`: 0 makes
/// every frame slow.
#[test]
#[cfg_attr(not(debug_assertions), ignore = "slow-frame probe needs a debug build")]
fn a_run_logs_its_phases_and_slow_frames() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("timing");
    let mut pty = Pty::spawn_with(&sb, &[("GIC_DEBUG_FRAME_BUDGET_MS", "0")]);
    assert!(pty.until(Duration::from_secs(5), shows_the_list));
    pty.master.write_all(b"j").unwrap();
    pty.until(Duration::from_millis(300), |_| false);
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));

    let log: String = std::fs::read_dir(sb.root.join("state/logs"))
        .unwrap()
        .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
        .collect();
    let ms = |phase: &str| -> u64 {
        let line = format!("phase=\"{phase}\" ms=");
        let at = log
            .find(&line)
            .unwrap_or_else(|| panic!("no {line} in the log:\n{log}"));
        let rest = &log[at + line.len()..];
        rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap()]
            .parse()
            .unwrap()
    };
    for phase in ["config", "cache_open"] {
        ms(phase);
    }
    // NEX-111: the first frame waits for the cached rows, up to 50 ms.
    let (rows, frame) = (ms("first_rows"), ms("first_frame"));
    assert!(
        rows <= frame || frame >= 50,
        "rows at {rows} ms, first frame at {frame} ms"
    );
    assert!(
        log.contains("slow frame") && log.contains("view=\"PR list\"") && log.contains("cols=200"),
        "{log}"
    );
    // NEX-116: the line says whether drawing or writing was slow, and how
    // many bytes the terminal had to take.
    let slow = log.lines().find(|l| l.contains("slow frame")).unwrap();
    for field in ["render_ms=", "write_ms=", "bytes="] {
        assert!(slow.contains(field), "no {field} in: {slow}");
    }
    assert!(!slow.contains("bytes=0 "), "{slow}");
    // A key's time is its handling, the session updates before the next
    // frame, the wait for that frame, and the frame. The steps on the UI
    // loop are timed too, and a slow key says which frame it waited for.
    for line in [
        "step=\"key\" view=\"PR list\"",
        "step=\"Section\"",
        "slow key to frame",
        "steps_ms=",
    ] {
        assert!(log.contains(line), "no {line} in the log:\n{log}");
    }
    assert!(
        log.contains("frames this run") && log.contains("keys to frame this run"),
        "{log}"
    );

    let out = Command::new(env!("CARGO_BIN_EXE_gic"))
        .args(["doctor", "--json"])
        .env_clear()
        .envs(sb.env())
        .output()
        .unwrap();
    let doctor: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let run = &doctor["last_run"];
    assert!(run["phases"]["first_frame"].is_u64(), "{run}");
    let frames = &run["frames"];
    assert!(frames["count"].as_u64() > Some(0), "{run}");
    assert_eq!(
        frames["over_budget"], frames["count"],
        "a 0 ms budget: {run}"
    );
    assert!(run["keys"]["count"].as_u64() >= Some(1), "{run}");
}

/// NEX-78: `TERM=dumb` or no `TERM` cannot draw the TUI: exit 2 with a
/// clear message, before touching the terminal.
#[test]
fn a_dumb_terminal_gets_a_clear_error() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("dumb");
    for term in ["dumb", ""] {
        let mut pty = Pty::spawn_with(&sb, &[("TERM", term)]);
        let end = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = pty.child.try_wait().unwrap() {
                break status.code();
            }
            assert!(Instant::now() < end, "gic did not exit with TERM={term:?}");
            std::thread::sleep(Duration::from_millis(5));
        };
        while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(200)) {
            pty.bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&pty.bytes);
        assert_eq!(status, Some(2), "{text}");
        assert!(text.contains("cannot show the TUI"), "{text}");
        assert!(text.contains("gic pr list"), "{text}");
        assert!(find(&pty.bytes, b"\x1b[?1049h").is_none(), "{text}");
    }
}

/// NEX-82: an agent in a pty gets no TUI (it would wait for ever) and
/// JSON by default; a person in the same pty gets the human text.
#[test]
fn an_agent_in_a_terminal_gets_json_and_no_tui() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("agent-pty");
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let mut pty = Pty::spawn_args(&sb, args, env);
        let end = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = pty.child.try_wait().unwrap() {
                break status.code();
            }
            assert!(Instant::now() < end, "gic {args:?} did not exit");
            std::thread::sleep(Duration::from_millis(5));
        };
        while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(200)) {
            pty.bytes.extend_from_slice(&chunk);
        }
        (status, std::mem::take(&mut pty.bytes))
    };
    let (status, bytes) = run(&[], &[("CLAUDE_CODE_CHILD_SESSION", "1")]);
    let text = String::from_utf8_lossy(&bytes);
    assert_eq!(status, Some(2), "{text}");
    assert!(text.trim_start().starts_with("{\"error\""), "{text}");
    assert!(text.contains("an agent runs gic with a command"), "{text}");
    assert!(find(&bytes, b"\x1b[?1049h").is_none(), "no TUI: {text}");

    let (_, bytes) = run(&["doctor"], &[("CLAUDE_CODE_CHILD_SESSION", "1")]);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.trim_start().starts_with('{'), "JSON: {text}");
    let (_, bytes) = run(&["doctor"], &[]);
    let text = String::from_utf8_lossy(&bytes);
    assert!(text.trim_start().starts_with("gic "), "human: {text}");

    // Claude Code's editor extensions set this in the editor's terminal,
    // where a person types: the TUI opens.
    let mut pty = Pty::spawn_with(&sb, &[("CLAUDECODE", "1")]);
    assert!(pty.until(Duration::from_secs(10), shows_the_list));
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));
}

/// #822: `gic next` for a person says in one line when the snooze file
/// cannot be read, with no path, and marks no PR snoozed.
#[test]
fn next_says_on_the_terminal_when_the_snooze_file_cannot_be_read() {
    let _one_at_a_time = serial();
    let sb = Sandbox::bare("next-snooze-unread");
    fixture::write(&sb.root.join("cache"), &sb.root.join("state"), 2);
    let file = gic_core::next::snooze::file(&sb.root.join("state"), &fixture::owner().account);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "{\"pr:gh:1000:10000\": \"x\"}}").unwrap();
    let mut pty = Pty::spawn_args(&sb, &["next"], &[]);
    let end = Instant::now() + Duration::from_secs(10);
    let status = loop {
        if let Some(status) = pty.child.try_wait().unwrap() {
            break status.code();
        }
        assert!(Instant::now() < end, "gic next did not exit");
        std::thread::sleep(Duration::from_millis(5));
    };
    while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(200)) {
        pty.bytes.extend_from_slice(&chunk);
    }
    let text = String::from_utf8_lossy(&pty.bytes).into_owned();
    assert_eq!(status, Some(0), "{text}");
    let said: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|l| l.contains("snooze file"))
        .collect();
    assert_eq!(
        said,
        ["cannot read the snooze file: trailing characters at line 1 column 26"],
        "{text}"
    );
    assert!(text.contains("wait on you"), "{text}");
    assert!(!text.contains("(snoozed)"), "{text}");
}

/// NEX-245: an unknown config key shows where a person looks: one line
/// on a terminal's stderr for a command, and the header in the TUI. An
/// agent gets no such line: its stderr holds only the JSON error.
#[test]
fn an_unknown_config_key_is_told_on_the_terminal() {
    let _one_at_a_time = serial();
    let sb = Sandbox::new("config-typo");
    sb.config("icon = \"ascii\"\n");
    let said = "config: unknown key `ui.icon` is ignored; see `gic doctor`";
    let run = |env: &[(&str, &str)]| {
        let mut pty = Pty::spawn_args(&sb, &["schema", "next"], env);
        let end = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = pty.child.try_wait().unwrap() {
                break status.code();
            }
            assert!(Instant::now() < end, "gic schema did not exit");
            std::thread::sleep(Duration::from_millis(5));
        };
        while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(200)) {
            pty.bytes.extend_from_slice(&chunk);
        }
        assert_eq!(status, Some(0));
        String::from_utf8_lossy(&pty.bytes).into_owned()
    };
    let text = run(&[]);
    assert!(text.starts_with(&format!("warning: {said}")), "{text}");
    let text = run(&[("CLAUDE_CODE_CHILD_SESSION", "1")]);
    assert!(!text.contains("unknown key"), "{text}");

    let mut pty = Pty::spawn(&sb);
    assert!(
        pty.until(Duration::from_secs(10), |s| row(s, 0).contains(said)
            || row(s, 1).contains(said)),
        "{}",
        pty.screen.screen().contents()
    );
    let (status, _) = pty.quit();
    assert_eq!(status, Some(0));

    // Custom sections replace the defaults: said at the first start only.
    sb.config(
        "[[sections]]\ntitle = \"Team\"\nquery = \"is:pr is:open team-review-requested:o/t\"\n",
    );
    let note = "config: your [[sections]] replace the 4 default sections";
    let mut pty = Pty::spawn(&sb);
    assert!(
        pty.until(Duration::from_secs(10), |s| row(s, 0).contains(note)
            || row(s, 1).contains(note)),
        "{}",
        pty.screen.screen().contents()
    );
    pty.quit();
    let text = run(&[]);
    assert!(!text.contains(note), "said once: {text}");
}

/// Every frame the app draws starts and ends with the DEC 2026 markers.
fn assert_frames_are_synced(bytes: &[u8]) {
    let mut rest = bytes;
    let mut frames = 0;
    while let Some(start) = find(rest, b"\x1b[?2026h") {
        let end = find(&rest[start..], b"\x1b[?2026l").expect("a frame never ends");
        let inner = &rest[start + 8..start + end];
        assert!(find(inner, b"\x1b[?2026h").is_none(), "frames nest");
        rest = &rest[start + end + 8..];
        frames += 1;
    }
    assert!(frames > 0, "no synchronized frame");
}

/// The same app inside tmux: it starts, draws the list and quits cleanly.
/// tmux answers the keyboard probe differently from a plain terminal.
#[test]
fn runs_inside_tmux() {
    let _one_at_a_time = serial();
    let Some(tmux) = which("tmux") else {
        assert!(
            std::env::var_os("GIC_REQUIRE_TMUX").is_none(),
            "GIC_REQUIRE_TMUX is set but tmux is not installed"
        );
        eprintln!("tmux not installed; skipped");
        return;
    };
    let sb = Sandbox::new("tmux");
    let socket = format!("gic-test-{}", std::process::id());
    let tmux_cmd = |args: &[&str]| {
        Command::new(&tmux)
            .args(["-f", "/dev/null", "-L", &socket])
            .args(args)
            .env_clear()
            .envs(sb.env())
            .output()
            .unwrap()
    };
    let size = (COLS.to_string(), ROWS.to_string());
    // tmux runs the command through sh; the path may hold spaces.
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', r"'\''"));
    // The pane's shell records the exit status: tmux 3.4 does not always
    // report `pane_dead_status`.
    let status_file = sb.root.join("tmux-status");
    let command = format!(
        "{}; echo $? > {}",
        quote(Path::new(env!("CARGO_BIN_EXE_gic"))),
        quote(&status_file)
    );
    let out = tmux_cmd(&["new-session", "-d", "-x", &size.0, "-y", &size.1, &command]);
    assert!(out.status.success(), "{out:?}");
    let capture =
        || String::from_utf8_lossy(&tmux_cmd(&["capture-pane", "-p"]).stdout).into_owned();
    let end = Instant::now() + Duration::from_secs(10);
    while !capture().contains(LOADED) {
        if Instant::now() > end {
            let screen = capture();
            tmux_cmd(&["kill-server"]);
            panic!("no list inside tmux within 10 s:\n{screen}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    // tmux passes the wheel only to a pane that asked for mouse events,
    // even with `mouse on` (NEX-97).
    let flags = tmux_cmd(&[
        "display-message",
        "-p",
        "#{mouse_standard_flag}#{mouse_sgr_flag}#{mouse_all_flag}",
    ]);
    let flags = String::from_utf8_lossy(&flags.stdout).trim().to_owned();
    if flags != "110" {
        tmux_cmd(&["kill-server"]);
        panic!("tmux mouse flags (standard, sgr, all): {flags}");
    }
    tmux_cmd(&["send-keys", "q"]);
    let end = Instant::now() + Duration::from_secs(5);
    let status = loop {
        match std::fs::read_to_string(&status_file) {
            Ok(text) if text.ends_with('\n') => break text.trim().to_owned(),
            _ if Instant::now() > end => break "none within 5 s".into(),
            _ => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    tmux_cmd(&["kill-server"]);
    assert_eq!(status, "0", "gic should quit with status 0 inside tmux");
}

fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|p| is_executable(p))
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// A fake `api.github.com` that answers every request with `tag` as the
/// latest release, and counts the requests.
fn release_server(tag: &str) -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let body = format!(
        "{{\"tag_name\":\"{tag}\",\"draft\":false,\"prerelease\":false,\"html_url\":\
         \"https://github.com/git-console/git-console/releases/tag/{tag}\"}}"
    );
    let count = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let get = format!(
                "GET /repositories/{}/releases/latest",
                gic_core::update::RELEASES_REPO_ID
            );
            if find(&request, get.as_bytes()).is_some() {
                count.fetch_add(1, Ordering::SeqCst);
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    (url, asked)
}

/// NEX-191: a newer release shows in the header and, after quit, on the
/// shell's terminal. A start within a day asks nothing, nor does a start
/// with `GIC_NO_UPDATE_NOTIFIER`.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_RELEASES_URL"
)]
fn a_new_release_is_told_once_a_day() {
    use std::sync::atomic::Ordering;
    let _serial = serial();
    let sb = Sandbox::new("update");
    let (url, asked) = release_server("v9.9.9");
    let env = [
        ("GIC_DEBUG_RELEASES_URL", url.as_str()),
        ("GIC_NO_UPDATE_NOTIFIER", ""),
    ];
    let told = concat!(
        "gic 9.9.9 is out (you have ",
        env!("CARGO_PKG_VERSION"),
        "). Get it from https://github.com/git-console/git-console/releases/tag/v9.9.9"
    );

    let mut pty = Pty::spawn_with(&sb, &env);
    assert!(
        pty.until(Duration::from_secs(10), |s| row(s, 0)
            .contains("gic 9.9.9 is out")),
        "{}",
        pty.screen.screen().contents()
    );
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    let left = find(&bytes, b"\x1b[?1049l").expect("left the alternate screen");
    assert!(
        find(&bytes[left..], told.as_bytes()).is_some(),
        "{}",
        String::from_utf8_lossy(&bytes[left..])
    );
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    // Within a day: no request, no notice.
    let mut pty = Pty::spawn_with(&sb, &env);
    assert!(pty.until(Duration::from_secs(10), shows_the_list));
    std::thread::sleep(Duration::from_millis(500));
    let (_, bytes) = pty.quit();
    assert!(find(&bytes, b"9.9.9 is out").is_none());
    assert_eq!(asked.load(Ordering::SeqCst), 1);

    // Turned off: no request even when a check is due.
    std::fs::remove_file(sb.root.join("state/update-check.json")).unwrap();
    let mut pty = Pty::spawn_with(&sb, &[env[0]]);
    assert!(pty.until(Duration::from_secs(10), shows_the_list));
    std::thread::sleep(Duration::from_millis(500));
    let (_, bytes) = pty.quit();
    assert!(find(&bytes, b"9.9.9 is out").is_none());
    assert_eq!(asked.load(Ordering::SeqCst), 1);
}

/// NEX-191 review: Homebrew starts gic through a link in `bin` to its
/// copy in the Cellar, and macOS gives the link's path. The notice still
/// says `brew upgrade git-console`.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_RELEASES_URL"
)]
fn a_homebrew_install_is_told_to_brew_upgrade() {
    let _serial = serial();
    let sb = Sandbox::new("update-brew");
    let cellar = sb.root.join("homebrew/Cellar/git-console/0.0.0/bin");
    std::fs::create_dir_all(&cellar).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_gic"), cellar.join("gic")).unwrap();
    std::fs::create_dir_all(sb.root.join("homebrew/bin")).unwrap();
    let link = sb.root.join("homebrew/bin/gic");
    std::os::unix::fs::symlink("../Cellar/git-console/0.0.0/bin/gic", &link).unwrap();
    let (url, _) = release_server("v9.9.9");
    let env = [
        ("GIC_DEBUG_RELEASES_URL", url.as_str()),
        ("GIC_NO_UPDATE_NOTIFIER", ""),
    ];
    let mut pty = Pty::spawn_program(&link, &sb, &[], &env);
    // A fresh copy is scanned on its first start on macOS (about 1 s).
    assert!(
        pty.until(Duration::from_secs(20), |s| row(s, 0)
            .contains("gic 9.9.9 is out: brew upgrade git-console")),
        "{}",
        pty.screen.screen().contents()
    );
    let (_, bytes) = pty.quit();
    assert!(find(&bytes, b"Update: brew upgrade git-console").is_some());
}

/// NEX-432: the shell installer put gic in its default folder
/// (`~/.cargo/bin`) and wrote its receipt to `~/.config/git-console`. The notice
/// gives the installer's command, which installs there again.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_RELEASES_URL"
)]
fn a_shell_installer_install_is_told_its_command() {
    let _serial = serial();
    let sb = Sandbox::new("update-installer");
    let prefix = sb.root.join(".cargo");
    let exe = prefix.join("bin/gic");
    std::fs::create_dir_all(prefix.join("bin")).unwrap();
    std::fs::copy(env!("CARGO_BIN_EXE_gic"), &exe).unwrap();
    // As dist 0.33's `git-console-installer.sh` writes it (HOME is the sandbox).
    // One slug, so that `rename.py --repo` changes it.
    let (owner, name) = "git-console/git-console".split_once('/').unwrap();
    let receipt = format!(
        "{{\"binaries\":[\"gic\"],\"binary_aliases\":{{}},\"cdylibs\":[],\"cstaticlibs\":[],\
         \"install_layout\":\"cargo-home\",\"install_prefix\":\"{}\",\"modify_path\":true,\
         \"provider\":{{\"source\":\"cargo-dist\",\"version\":\"0.33.0\"}},\
         \"source\":{{\"app_name\":\"git-console\",\"name\":\"{name}\",\"owner\":\"{owner}\",\
         \"release_type\":\"github\"}},\"version\":\"{}\"}}",
        prefix.display(),
        env!("CARGO_PKG_VERSION")
    );
    std::fs::create_dir_all(sb.root.join(".config/git-console")).unwrap();
    std::fs::write(
        sb.root.join(".config/git-console/git-console-receipt.json"),
        receipt,
    )
    .unwrap();
    let (url, _) = release_server("v9.9.9");
    let env = [
        ("GIC_DEBUG_RELEASES_URL", url.as_str()),
        ("GIC_NO_UPDATE_NOTIFIER", ""),
    ];
    let mut pty = Pty::spawn_program(&exe, &sb, &[], &env);
    // A fresh copy is scanned on its first start on macOS (about 1 s).
    assert!(
        pty.until(Duration::from_secs(20), |s| row(s, 0)
            .contains("gic 9.9.9 is out; quit to see the update command")),
        "{}",
        pty.screen.screen().contents()
    );
    let (_, bytes) = pty.quit();
    // The pty turns the line end into CR LF.
    let command = "Update with the installer:\r\ncurl --proto '=https' --tlsv1.2 -LsSf \
                   https://github.com/git-console/git-console/releases/download/v9.9.9/git-console-installer.sh | sh";
    assert!(
        find(&bytes, command.as_bytes()).is_some(),
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}

type Count = std::sync::Arc<std::sync::atomic::AtomicUsize>;

/// A fake GitHub on a loopback port for a debug build
/// (`GIC_DEBUG_GITHUB_URL`, NEX-174), as `FakeGitHub` in `cli.rs`. It
/// answers the viewer. `answer` gets each other request's first line and
/// body, and gives the JSON; `None` is a 404. Counts all requests.
fn fake_github(
    answer: impl Fn(&str, &str) -> Option<String> + Send + Sync + 'static,
) -> (String, Count) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://127.0.0.1:{}/graphql",
        listener.local_addr().unwrap().port()
    );
    let all = std::sync::Arc::new(AtomicUsize::new(0));
    let every = all.clone();
    let answer = std::sync::Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let answer = answer.clone();
            every.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 8192];
                let (line, body) = loop {
                    if let Some(end) = find(&buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
                        let length: usize = head
                            .to_ascii_lowercase()
                            .lines()
                            .find_map(|l| l.strip_prefix("content-length:"))
                            .and_then(|v| v.trim().parse().ok())
                            .unwrap_or(0);
                        if buf.len() >= end + 4 + length {
                            let body = String::from_utf8_lossy(&buf[end + 4..end + 4 + length]);
                            let line = head.lines().next().unwrap_or_default().to_owned();
                            break (line, body.into_owned());
                        }
                    }
                    match stream.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                };
                let (status, scopes, answer) = if body.contains("viewer { login databaseId }") {
                    (
                        200,
                        "x-oauth-scopes: repo, read:org\r\n",
                        format!(
                            "{{\"data\":{{\"viewer\":{{\"login\":\"{}\",\"databaseId\":4242}}}}}}",
                            fixture::LOGIN
                        ),
                    )
                } else if let Some(answer) = answer(&line, &body) {
                    (200, "", answer)
                } else {
                    (404, "", "{\"message\":\"Not Found\"}".to_owned())
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n{scopes}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            });
        }
    });
    (url, all)
}

/// The compare's first query with the head `gone` answered `null`, as
/// GitHub answers for a commit it collected (doc 34). Everything else is
/// 404, so the session's syncs fail and store nothing. Counts the
/// compare queries, and all requests.
fn gone_head_github(gone: &str) -> (String, Count, Count) {
    let asked = Count::default();
    let (count, gone) = (asked.clone(), gone.to_owned());
    let (url, all) = fake_github(move |_, body| {
        (body.contains("object(oid: $a)") && body.contains(&gone)).then(|| {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            format!(
                "{{\"data\":{{\"node\":{{\"__typename\":\"PullRequest\",\"baseRefOid\":\"{}\",\"repository\":{{\"id\":\"R_1\",\"a\":null,\"b\":{{\"tree\":{{\"oid\":\"{}\"}}}}}}}}}}}}",
                "f".repeat(40),
                "e".repeat(40)
            )
        })
    });
    (url, asked, all)
}

/// NEX-314: `i` on a force push in activity, against a fake GitHub that
/// no longer has the push's old head. The PR comes from the cache, the
/// compare asks GitHub once, the view says the old head is gone with
/// no "try again", and the cache holds no compare after it. (The REST
/// 404 and 422 for a gone head are in the github crate's tests.)
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_GITHUB_URL"
)]
fn i_on_a_force_push_says_when_the_old_head_is_gone() {
    use std::sync::atomic::Ordering;
    let _one_at_a_time = serial();
    let sb = Sandbox::bare("old-head-gone");
    let (cache_dir, state_dir) = (sb.root.join("cache"), sb.root.join("state"));
    let (before, after) = fixture::write_force_push(&cache_dir, &state_dir);
    let (url, asked, all) = gone_head_github(&before);
    let mut pty = Pty::spawn_with(
        &sb,
        &[
            // Not a token: the fake never checks it.
            ("GH_TOKEN", "gic-test-not-a-token"),
            ("GIC_DEBUG_GITHUB_URL", &url),
        ],
    );
    let text = |pty: &Pty| pty.screen.screen().contents();
    let listed = pty.until(Duration::from_secs(5), |s| {
        s.contents().contains("Refactor the session token")
    });
    assert!(listed, "{}", text(&pty));
    // Connected: the session reads with the provider only after the
    // viewer's answer, so a second request means it holds one.
    let end = Instant::now() + Duration::from_secs(10);
    while all.load(Ordering::SeqCst) < 2 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(all.load(Ordering::SeqCst) >= 2, "gic never connected");
    pty.master.write_all(b"A").unwrap();
    let shown = pty.until(Duration::from_secs(5), |s| {
        let t = s.contents();
        t.contains("force-push") && t.contains("#10001")
    });
    assert!(shown, "{}", text(&pty));
    pty.master.write_all(b"i").unwrap();
    let said = pty.until(Duration::from_secs(10), |s| {
        s.contents()
            .contains("the old head is gone from GitHub (collected after a force push)")
    });
    let log = || {
        std::fs::read_dir(state_dir.join("logs"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
            .collect::<String>()
    };
    assert!(said, "{}\n{}", text(&pty), log());
    assert!(!text(&pty).contains("r tries again"), "{}", text(&pty));
    assert_eq!(asked.load(Ordering::SeqCst), 1, "one compare query");
    // `q` goes back above the list (NEX-278): from the compare, then the
    // feed, then it quits.
    pty.master.write_all(b"q").unwrap();
    assert!(pty.until(Duration::from_secs(5), |s| {
        !s.contents().contains("the old head is gone")
    }));
    pty.master.write_all(b"q").unwrap();
    assert!(pty.until(Duration::from_secs(5), |s| {
        !s.contents().contains("force-push")
    }));
    assert_eq!(pty.quit().0, Some(0));
    let cache = gic_core::cache::Cache::open(&cache_dir, &fixture::owner()).unwrap();
    let id = gic_proto::PrId {
        host: gic_proto::Host::github_com(),
        repo_db_id: 1_001,
        number: 10_001,
    };
    let stored = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(cache.version_compare(id, before, after))
        .unwrap();
    assert_eq!(stored, None, "the cache holds no compare");
}

/// The first read of a repo runs on a worker of the TUI's runtime, and
/// its futures go deep. In a debug build it needs more than 2 MiB, the
/// stack a thread has by default: `cargo run` with one repo in the
/// config ended with "overflowed its stack" (2027-01-02). The commands
/// run it on the main thread, which has 8 MiB.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_GITHUB_URL"
)]
fn the_first_read_of_a_repo_fits_in_a_workers_stack() {
    use std::sync::atomic::Ordering;
    let _one_at_a_time = serial();
    let sb = Sandbox::bare("worker-stack");
    std::fs::write(
        sb.root.join("config/config.toml"),
        "[changes]\nrepos = [\"octo/app\"]\n",
    )
    .unwrap();
    // `2027-01-02 11:46 UTC`, as GitHub writes it.
    let at = gic_core::time::utc_minute(gic_core::time::now_ms())
        .replace(" UTC", ":00Z")
        .replace(' ', "T");
    let landings = Count::default();
    let read = landings.clone();
    let (url, _) = fake_github(move |line, body| {
        if line.starts_with("GET /repos/octo/app ") {
            Some(REPO_ANSWER.to_owned())
        } else if line.contains("/activity?") {
            // A push to main, so that the read asks what landed.
            let (from, to) = ("b".repeat(40), "a".repeat(40));
            Some(format!(
                r#"[{{"id":1,"before":"{from}","after":"{to}","ref":"refs/heads/main","timestamp":"{at}","activity_type":"push","actor":{{"login":"anna","id":9}}}}]"#
            ))
        } else if body.contains("search(query: $q") {
            Some(NOTHING_FOUND.to_owned())
        } else {
            // What landed: the deepest request of the read. A 404 ends it.
            let history = body.contains("history(");
            read.fetch_add(usize::from(history), Ordering::SeqCst);
            None
        }
    });
    let mut pty = Pty::spawn_with(
        &sb,
        &[
            // Not a token: the fake never checks it.
            ("GH_TOKEN", "gic-test-not-a-token"),
            ("GIC_DEBUG_GITHUB_URL", &url),
        ],
    );
    let secs = Duration::from_secs(10);
    assert!(pty.until(secs, |s| s.contents().contains("L landed")));
    // Landed on screen starts the first read at once.
    pty.master.write_all(b"L").unwrap();
    pty.until(secs, |_| landings.load(Ordering::SeqCst) > 0);
    assert!(
        landings.load(Ordering::SeqCst) > 0,
        "no read of what landed:\n{}",
        pty.screen.screen().contents()
    );
    pty.master.write_all(b"q").unwrap();
    assert!(pty.until(secs, |s| s.contents().contains("Nothing waits on you")));
    assert_eq!(pty.quit().0, Some(0));
}

const REPO_ANSWER: &str = r#"{"id":7001,"node_id":"R_7001","full_name":"octo/app","private":false,"default_branch":"main"}"#;
const NOTHING_FOUND: &str = r#"{"data":{"search":{"issueCount":0,"nodes":[],"pageInfo":{"hasNextPage":false,"endCursor":null}}}}"#;

/// Every path under `root`, with its size: what a run may not change.
fn files_under(root: &Path) -> Vec<(PathBuf, u64)> {
    let mut all = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            if meta.is_dir() {
                dirs.push(entry.path());
            }
            all.push((entry.path(), if meta.is_dir() { 0 } else { meta.len() }));
        }
    }
    all.sort();
    all
}

/// A loopback address that counts each connection and answers nothing.
fn counting_host() -> (String, std::sync::Arc<std::sync::atomic::AtomicUsize>) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let asked = std::sync::Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            if stream.is_err() {
                break;
            }
            count.fetch_add(1, Ordering::SeqCst);
        }
    });
    (url, asked)
}

/// The home of a person who never ran gic: no config, cache or state,
/// and a `gh` on `PATH` that leaves a file when anything starts it.
fn demo_home(name: &str) -> Sandbox {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::bare(name);
    std::fs::remove_dir_all(sb.root.join("config")).unwrap();
    let gh = sb.root.join("empty-bin").join("gh");
    let marker = sb.root.join("gh-ran");
    std::fs::write(
        &gh,
        format!("#!/bin/sh\necho ran >> '{}'\nexit 1\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    sb
}

/// What `gic demo` runs with: no `GIC_*_DIR`, so the folders would be
/// the home's own; a token, a host and a release address on `host`, and
/// the update check on, so a normal start would send requests there; a
/// proxy on `host` for anything else.
fn demo_env(host: &str) -> Vec<(&'static str, String)> {
    let graphql = format!("{host}/graphql");
    [
        ("GIC_CONFIG_DIR", ""),
        ("GIC_CACHE_DIR", ""),
        ("GIC_STATE_DIR", ""),
        ("GIC_NO_UPDATE_NOTIFIER", ""),
        ("GH_TOKEN", "not-a-token"),
        ("GIC_DEBUG_GITHUB_URL", graphql.as_str()),
        ("GIC_DEBUG_RELEASES_URL", host),
        ("HTTPS_PROXY", host),
        ("HTTP_PROXY", host),
        ("ALL_PROXY", host),
    ]
    .into_iter()
    .map(|(k, v)| (k, v.to_owned()))
    .collect()
}

/// #673: `gic demo` is the real app on demo data, for a person who has
/// not given gic a token yet. It starts with no usable gh and with no
/// network, says "demo data" on each screen, sends no write, opens no
/// connection, runs no gh and leaves no file behind: not in the home,
/// and not where `GIC_*_DIR` would point.
#[test]
fn gic_demo_runs_with_no_token_and_leaves_nothing_behind() {
    use std::sync::atomic::Ordering;
    let _one_at_a_time = serial();
    let sb = demo_home("demo");
    let (host, connections) = counting_host();
    let env = demo_env(&host);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let before = files_under(&sb.root);
    let mut pty = Pty::spawn_args(&sb, &["demo"], &env);
    let marked = |s: &vt100::Screen| row(s, 0).contains(" gic demo data ");
    let secs = Duration::from_secs(10);
    assert!(
        pty.until(secs, |s| marked(s) && s.contents().contains("Queue 11")),
        "no list:\n{}",
        pty.screen.screen().contents()
    );
    let screen = pty.screen.screen().contents();
    assert!(screen.contains("#4812"), "{screen}");
    // The PR on top, then a write key: approve.
    pty.master.write_all(b"\r").unwrap();
    assert!(
        pty.until(secs, |s| marked(s)
            && row(s, 0).contains("#4812")
            && s.contents().contains("v approve")),
        "no PR view:\n{}",
        pty.screen.screen().contents()
    );
    // The places leave out an only account (NEX-462); the crumb names it.
    let screen = pty.screen.screen().contents();
    assert!(screen.contains(" ana-oc@github.com "), "{screen}");
    pty.master.write_all(b"v").unwrap();
    // The real dialog, and its `y` once the head is checked: nothing is
    // sent, and it says so.
    let dialog = format!("Approve {}", gic_core::demo::world::ORG);
    assert!(
        pty.until(secs, |s| marked(s)
            && s.contents().contains(&dialog)
            && s.contents().contains("y send ·")),
        "no dialog:\n{}",
        pty.screen.screen().contents()
    );
    pty.master.write_all(b"y").unwrap();
    assert!(
        pty.until(secs, |s| marked(s)
            && row(s, 0).contains("demo data: nothing is sent")
            && !s.contents().contains(&dialog)),
        "the write said nothing:\n{}",
        pty.screen.screen().contents()
    );
    // What landed: another view, the same mark.
    pty.master.write_all(b"L").unwrap();
    assert!(
        pty.until(secs, |s| marked(s) && s.contents().contains("main red in")),
        "no landed view:\n{}",
        pty.screen.screen().contents()
    );
    // The browser key starts nothing.
    pty.master.write_all(b"o").unwrap();
    assert!(
        pty.until(secs, |s| marked(s)
            && row(s, 0).contains(gic_core::demo::NOT_HELD)),
        "the browser key said nothing:\n{}",
        pty.screen.screen().contents()
    );
    // `q` goes back above the list, then quits.
    pty.master.write_all(b"q").unwrap();
    assert!(pty.until(secs, |s| !s.contents().contains("main red in")));
    let (status, bytes) = pty.quit();
    assert_eq!(status, Some(0));
    assert_frames_are_synced(&bytes);
    let text = String::from_utf8_lossy(&bytes).to_lowercase();
    for denied in gic_core::demo::DENIED {
        assert!(!text.contains(denied), "the demo wrote {denied:?}");
    }
    assert_eq!(files_under(&sb.root), before, "the demo left a file");
    assert_eq!(
        connections.load(Ordering::SeqCst),
        0,
        "the demo opened a connection"
    );
}

/// The proof above is worth something only if a normal start, in the
/// same home with the same variables, does ask the host and write
/// files: else it would pass with no demo mode at all.
#[test]
#[cfg_attr(
    not(debug_assertions),
    ignore = "release builds ignore GIC_DEBUG_GITHUB_URL"
)]
fn a_normal_start_in_the_demo_s_home_asks_the_host_and_writes_files() {
    use std::sync::atomic::Ordering;
    let _one_at_a_time = serial();
    let sb = demo_home("demo-control");
    let (host, connections) = counting_host();
    let env = demo_env(&host);
    let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let before = files_under(&sb.root);
    let mut pty = Pty::spawn_args(&sb, &[], &env);
    let end = Instant::now() + Duration::from_secs(10);
    while connections.load(Ordering::SeqCst) == 0 && Instant::now() < end {
        pty.until(Duration::from_millis(50), |_| false);
    }
    assert!(connections.load(Ordering::SeqCst) > 0, "no request");
    drop(pty);
    assert_ne!(files_under(&sb.root), before, "no file");
}

/// `gic demo` is the TUI, for a person on a terminal, as `gic` alone:
/// an agent, a pipe, an output flag or an account gets a usage error
/// (exit 2), no screen and no file.
#[test]
fn gic_demo_refuses_an_agent_a_pipe_and_flags() {
    let _one_at_a_time = serial();
    let sb = demo_home("demo-refused");
    let before = files_under(&sb.root);
    let unset = [
        ("GIC_CONFIG_DIR", ""),
        ("GIC_CACHE_DIR", ""),
        ("GIC_STATE_DIR", ""),
    ];
    let run = |args: &[&str], env: &[(&str, &str)]| {
        let env: Vec<(&str, &str)> = unset.iter().chain(env).copied().collect();
        let mut pty = Pty::spawn_args(&sb, args, &env);
        let end = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(status) = pty.child.try_wait().unwrap() {
                break status.code();
            }
            assert!(Instant::now() < end, "gic {args:?} did not exit");
            std::thread::sleep(Duration::from_millis(5));
        };
        while let Ok(chunk) = pty.output.recv_timeout(Duration::from_millis(200)) {
            pty.bytes.extend_from_slice(&chunk);
        }
        let text = String::from_utf8_lossy(&pty.bytes).into_owned();
        assert!(find(&pty.bytes, b"\x1b[?1049h").is_none(), "a TUI: {text}");
        (status, text)
    };
    let (status, text) = run(&["demo"], &[("CLAUDE_CODE_CHILD_SESSION", "1")]);
    assert_eq!(status, Some(2), "{text}");
    assert!(text.trim_start().starts_with("{\"error\""), "{text}");
    assert!(
        text.contains("`gic demo` opens the TUI on demo data"),
        "{text}"
    );
    for flags in [
        &["demo", "--json"][..],
        &["demo", "--account", "a@github.com"],
    ] {
        let (status, text) = run(flags, &[]);
        assert_eq!(status, Some(2), "{text}");
        assert!(text.contains("`demo` takes no flag"), "{text}");
    }
    let (status, text) = run(&["demo"], &[("TERM", "dumb")]);
    assert_eq!(status, Some(2), "{text}");
    assert!(text.contains("cannot show the TUI"), "{text}");
    // No terminal: a pipe.
    let piped = Command::new(env!("CARGO_BIN_EXE_gic"))
        .arg("demo")
        .env_clear()
        .envs(sb.env())
        .env_remove("GIC_CONFIG_DIR")
        .env_remove("GIC_CACHE_DIR")
        .env_remove("GIC_STATE_DIR")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&piped.stderr);
    assert_eq!(piped.status.code(), Some(2), "{text}");
    assert!(
        text.contains("`gic demo` opens the TUI: it needs a terminal"),
        "{text}"
    );
    assert!(piped.stdout.is_empty());
    assert_eq!(files_under(&sb.root), before, "a refused demo left a file");
}

/// The demo's first screen comes as fast as a start from a warm cache
/// (the cold start budget): it opens no cache at all.
#[test]
fn gic_demo_paints_its_list_within_the_cold_start_budget() {
    let _one_at_a_time = serial();
    let sb = demo_home("demo-cold");
    const DEMO_RUNS: usize = 10;
    let mut times = Vec::with_capacity(DEMO_RUNS);
    // One warm-up run: the first launch of a new binary is slow on macOS.
    for run in 0..=DEMO_RUNS {
        let start = Instant::now();
        let mut pty = Pty::spawn_args(&sb, &["demo"], &[]);
        assert!(
            pty.until(Duration::from_secs(5), |s| s
                .contents()
                .contains("Queue 11")),
            "run {run}: no list within 5 s:\n{}",
            pty.screen.screen().contents()
        );
        if run > 0 {
            times.push(start.elapsed());
        }
        assert_eq!(pty.quit().0, Some(0));
    }
    times.sort();
    let median = times[DEMO_RUNS / 2];
    eprintln!(
        "demo start to list: median {median:?}, max {:?}",
        times[DEMO_RUNS - 1]
    );
    assert!(
        median < MEDIAN_BUDGET,
        "median {median:?} ≥ {MEDIAN_BUDGET:?}"
    );
}

/// #1025: whatever text GitHub gave, no view sends the terminal a
/// character that it obeys or that a person cannot see. The bytes gic
/// wrote are read, not the screen: a terminal hides what it obeys.
#[test]
fn no_view_draws_a_hostile_character() {
    use fixture::hostile;
    let _one_at_a_time = serial();
    let sb = Sandbox::bare("hostile");
    let (cache, state) = (sb.root.join("cache"), sb.root.join("state"));
    hostile::fill(&fixture::Events::new(&cache, &state));
    let account = fixture::owner().account;
    hostile::poison(&gic_core::cache::Cache::file_path(&cache, &account));
    let mut pty = Pty::spawn(&sb);
    // The keys, then the title or the popup that shows they worked.
    let steps = [
        ("", "[conflict] CHOSTILE"),
        // The details, not the row alone: `t` needs the threads.
        (":pr show ratatui/ratatui#1997\r", "THREADS "),
        ("t", "┌ threads"),
        ("\x1b", "t outline"),
        ("C", "› checks"),
        ("\x1b", "t outline"),
        ("T", "› x-ray"),
        ("\x1b", "t outline"),
        ("d", "› diff"),
        ("A", " Activity · "),
        ("f", "┌ filter by value"),
        ("\x1b", "By PR"),
        ("L", " Landed · "),
        ("I", "Assigned "),
        ("\r", "› issue #101"),
        ("Q", "WAITING ON ME"),
        ("F", "OFF TRACK"),
        ("M", " CI · "),
        (":search HOSTILE\r", " search HOSTILE"),
    ];
    for (keys, shows) in steps {
        pty.master.write_all(keys.as_bytes()).unwrap();
        let drawn = pty.until(Duration::from_secs(10), |s| {
            let text = s.contents();
            text.contains(shows) && text.contains("HOSTILE")
        });
        let screen = pty.screen.screen().contents();
        assert!(drawn, "{keys:?} did not show {shows:?}:\n{screen}");
    }
    let text = String::from_utf8_lossy(&pty.bytes);
    // The escapes, returns and tabs that gic itself may send are not in
    // `BAD` here; the hostile ones are looked for as a whole.
    let bad = |c: char| hostile::BAD.contains(&c) && !matches!(c, '\u{1b}' | '\r' | '\t' | '\u{8}');
    let found: std::collections::BTreeSet<char> = text.chars().filter(|c| bad(*c)).collect();
    assert!(found.is_empty(), "sent to the terminal: {found:?}");
    for sequence in ["\x1b]52;", "\x1b]8;;http://hostile", "\x1b[7777X"] {
        assert!(
            !text.contains(sequence),
            "sent to the terminal: {sequence:?}"
        );
    }
}
