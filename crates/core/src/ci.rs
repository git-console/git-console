//! How long a host keeps CI history, and what an empty answer means then
//! (NEX-75). From 2026-10-01 GitHub deletes checks, runs and statuses
//! older than a repo's retention (default 90 days; any repo, public or
//! private, can set down to 1 day). After that, "no checks" for an old
//! commit is not a fact: the history may be gone. ngt says "unknown".

/// A day, in ms.
pub const DAY_MS: i64 = 86_400_000;

/// A repo's retention as far as ngt knows it. The default: not read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Retention {
    /// Read from the host; `None` when it could not be read.
    pub days: Option<u32>,
}

impl Retention {
    /// The days to trust an empty answer for. Unread: 1, the minimum a
    /// repo can set (NEX-104). A non-member cannot read a public repo's
    /// setting, and 90 is its maximum, not a floor.
    pub fn days(self) -> u32 {
        self.days.unwrap_or(1)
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
        let unread = Retention { days: None };
        let one = Retention { days: Some(1) };
        let read = Retention { days: Some(30) };
        assert_eq!((unread.days(), one.days(), read.days()), (1, 1, 30));
        // Unread, public or private: only the minimum is sure (NEX-104).
        assert!(!unread.may_have_expired(Some(NOW - DAY_MS + 1), NOW));
        assert!(unread.may_have_expired(Some(NOW - DAY_MS), NOW));
        assert!(unread.may_have_expired(Some(NOW - 2 * DAY_MS), NOW));
        assert!(one.may_have_expired(Some(NOW - 2 * DAY_MS), NOW));
        assert!(!read.may_have_expired(Some(NOW - 29 * DAY_MS), NOW));
        assert!(read.may_have_expired(Some(NOW - 30 * DAY_MS), NOW));
        assert!(
            read.may_have_expired(None, NOW),
            "an unknown time may be old"
        );
    }
}

/// The part of a finished job's log that was read (NEX-31): the whole log,
/// or its last bytes when it is larger than the window. The text is host
/// text: clean it before it is drawn or printed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLog {
    pub bytes: Vec<u8>,
    /// The whole log's size.
    pub total: u64,
    /// Where `bytes` start in the whole log: 0 when it is all there.
    pub start: u64,
}
