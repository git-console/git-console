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
    /// An issue's state (ADR 0034). Why it closed is GitHub's
    /// `stateReason`, kept verbatim next to it.
    IssueState { Open = "open", Closed = "closed" }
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

text_enum!(
    /// GitHub `mergeable`: whether the head merges into the base without
    /// conflicts (NEX-160). `Unknown` is GitHub's own answer: it is still
    /// checking (it computes this lazily). A value gic has not read is
    /// `Option::None`, never `Unknown`.
    Mergeable {
        Mergeable = "mergeable",
        Conflicting = "conflicting",
        Unknown = "unknown",
    }
);

text_enum!(
    /// Who wrote a PR, a review or a comment, as the host types the
    /// account (NEX-237): GitHub's `__typename`. `User` and `Mannequin`
    /// (an imported user) are `User`; `Bot` (an app, such as Copilot or
    /// Dependabot) is `Bot`. `Unknown`: no account given, a type new to
    /// gic, or not asked. Never read from a login, a name or a text. A
    /// deleted account is GitHub's `ghost` user: a user.
    AuthorKind {
        User = "user",
        Bot = "bot",
        Unknown = "unknown",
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
        for s in Mergeable::ALL {
            assert_eq!(Mergeable::parse(s.as_str()), Some(*s));
        }
        for s in AuthorKind::ALL {
            assert_eq!(AuthorKind::parse(s.as_str()), Some(*s));
        }
        for s in IssueState::ALL {
            assert_eq!(IssueState::parse(s.as_str()), Some(*s));
        }
        assert_eq!(CiState::parse("SUCCESS"), None, "stored form is lower case");
    }
}
