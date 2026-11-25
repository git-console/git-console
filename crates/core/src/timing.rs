//! Where the time of one run goes (NEX-93): startup phases, frame times
//! and key-to-frame times. Local only: the log gets them, and `ngt doctor`
//! shows the last TUI run from `<state dir>/last-run.json`. No telemetry.
//!
//! Recording is cheap and never waits for I/O: an uncontended lock and a
//! counter per frame. Memory is fixed: times go into buckets, not a list.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Keystroke to repaint (brief). A frame that takes longer is logged.
pub const FRAME_BUDGET: Duration = Duration::from_millis(16);

/// Bucket width and count of the frame histograms: 0.1 ms steps up to
/// 50 ms; longer times go into one bucket past the end.
const STEP_US: u64 = 100;
const BUCKETS: usize = 500;

static START: OnceLock<Instant> = OnceLock::new();
static RUN: Mutex<Run> = Mutex::new(Run {
    phases: Vec::new(),
    frames: Times::new(),
    keys: Times::new(),
});

struct Run {
    phases: Vec<(&'static str, u64)>,
    frames: Times,
    keys: Times,
}

/// Mark the start of the process. Call first thing in `main`; later calls
/// change nothing.
pub fn start() {
    START.get_or_init(Instant::now);
}

/// Milliseconds since `start`, 0 if it was never called.
pub fn since_start_ms() -> u64 {
    START.get().map_or(0, |s| {
        u64::try_from(s.elapsed().as_millis()).unwrap_or(u64::MAX)
    })
}

/// A startup phase ended now. Only the first mark of a phase counts; it is
/// logged once, as milliseconds since `start`.
pub fn phase(name: &'static str) {
    let ms = since_start_ms();
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    if run.phases.iter().any(|(n, _)| *n == name) {
        return;
    }
    run.phases.push((name, ms));
    drop(run);
    tracing::info!(phase = name, ms, "startup phase");
}

/// The frame budget for the slow-frame log. Debug builds take
/// `NGT_DEBUG_FRAME_BUDGET_MS`, so a test can make every frame slow.
pub fn frame_budget() -> Duration {
    static BUDGET: OnceLock<Duration> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        #[cfg(debug_assertions)]
        if let Some(ms) = std::env::var("NGT_DEBUG_FRAME_BUDGET_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
        {
            return Duration::from_millis(ms);
        }
        FRAME_BUDGET
    })
}

/// One frame took `took` to render and flush. True when it was over the
/// budget: the caller logs it with what it knows (view, size).
pub fn frame(took: Duration) -> bool {
    RUN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .frames
        .add(took);
    took > frame_budget()
}

/// A key waited `took` until the frame that shows it was on screen. True
/// when it was over the budget.
pub fn key_to_frame(took: Duration) -> bool {
    RUN.lock().unwrap_or_else(|e| e.into_inner()).keys.add(took);
    took > frame_budget()
}

/// This run so far, as `doctor` shows it.
pub fn summary(at_ms: i64) -> LastRun {
    let run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    LastRun {
        at_ms,
        phases: run
            .phases
            .iter()
            .map(|(n, ms)| ((*n).to_owned(), *ms))
            .collect(),
        frames: run.frames.summary(),
        keys: run.keys.summary(),
    }
}

/// Times in fixed buckets.
struct Times {
    buckets: [u32; BUCKETS + 1],
    count: u64,
    over_budget: u64,
    max_us: u64,
}

impl Times {
    const fn new() -> Self {
        Self {
            buckets: [0; BUCKETS + 1],
            count: 0,
            over_budget: 0,
            max_us: 0,
        }
    }

    fn add(&mut self, took: Duration) {
        let us = u64::try_from(took.as_micros()).unwrap_or(u64::MAX);
        let i = usize::try_from(us / STEP_US).map_or(BUCKETS, |i| i.min(BUCKETS));
        self.buckets[i] = self.buckets[i].saturating_add(1);
        self.count += 1;
        self.max_us = self.max_us.max(us);
        if took > frame_budget() {
            self.over_budget += 1;
        }
    }

    /// The upper edge of the bucket that holds the `p`th percentile; the
    /// largest time for the bucket past the end.
    fn percentile_us(&self, p: u64) -> u64 {
        let want = (self.count * p).div_ceil(100).max(1);
        let mut seen = 0;
        for (i, n) in self.buckets.iter().enumerate() {
            seen += u64::from(*n);
            if seen >= want {
                return if i == BUCKETS {
                    self.max_us
                } else {
                    ((i as u64 + 1) * STEP_US).min(self.max_us)
                };
            }
        }
        self.max_us
    }

    fn summary(&self) -> Option<TimeSummary> {
        (self.count > 0).then(|| TimeSummary {
            count: self.count,
            p50_us: self.percentile_us(50),
            p95_us: self.percentile_us(95),
            max_us: self.max_us,
            over_budget: self.over_budget,
        })
    }
}

/// Frame or key times of one run. Percentiles are accurate to 0.1 ms.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimeSummary {
    pub count: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub max_us: u64,
    /// Times over the frame budget (16 ms).
    pub over_budget: u64,
}

/// The last TUI run, for `ngt doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LastRun {
    /// When it ended, UTC.
    pub at_ms: i64,
    /// Startup phases, as milliseconds since the process started.
    pub phases: BTreeMap<String, u64>,
    pub frames: Option<TimeSummary>,
    pub keys: Option<TimeSummary>,
}

const FILE: &str = "last-run.json";

/// Store the run in `state_dir` (0600). Slow: not on the render path.
pub fn save(state_dir: &Path, run: &LastRun) -> crate::Result<()> {
    crate::paths::ensure_private_dir(state_dir)?;
    let text = serde_json::to_string(run).expect("the run serializes");
    crate::paths::write_private(&state_dir.join(FILE), &text)
}

/// The stored run, if there is one that reads.
pub fn load(state_dir: &Path) -> Option<LastRun> {
    let path = state_dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .inspect_err(|e| tracing::warn!("cannot read {}: {e}", path.display()))
            .ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Percentiles come from fixed buckets: accurate to 0.1 ms, the same
    /// memory for ten frames or ten million.
    #[test]
    fn times_give_percentiles_from_buckets() {
        let mut t = Times::new();
        assert_eq!(t.summary(), None);
        for _ in 0..90 {
            t.add(Duration::from_micros(250));
        }
        for _ in 0..9 {
            t.add(ms(10));
        }
        t.add(ms(80));
        let s = t.summary().unwrap();
        assert_eq!(s.count, 100);
        assert_eq!(s.p50_us, 300, "the bucket 0.2–0.3 ms");
        assert_eq!(s.p95_us, 10_100, "the bucket 10.0–10.1 ms");
        assert_eq!(s.max_us, 80_000);
        assert_eq!(s.over_budget, 1);
        // A time past the last bucket reports the largest time.
        let mut long = Times::new();
        long.add(ms(900));
        assert_eq!(long.summary().unwrap().p50_us, 900_000);
    }

    #[test]
    fn a_run_survives_the_file_and_the_file_is_private() {
        let dir = std::env::temp_dir().join(format!("ngt-timing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), None);
        let run = LastRun {
            at_ms: 1_790_000_000_000,
            phases: [("first_frame".to_owned(), 41)].into(),
            frames: None,
            keys: None,
        };
        save(&dir, &run).unwrap();
        assert_eq!(load(&dir), Some(run));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(load(&dir), None, "a broken file is no run");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
