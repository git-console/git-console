//! Daily log files written by a background thread (ADR 0011).
//!
//! The caller formats a line and hands it to a bounded queue; it never waits
//! for the disk, so logging from the render thread stays off the I/O path.
//! When the queue is full, lines are dropped and counted. Files are named
//! `ngt.YYYY-MM-DD.log` (UTC day), created 0600, and the newest 7 are kept.
//! A day's file stops at `MAX_FILE_BYTES` (NEX-58): `NGT_LOG=trace` in a
//! long session must not fill the disk. A crash is still logged after
//! that: the panic hook says the details are in the log (NEX-139).

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tracing_subscriber::fmt::MakeWriter;

const QUEUE: usize = 4096;
const KEEP_FILES: usize = 7;
/// At most this much log a day; then one line says so.
const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;

enum Msg {
    /// A line, and whether it passes the day's cap (a crash).
    Line(Vec<u8>, bool),
    Flush(mpsc::Sender<()>),
}

#[derive(Clone)]
pub struct LogHandle {
    tx: SyncSender<Msg>,
    dropped: Arc<AtomicU64>,
}

impl LogHandle {
    /// Start the writer thread for `dir`. The directory must exist.
    pub fn start(dir: PathBuf) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel(QUEUE);
        let dropped = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&dropped);
        std::thread::Builder::new()
            .name("ngt-log".into())
            .spawn(move || writer_loop(&dir, &rx, &counter))?;
        Ok(Self { tx, dropped })
    }

    /// Wait until queued lines are on disk, at most `timeout`. When the
    /// queue is full, keep trying to enqueue the request until the deadline:
    /// a full queue is exactly when a flush matters most (a crash after a burst).
    pub fn flush(&self, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let (ack, done) = mpsc::channel();
        let mut msg = Msg::Flush(ack);
        loop {
            match self.tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        return;
                    }
                    msg = back;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        let _ = done.recv_timeout(deadline.saturating_duration_since(Instant::now()));
    }
}

static GLOBAL: OnceLock<(LogHandle, PathBuf)> = OnceLock::new();

/// Make the handle reachable from `fail()` and the panic hook.
pub fn install_global(log: LogHandle, dir: PathBuf) {
    let _ = GLOBAL.set((log, dir));
}

/// Flush the global log, if logging started. Returns the log directory.
pub fn flush_global(timeout: Duration) -> Option<&'static Path> {
    let (log, dir) = GLOBAL.get()?;
    log.flush(timeout);
    Some(dir)
}

pub struct QueueWriter {
    tx: SyncSender<Msg>,
    dropped: Arc<AtomicU64>,
    crash: bool,
}

impl Write for QueueWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self.tx.try_send(Msg::Line(buf.to_vec(), self.crash)) {
            Ok(()) => {}
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogHandle {
    type Writer = QueueWriter;

    fn make_writer(&'a self) -> Self::Writer {
        QueueWriter {
            tx: self.tx.clone(),
            dropped: Arc::clone(&self.dropped),
            crash: false,
        }
    }

    fn make_writer_for(&'a self, meta: &tracing::Metadata<'_>) -> Self::Writer {
        QueueWriter {
            crash: meta.target() == "panic",
            ..self.make_writer()
        }
    }
}

/// The writer thread. Errors are swallowed: there is nowhere safe to report
/// them while the TUI owns the terminal.
fn writer_loop(dir: &Path, rx: &Receiver<Msg>, dropped: &AtomicU64) {
    let mut out = DayFile::default();
    // Block for the first message of a burst, then take the rest without
    // waiting. Flush once the queue is empty, so a crash loses little.
    while let Ok(first) = rx.recv() {
        let mut next = Some(first);
        while let Some(msg) = next {
            match msg {
                Msg::Line(line, crash) => out.write(dir, &line, crash, dropped),
                Msg::Flush(ack) => {
                    out.flush();
                    let _ = ack.send(());
                }
            }
            next = rx.try_recv().ok();
        }
        out.flush();
    }
    out.flush();
}

struct DayFile {
    day: String,
    file: Option<BufWriter<File>>,
    /// Bytes in today's file, those before this run included.
    size: u64,
    cap: u64,
}

impl Default for DayFile {
    fn default() -> Self {
        Self {
            day: String::new(),
            file: None,
            size: 0,
            cap: MAX_FILE_BYTES,
        }
    }
}

impl DayFile {
    fn write(&mut self, dir: &Path, line: &[u8], crash: bool, dropped: &AtomicU64) {
        let day = utc_day(SystemTime::now());
        if self.file.is_none() || self.day != day {
            self.flush();
            let file = open_day(dir, &day);
            self.size = file
                .as_ref()
                .and_then(|f| f.metadata().ok())
                .map_or(0, |m| m.len());
            self.file = file.map(BufWriter::new);
            self.day = day;
            prune(dir);
        }
        let full = self.size >= self.cap;
        if full && !crash {
            return;
        }
        if let Some(out) = self.file.as_mut() {
            let lost = dropped.swap(0, Ordering::Relaxed);
            if lost > 0 {
                let _ = writeln!(out, "[ngt-log] {lost} log lines dropped: queue full");
            }
            self.size += line.len() as u64;
            if !full && !crash && self.size >= self.cap {
                let _ = writeln!(
                    out,
                    "[ngt-log] today's log reached {} MB; later lines are dropped until tomorrow",
                    self.cap / (1024 * 1024)
                );
                return;
            }
            let _ = out.write_all(line);
        }
    }

