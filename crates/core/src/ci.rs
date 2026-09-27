//! How long a host keeps CI history, and what an empty answer means then
//! (NEX-75). From 2026-10-01 GitHub deletes checks, runs and statuses
//! older than a repo's retention (default 90 days, the public maximum;
//! private repos can set down to 1 day). After that, "no checks" for an
//! old commit is not a fact: the history may be gone. ngt says "unknown".

/// A day, in ms.
pub const DAY_MS: i64 = 86_400_000;

/// A repo's retention as far as ngt knows it. The default is a public
/// repo whose retention was not read: 90 days.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Retention {
    /// Read from the host; `None` when it could not be read.
    pub days: Option<u32>,
    pub private: bool,
}

impl Retention {
    /// The days to trust an empty answer for. Unread: 90 for a public repo
    /// (its maximum), 1 for a private one (its minimum).
    pub fn days(self) -> u32 {
        self.days.unwrap_or(if self.private { 1 } else { 90 })
    }

    /// No CI data for something created at `at_ms` may be deleted data.
    /// An unknown time may be old.
    pub fn may_have_expired(self, at_ms: Option<i64>, now_ms: i64) -> bool {
        at_ms.is_none_or(|at| now_ms.saturating_sub(at) >= i64::from(self.days()) * DAY_MS)
    }
}

/// A PR head's CI as the views show it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiNow {
    /// The host's rollup; `None`: no checks.
    Known(Option<ngt_proto::CiState>),
    Unknown(Why),
}

/// Why CI is unknown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// The last answer did not say (not for the head, or a value ngt does
    /// not know).
    NotRead,
    /// No checks, but the head is older than the repo keeps CI history.
    MayHaveExpired,
}

impl Why {
    /// The words after "unknown".
    pub fn words(self) -> &'static str {
        match self {
            Self::NotRead => "the host's answer did not say",
            Self::MayHaveExpired => "CI history may have expired",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_790_000_000_000;

    #[test]
    fn an_empty_answer_is_trusted_only_within_the_retention() {
        let public = Retention {
            days: None,
            private: false,
        };
        let private = Retention {
            days: None,
            private: true,
        };
        let read = Retention {
            days: Some(30),
            private: true,
        };
        assert_eq!((public.days(), private.days(), read.days()), (90, 1, 30));
        assert!(!public.may_have_expired(Some(NOW - 89 * DAY_MS), NOW));
        assert!(public.may_have_expired(Some(NOW - 90 * DAY_MS), NOW));
        assert!(private.may_have_expired(Some(NOW - 2 * DAY_MS), NOW));
        assert!(!read.may_have_expired(Some(NOW - 29 * DAY_MS), NOW));
        assert!(
            read.may_have_expired(None, NOW),
            "an unknown time may be old"
        );
    }
}
