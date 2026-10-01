//! The one clock (ADR 0004). All stored times are UTC Unix milliseconds.
//! Every fetch takes its start time from here once and uses it for every row
//! it writes, so a row's time says when the host was asked.

use std::time::{SystemTime, UNIX_EPOCH};

/// A stored time this far past where it can be is from before a
/// backward clock step (a VM resumed, a wrong clock was corrected): it is
/// not trusted (NEX-91). No fetch runs this long: a full 1,000-row section
/// takes about 4 min.
pub const CLOCK_STEP_MS: i64 = 15 * 60 * 1000;

/// Now, as UTC Unix milliseconds. A clock set before 1970 reads as 0.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

// Text for times and ages. Ages are truncated, never rounded up: "23h" must
// not read as "1d" (gh-dash #766).

/// Age of `then` at `now` (both Unix ms), at most 4 cells: `now`, `12m`,
/// `5h`, `3d`, `2w`, `4mo`, `1y`. A time in the future reads `now`.
pub fn age(now_ms: i64, then_ms: i64) -> String {
    let secs = (now_ms - then_ms).max(0) / 1_000;
    let (min, hour, day) = (60, 3_600, 86_400);
    match secs {
        s if s < min => "now".into(),
        s if s < hour => format!("{}m", s / min),
        s if s < day => format!("{}h", s / hour),
        s if s < 14 * day => format!("{}d", s / day),
        s if s < 60 * day => format!("{}w", s / (7 * day)),
        s if s < 365 * day => format!("{}mo", s / (30 * day)),
        s => format!("{}y", s / (365 * day)),
    }
}

/// The first time after `now_ms` at which `age(_, then_ms)` reads
/// otherwise: until then, text built from it stays true (NEX-88).
pub fn age_changes_at(now_ms: i64, then_ms: i64) -> i64 {
    let secs = (now_ms - then_ms).max(0) / 1_000;
    let (min, hour, day) = (60, 3_600, 86_400);
    // The next whole unit, or where the next unit starts.
    let next = |unit: i64, end: i64| ((secs / unit + 1) * unit).min(end);
    let at = match secs {
        s if s < min => min,
        s if s < hour => next(min, hour),
        s if s < day => next(hour, day),
        s if s < 14 * day => next(day, 14 * day),
        s if s < 60 * day => next(7 * day, 60 * day),
        s if s < 365 * day => next(30 * day, 365 * day),
        _ => next(365 * day, i64::MAX / 1_000),
    };
    then_ms.saturating_add(at.saturating_mul(1_000))
}

/// "just now", or the age followed by "ago": "12m ago".
pub fn ago(now_ms: i64, then_ms: i64) -> String {
    match age(now_ms, then_ms).as_str() {
        "now" => "just now".into(),
        a => format!("{a} ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::{age, age_changes_at, ago};

    /// The age reads the same until the time given, and otherwise at it.
    #[test]
    fn age_changes_exactly_when_said() {
        let then = 1_000_000_000_123;
        let s = 1_000;
        let mut now = then - 5 * s; // a time in the future reads "now"
        let mut steps = 0;
        while now < then + 3 * 365 * 86_400 * s {
            let at = age_changes_at(now, then);
            assert!(at > now, "{now}");
            assert_eq!(age(at - 1, then), age(now, then), "{now}");
            assert_ne!(age(at, then), age(now, then), "{now}");
            now = at;
            steps += 1;
        }
        // Out of: now, 1–59m, 1–23h, 1–13d, 2–8w, 2–12mo, 1–2y.
        assert_eq!(steps, 1 + 59 + 23 + 13 + 7 + 11 + 2);
    }

    #[test]
    fn ago_reads_naturally() {
        assert_eq!(ago(100_000, 90_000), "just now");
        assert_eq!(ago(10 * 60_000, 0), "10m ago");
    }

    #[test]
    fn truncates_and_stays_short() {
        let s = 1_000;
        let now = 1_000_000_000_000;
        let cases = [
            (0, "now"),
            (59 * s, "now"),
            (60 * s, "1m"),
            (59 * 60 * s, "59m"),
            (60 * 60 * s, "1h"),
            (23 * 3_600 * s + 59 * 60 * s, "23h"),
            (24 * 3_600 * s, "1d"),
            (13 * 86_400 * s, "13d"),
            (14 * 86_400 * s, "2w"),
            (59 * 86_400 * s, "8w"),
            (60 * 86_400 * s, "2mo"),
            (364 * 86_400 * s, "12mo"),
            (365 * 86_400 * s, "1y"),
        ];
        for (ago, want) in cases {
            let got = age(now, now - ago);
            assert_eq!(got, want, "{ago}");
            assert!(got.len() <= 4, "{got}");
        }
        assert_eq!(
            age(now, now + 5_000),
            "now",
            "clock skew never shows a negative age"
        );
    }
}
