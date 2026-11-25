//! Where a change stands (NEX-438, ADR 0036, `docs/specs/follow.md`): the
//! one answer that every view, the JSON, the alerts and the log read.
//! Only the types so far: `of` comes with the log.

use crate::journey;
use crate::merge::Blocker;

/// A change's stage and whether it is on its path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub stage: Stage,
    pub track: Track,
    /// How CI on its commit on the default branch ended. It has a meaning
    /// from `Unreleased` on; before, it is `NotKnown`.
    pub ci: MainCi,
    /// When it came to this stage, or left its path. `None`: not known.
    pub since_ms: Option<i64>,
    /// When the oldest fact this rests on was read from the host. `None`:
    /// not read.
    pub as_of_ms: Option<i64>,
    /// A fact is older than its view's stale limit: this is the last
    /// standing, as of this time, with its track and reason. It never
    /// alerts. `None`: not old.
    pub old_ms: Option<i64>,
    /// The first release that holds it: `released` only.
    pub release: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    /// Open, a draft.
    Draft,
    /// Open, not approved or not mergeable yet.
    Review,
    /// In the merge queue, or auto-merge is on.
    Queue,
    /// Merged; CI on its commit has not settled.
    MainCi,
    /// Merged, CI settled, no release holds it.
    Unreleased,
    /// A release holds it (end).
    Released,
    /// Closed without a merge (end).
    Closed,
    /// Merged into a branch that is not the default (end).
    MergedElsewhere,
}

impl Stage {
    pub const ALL: [Self; 8] = [
        Self::Draft,
        Self::Review,
        Self::Queue,
        Self::MainCi,
        Self::Unreleased,
        Self::Released,
        Self::Closed,
        Self::MergedElsewhere,
    ];

    /// The change's path ends here.
    pub fn ended(self) -> bool {
        match self {
            Self::Released | Self::Closed | Self::MergedElsewhere => true,
            Self::Draft | Self::Review | Self::Queue | Self::MainCi | Self::Unreleased => false,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Draft => "draft",
            Self::Review => "review",
            Self::Queue => "queue",
            Self::MainCi => "main_ci",
            Self::Unreleased => "unreleased",
            Self::Released => "released",
            Self::Closed => "closed",
            Self::MergedElsewhere => "merged_elsewhere",
        }
    }
}

/// How CI on main ended for a change. Never a default: what was not read,
/// or is gone, is `NotKnown`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MainCi {
    Passed,
    Failed,
    /// The host says that the commit has no check and no run.
    NoChecks,
    /// Not read, not settled when the release came, or its history is gone.
    NotKnown,
}

impl MainCi {
    pub const ALL: [Self; 4] = [Self::Passed, Self::Failed, Self::NoChecks, Self::NotKnown];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Failed => "failed",
            Self::NoChecks => "no_checks",
            Self::NotKnown => "not_known",
        }
    }
}

/// On its path, off it, or not known. Off needs a stored fact; unknown
/// never alerts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Track {
    On,
    Off(Off),
    Unknown(Unknown),
}

/// Why a change is off its path. The texts are the host's: clean them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Off {
    /// By the PR with this number, when it is known.
    Reverted(Option<u64>),
    /// CI of its commit failed, and the branch was green before.
    MainRedSince,
    /// CI of its commit failed; the state before is not known.
    MainFailing,
    /// With GitHub's reason, when it gave one.
    LeftQueue(Option<String>),
    /// This many checks fail on the head.
    ChecksFail(u64),
    ChangesRequested,
    Conflict,
    /// Auto-merge is on, and this holds it.
    Blocked(Blocker),
}

impl Off {
    /// The `why`, as a fixed code.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Reverted(_) => "reverted",
            Self::MainRedSince => "main_red_since",
            Self::MainFailing => "main_failing",
            Self::LeftQueue(_) => "left_queue",
            Self::ChecksFail(_) => "checks_fail",
            Self::ChangesRequested => "changes_requested",
            Self::Conflict => "conflict",
            Self::Blocked(_) => "blocked",
        }
    }
}

/// Why the track is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unknown {
    NotRead,
    /// As the journey says.
    NotSynced,
    NotLanded,
    Cut,
    /// Hidden from this token.
    Hidden,
    ReleaseNotKnown,
}

impl Unknown {
    /// The `why`, as a fixed code.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRead => journey::Why::NotRead.as_str(),
            Self::NotSynced => journey::Why::NotSynced.as_str(),
            Self::NotLanded => journey::Why::NotLanded.as_str(),
            Self::Cut => journey::Why::Cut.as_str(),
            Self::Hidden => "hidden",
            Self::ReleaseNotKnown => "release_not_known",
        }
    }
}

/// How a change is followed (`docs/specs/follow.md`, section 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Follow {
    /// Mine: followed by itself.
    Auto,
    Chosen,
    Muted,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ends are the spec's.
    #[test]
    fn a_path_ends_at_three_stages() {
        let ends: Vec<_> = Stage::ALL.into_iter().filter(|s| s.ended()).collect();
        assert_eq!(
            ends,
            [Stage::Released, Stage::Closed, Stage::MergedElsewhere]
        );
    }

    /// The codes are the spec's: a view, the JSON and the log share them.
    #[test]
    fn the_codes_are_those_of_the_spec() {
        assert_eq!(
            Stage::ALL.map(Stage::as_str),
            [
                "draft",
                "review",
                "queue",
                "main_ci",
                "unreleased",
                "released",
                "closed",
                "merged_elsewhere"
            ]
        );
        assert_eq!(
            MainCi::ALL.map(MainCi::as_str),
            ["passed", "failed", "no_checks", "not_known"]
        );
        let off = [
            Off::Reverted(None),
            Off::MainRedSince,
            Off::MainFailing,
            Off::LeftQueue(None),
            Off::ChecksFail(1),
            Off::ChangesRequested,
            Off::Conflict,
            Off::Blocked(Blocker::Unexplained),
        ];
        assert_eq!(
            off.map(|why| why.as_str()),
            [
                "reverted",
                "main_red_since",
                "main_failing",
                "left_queue",
                "checks_fail",
                "changes_requested",
                "conflict",
                "blocked"
            ]
        );
        let unknown = [
            Unknown::NotRead,
            Unknown::NotSynced,
            Unknown::NotLanded,
            Unknown::Cut,
            Unknown::Hidden,
            Unknown::ReleaseNotKnown,
        ];
        assert_eq!(
            unknown.map(Unknown::as_str),
            [
                "not_read",
                "not_synced",
                "not_landed",
                "cut",
                "hidden",
                "release_not_known"
            ]
        );
    }
}