    fn flush(&mut self) {
        if let Some(out) = self.file.as_mut() {
            let _ = out.flush();
        }
    }
}

fn open_day(dir: &Path, day: &str) -> Option<File> {
    let mut opts = OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(dir.join(format!("ngt.{day}.log"))).ok()
}

/// Keep the newest `KEEP_FILES` log files. Names sort by date.
fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut logs: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("ngt.") && n.ends_with(".log"))
        })
        .collect();
    logs.sort();
    let excess = logs.len().saturating_sub(KEEP_FILES);
    for old in &logs[..excess] {
        let _ = std::fs::remove_file(old);
    }
}

/// `YYYY-MM-DD` for the UTC day of `t`. Days-to-civil after Howard Hinnant.
fn utc_day(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let days = (secs / 86_400) as i64;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-58: a day's file stops at its cap, says so once, and takes
    /// the size of what an earlier run wrote today into account.
    #[test]
    fn a_days_file_stops_at_its_cap() {
        let dir = std::env::temp_dir().join(format!("ngt-log-cap-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dropped = AtomicU64::new(0);
        let read = || {
            let day = utc_day(SystemTime::now());
            std::fs::read_to_string(dir.join(format!("ngt.{day}.log"))).unwrap()
        };
        let mut out = DayFile {
            cap: 100,
            ..DayFile::default()
        };
        for _ in 0..30 {
            out.write(&dir, b"0123456789\n", false, &dropped);
        }
        out.flush();
        let text = read();
        assert_eq!(text.matches("0123456789").count(), 9, "{text}");
        assert_eq!(text.matches("reached").count(), 1, "{text}");
        // A new run on the same day: the file is full already.
        let mut again = DayFile {
            cap: 100,
            ..DayFile::default()
        };
        again.write(&dir, b"more\n", false, &dropped);
        // NEX-139: a crash is logged all the same.
        again.write(&dir, b"panicked\n", true, &dropped);
        again.flush();
        assert!(!read().contains("more"));
        assert!(read().ends_with("panicked\n"), "{}", read());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_day_known_dates() {
        let at = |s: u64| utc_day(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "1970-01-01");
        assert_eq!(at(951_782_400), "2000-02-29");
        assert_eq!(at(1_790_208_000), "2026-09-24");
        assert_eq!(at(1_790_294_399), "2026-09-24");
        assert_eq!(at(1_790_294_400), "2026-09-25");
    }

    #[test]
    fn prune_keeps_newest_seven() {
        let dir = std::env::temp_dir().join(format!("ngt-log-prune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for d in 1..=9 {
            std::fs::write(dir.join(format!("ngt.2026-09-0{d}.log")), "x").unwrap();
        }
        std::fs::write(dir.join("other.txt"), "keep").unwrap();
        prune(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(left.len(), 8, "{left:?}");
        // The oldest log left, whatever the name sorts against `other`.
        let logs: Vec<&String> = left.iter().filter(|n| n.ends_with(".log")).collect();
        assert_eq!(logs[0], "ngt.2026-09-03.log");
        assert!(left.contains(&"other.txt".to_owned()));
    }

    #[test]
    fn lines_reach_the_file_after_flush() {
        let dir = std::env::temp_dir().join(format!("ngt-log-write-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = LogHandle::start(dir.clone()).unwrap();
        log.make_writer().write_all(b"hello\n").unwrap();
        log.flush(Duration::from_secs(2));
        let file = dir.join(format!("ngt.{}.log", utc_day(SystemTime::now())));
        let text = std::fs::read_to_string(&file).unwrap();
        #[cfg(unix)]
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777
        };
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(text, "hello\n");
        #[cfg(unix)]
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn a_burst_of_lines_is_complete() {
        let dir = std::env::temp_dir().join(format!("ngt-log-burst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = LogHandle::start(dir.clone()).unwrap();
        let mut w = log.make_writer();
        for i in 0..1000 {
            writeln!(w, "line {i}").unwrap();
        }
        log.flush(Duration::from_secs(2));
        let file = dir.join(format!("ngt.{}.log", utc_day(SystemTime::now())));
        let count = std::fs::read_to_string(&file).unwrap().lines().count();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(count, 1000);
    }

    #[test]
    fn flush_waits_when_the_queue_is_full() {
        use std::sync::atomic::AtomicBool;
        // A queue of one slot, already full, and a slow writer.
        let (tx, rx) = mpsc::sync_channel(1);
        tx.send(Msg::Line(b"x\n".to_vec(), false)).unwrap();
        let handle = LogHandle {
            tx,
            dropped: Arc::new(AtomicU64::new(0)),
        };
        let written = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&written);
        let writer = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            let _line = rx.recv().unwrap();
            let Msg::Flush(ack) = rx.recv().unwrap() else {
                panic!("expected a flush request");
            };
            flag.store(true, Ordering::SeqCst);
            ack.send(()).unwrap();
        });
        handle.flush(Duration::from_secs(2));
        assert!(
            written.load(Ordering::SeqCst),
            "flush returned before the writer acknowledged"
        );
        writer.join().unwrap();
    }
}
