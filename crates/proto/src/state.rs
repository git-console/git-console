//! PR states as stored and shown. Stored strings are part of the cache schema
//! (CHECK constraints) and of JSON output, so they never change.
//!
//! "Not fetched yet" is not a variant: callers keep it as `Option::None` next
//! to a fetch time, so unknown is never shown as a real state.

macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            pub fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $text),+
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                match text {
                    $($text => Some(Self::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

text_enum!(
    /// Lifecycle state. GitHub reports merged PRs as `closed` plus a merge time.
    PrState { Open = "open", Closed = "closed", Merged = "merged" }
);

text_enum!(
    /// GitHub `reviewDecision`. A fetched `None` means the repo requires no review.
    ReviewDecision {
        Approved = "approved",
        ChangesRequested = "changes_requested",
        ReviewRequired = "review_required",
    }
);

text_enum!(
    /// GitHub `statusCheckRollup.state` of the head commit. A fetched `None`
    /// means the commit has no checks.
    CiState {
        Success = "success",
        Failure = "failure",
        Pending = "pending",
        Error = "error",
        Expected = "expected",
    }
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_strings_round_trip() {
        for s in PrState::ALL {
            assert_eq!(PrState::parse(s.as_str()), Some(*s));
        }
        for s in ReviewDecision::ALL {
            assert_eq!(ReviewDecision::parse(s.as_str()), Some(*s));
        }
        for s in CiState::ALL {
            assert_eq!(CiState::parse(s.as_str()), Some(*s));
        }
        assert_eq!(CiState::parse("SUCCESS"), None, "stored form is lower case");
    }
}
