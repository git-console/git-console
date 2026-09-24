//! The one clock (ADR 0004). All stored times are UTC Unix milliseconds.
//! Every fetch takes its start time from here once and uses it for every row
//! it writes, so a row's time says when the host was asked.

use std::time::{SystemTime, UNIX_EPOCH};

/// Now, as UTC Unix milliseconds. A clock set before 1970 reads as 0.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}
