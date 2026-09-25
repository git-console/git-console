//! When the next sync may run (ADR 0007, NEX-15). Pure: the caller passes
//! the time and the random draws, so every rule has a plain test.

use std::time::Duration;

use crate::Error;

/// Sync interval while the user is here.
pub const FOCUSED: Duration = Duration::from_secs(60);
/// Sync interval while the terminal is unfocused or the user is idle.
pub const AWAY: Duration = Duration::from_secs(10 * 60);
/// No key for this long counts as away, even with focus.
pub const IDLE_AWAY: Duration = Duration::from_secs(5 * 60);
/// No activity for this long stops polling until the user is back.
pub const IDLE_STOP: Duration = Duration::from_secs(30 * 60);
/// `r` syncs at most this often.
pub const MANUAL_GAP: Duration = Duration::from_secs(5);
/// Backoff after failures that give no wait time: full jitter from here…
pub const BACKOFF_BASE: Duration = Duration::from_secs(60);
/// …doubling up to here.
pub const BACKOFF_CAP: Duration = Duration::from_secs(15 * 60);

/// Is the user here?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Here,
    Away,
    /// Away long enough to stop polling.
    Gone,
}

/// `focused`: the terminal's last focus report; `None` if it never sent
/// one (tmux does not by default), which counts as focused. `idle`: time
/// since the last key press or focus gain.
pub fn presence(focused: Option<bool>, idle: Duration) -> Presence {
    if idle >= IDLE_STOP {
        Presence::Gone
    } else if focused == Some(false) || idle >= IDLE_AWAY {
        Presence::Away
    } else {
        Presence::Here
    }
}

/// The interval for this presence, or `None` when polling stops.
pub fn interval(p: Presence) -> Option<Duration> {
    match p {
        Presence::Here => Some(FOCUSED),
        Presence::Away => Some(AWAY),
        Presence::Gone => None,
    }
}

/// Scale `d` by a factor in [0.9, 1.1): `unit` is a random draw in [0, 1).
/// Processes started together do not stay in step.
pub fn jitter(d: Duration, unit: f64) -> Duration {
    d.mul_f64(0.9 + 0.2 * unit.clamp(0.0, 1.0))
}

/// How long to wait after a failed sync, or `None` when retrying cannot
/// help (the token is missing or refused): only `r` tries again.
///
/// `failures` counts consecutive failures, this one included. A rate limit
/// waits as long as the host says. Other failures back off with full
/// jitter: a random wait below `BACKOFF_BASE × 2^(failures-1)`, capped.
pub fn backoff(err: &Error, failures: u32, unit: f64) -> Option<Duration> {
    match err {
        Error::Auth { .. } => None,
        Error::RateLimited {
            retry_after_secs, ..
        } => Some(Duration::from_secs((*retry_after_secs).max(1))),
        _ => {
            let exp = failures.saturating_sub(1).min(16);
            let ceiling = BACKOFF_BASE.saturating_mul(1 << exp).min(BACKOFF_CAP);
            // Never retry sooner than a second, whatever the draw.
            Some(
                ceiling
                    .mul_f64(unit.clamp(0.0, 1.0))
                    .max(Duration::from_secs(1)),
            )
        }
    }
}

/// A uniform draw in [0, 1) without a random-number crate: std's hasher
/// keys are random per process and per call.
pub fn random_unit() -> f64 {
    use std::hash::{BuildHasher, RandomState};
    let bits = RandomState::new().hash_one(0u8) >> 11;
    bits as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    #[test]
    fn presence_follows_focus_and_idle_time() {
        assert_eq!(
            presence(None, Duration::ZERO),
            Presence::Here,
            "no focus reports means here"
        );
        assert_eq!(presence(Some(true), 4 * MIN), Presence::Here);
        assert_eq!(presence(Some(false), Duration::ZERO), Presence::Away);
        assert_eq!(
            presence(None, 5 * MIN),
            Presence::Away,
            "idle counts even with focus"
        );
        assert_eq!(presence(Some(true), 30 * MIN), Presence::Gone);
        assert_eq!(presence(Some(false), 30 * MIN), Presence::Gone);
    }

    #[test]
    fn intervals_per_presence() {
        assert_eq!(interval(Presence::Here), Some(MIN));
        assert_eq!(interval(Presence::Away), Some(10 * MIN));
        assert_eq!(interval(Presence::Gone), None);
    }

    #[test]
    fn jitter_stays_within_ten_percent() {
        assert_eq!(jitter(MIN, 0.0), Duration::from_secs(54));
        assert_eq!(jitter(MIN, 0.5), MIN);
        assert!(jitter(MIN, 0.999_999) < Duration::from_secs(66));
    }

    #[test]
    fn backoff_order_rate_limit_then_exponential() {
        let rate = Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 42,
        };
        // The host's wait wins, whatever the failure count or draw.
        assert_eq!(backoff(&rate, 5, 0.0), Some(Duration::from_secs(42)));

        let net = Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        };
        // Ceilings double from 60 s and stop at 15 min.
        let ceiling = |n| backoff(&net, n, 1.0).unwrap();
        assert_eq!(ceiling(1), MIN);
        assert_eq!(ceiling(2), 2 * MIN);
        assert_eq!(ceiling(4), 8 * MIN);
        assert_eq!(ceiling(5), 15 * MIN);
        assert_eq!(ceiling(40), 15 * MIN);
        // Full jitter: anywhere below the ceiling, but never below 1 s.
        assert_eq!(backoff(&net, 3, 0.5), Some(2 * MIN));
        assert_eq!(backoff(&net, 3, 0.0), Some(Duration::from_secs(1)));

        // A refused token does not get better by waiting.
        let auth = Error::Auth {
            message: "bad".into(),
            remediation: "login".into(),
        };
        assert_eq!(backoff(&auth, 1, 0.5), None);
    }

    #[test]
    fn random_units_are_in_range_and_vary() {
        let draws: Vec<f64> = (0..64).map(|_| random_unit()).collect();
        assert!(draws.iter().all(|u| (0.0..1.0).contains(u)));
        assert!(draws.windows(2).any(|w| w[0] != w[1]));
    }
}
