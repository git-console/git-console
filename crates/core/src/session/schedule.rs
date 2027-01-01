//! When the next sync may run (ADR 0007, NEX-15). Pure: the caller passes
//! the time and the random draws, so every rule has a plain test.

use std::time::Duration;

use crate::Error;

/// Sync interval while the user is here.
pub const FOCUSED: Duration = Duration::from_secs(30);
/// Activity and landed feed interval while the user is here. These reads use
/// conditional REST requests, so a quiet feed does not spend primary quota.
pub const FEED_FOCUSED: Duration = Duration::from_secs(15);
/// Open PR detail interval while the user is here.
pub const DETAIL_FOCUSED: Duration = Duration::from_secs(15);
/// Sync interval while the terminal is unfocused.
pub const AWAY: Duration = Duration::from_secs(10 * 60);
/// No activity for this long while unfocused stops polling.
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
/// since the last key press or focus change. A focused terminal stays
/// here without keys: watching updates is use too.
pub fn presence(focused: Option<bool>, idle: Duration) -> Presence {
    if focused != Some(false) {
        Presence::Here
    } else if idle >= IDLE_STOP {
        Presence::Gone
    } else {
        Presence::Away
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
/// `failures` counts consecutive failures, this one included. The backoff
/// is full jitter: a random wait below `BACKOFF_BASE × 2^(failures-1)`,
/// capped. A rate limit waits at least as long as the host says; other host
/// errors at least `BACKOFF_BASE`. A network error waits below
/// `BACKOFF_BASE` however often it came (#934): the network can be back any
/// second, and a section that syncs well asks about as often.
pub fn backoff(err: &Error, failures: u32, unit: f64) -> Option<Duration> {
    let exp = failures.saturating_sub(1).min(16);
    let ceiling = BACKOFF_BASE.saturating_mul(1 << exp).min(BACKOFF_CAP);
    // Never retry sooner than a second, whatever the draw.
    let jitter = ceiling
        .mul_f64(unit.clamp(0.0, 1.0))
        .max(Duration::from_secs(1));
    match err {
        Error::Auth { .. } => None,
        // The host's wait, growing while rate limits persist (GitHub's
        // guidance for secondary limits).
        Error::RateLimited {
            retry_after_secs, ..
        } => Some(Duration::from_secs((*retry_after_secs).max(1)).max(jitter)),
        Error::Network { .. } => Some(
            BACKOFF_BASE
                .mul_f64(unit.clamp(0.0, 1.0))
                .max(Duration::from_secs(1)),
        ),
        // An unexplained refusal or a server error that outlived the
        // client's retries: at least a minute, as for a secondary limit.
        _ => Some(jitter.max(BACKOFF_BASE)),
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
            Presence::Here,
            "no focus events counts as focused, also without keys"
        );
        assert_eq!(presence(Some(true), 60 * MIN), Presence::Here);
        assert_eq!(presence(Some(false), 30 * MIN), Presence::Gone);
    }

    #[test]
    fn intervals_per_presence() {
        assert_eq!(interval(Presence::Here), Some(Duration::from_secs(30)));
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

        let host = Error::Host {
            host: "github.com".into(),
            message: "HTTP 502".into(),
        };
        // Ceilings double from 60 s and stop at 15 min.
        let ceiling = |n| backoff(&host, n, 1.0).unwrap();
        assert_eq!(ceiling(1), MIN);
        assert_eq!(ceiling(2), 2 * MIN);
        assert_eq!(ceiling(4), 8 * MIN);
        assert_eq!(ceiling(5), 15 * MIN);
        assert_eq!(ceiling(40), 15 * MIN);
        // Full jitter: anywhere below the ceiling.
        assert_eq!(backoff(&host, 3, 0.5), Some(2 * MIN));

        // A refused token does not get better by waiting.
        let auth = Error::Auth {
            message: "bad".into(),
            remediation: "login".into(),
        };
        assert_eq!(backoff(&auth, 1, 0.5), None);
    }

    /// #934: a lost network can be back any second, and a wait that grew
    /// while it was gone kept the old rows for up to 15 min after that.
    #[test]
    fn a_lost_network_never_waits_longer_than_a_minute() {
        let net = Error::Network {
            host: "github.com".into(),
            message: "connection failed".into(),
        };
        for failures in [1, 2, 5, 40] {
            assert_eq!(backoff(&net, failures, 1.0), Some(MIN), "{failures}");
            assert_eq!(backoff(&net, failures, 0.5), Some(MIN / 2));
            // Never sooner than 1 s.
            assert_eq!(backoff(&net, failures, 0.0), Some(Duration::from_secs(1)));
        }
    }

    /// NEX-40: while rate limits persist, the wait grows (GitHub: "an
    /// exponentially increasing amount of time"), never below the host's.
    #[test]
    fn repeated_rate_limits_wait_longer() {
        let rate = Error::RateLimited {
            host: "github.com".into(),
            retry_after_secs: 60,
        };
        assert_eq!(
            backoff(&rate, 1, 0.9),
            Some(MIN),
            "the host's wait at first"
        );
        assert_eq!(
            backoff(&rate, 5, 1.0),
            Some(15 * MIN),
            "grows while it persists"
        );
        assert!(
            backoff(&rate, 5, 0.0).unwrap() >= MIN,
            "never below the host's"
        );
    }

    /// NEX-40: a host error (an unexplained 403, a 5xx that outlived the
    /// client's retries) waits at least 60 s; only the network retries sooner.
    #[test]
    fn host_errors_wait_at_least_a_minute() {
        let host = Error::Host {
            host: "github.com".into(),
            message: "HTTP 403: forbidden".into(),
        };
        assert_eq!(backoff(&host, 1, 0.0), Some(MIN));
        let net = Error::Network {
            host: "github.com".into(),
            message: "timed out".into(),
        };
        assert!(backoff(&net, 1, 0.0).unwrap() < MIN);
    }

    #[test]
    fn random_units_are_in_range_and_vary() {
        let draws: Vec<f64> = (0..64).map(|_| random_unit()).collect();
        assert!(draws.iter().all(|u| (0.0..1.0).contains(u)));
        assert!(draws.windows(2).any(|w| w[0] != w[1]));
    }
}
