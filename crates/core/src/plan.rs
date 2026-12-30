//! Writes bound to their dry run (NEX-45). A dry run prints a plan ID;
//! the write needs `--confirm <plan_id>` and goes out only when the plan
//! it would send now has the same ID. `--confirm` alone stops accidents,
//! not a hijacked agent, which can type it; a plan ID ties the write to
//! what the dry run showed (the user, or a harness rule, read it).
//!
//! The ID is `p1.<head>.<hash>`: the first 12 characters of the PR's head
//! and a hash of the account and everything the write sends, so a mismatch can say
//! whether the head moved or the write changed. It is no secret and no
//! signature: anyone can run the dry run again.

use gic_proto::AccountId;

use crate::{Error, Result};

/// The account a plan is of, as a part of its hash (#645): the host and
/// the user's database ID, which a renamed login keeps. A dry run as one
/// account never confirms a write as another.
pub(crate) fn account(id: &AccountId) -> String {
    format!("as {} {}", id.host, id.user_db_id)
}

/// FNV-1a over the parts, each ended by a NUL: stable across builds and
/// platforms (unlike `DefaultHasher`).
pub(crate) fn fnv(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.bytes().chain(std::iter::once(0)) {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The plan ID of a write on a PR whose head is `head`.
pub fn id(head: &str, parts: &[&str]) -> String {
    let short: String = head.chars().take(12).collect();
    format!("p1.{short}.{:016x}", fnv(parts))
}

/// `Ok` when `given` is the plan the write would send now; else
/// `plan_stale`, saying whether the head moved or the write changed.
pub fn check(given: &str, now: &str) -> Result<()> {
    if given == now {
        return Ok(());
    }
    let head = |id: &str| {
        id.strip_prefix("p1.")
            .and_then(|r| r.split('.').next())
            .map(str::to_owned)
    };
    let why = match (head(given), head(now)) {
        (None, _) => format!(
            "`{}` is not a plan ID of a dry run",
            crate::text::clean(given)
        ),
        (Some(a), Some(b)) if a != b => {
            format!("the PR's head moved since the dry run ({a}..{b})")
        }
        _ => "what the write would send changed since the dry run, or the dry run was as \
              another account"
            .into(),
    };
    Err(Error::PlanStale(format!("{why}; nothing was sent")))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ID is stable (a dry run in one process, the write in another)
    /// and changes with the head or any part.
    #[test]
    fn a_plan_id_is_stable_and_names_the_head() {
        let head = "0123456789abcdef0123";
        let a = id(head, &["approve", "PR_1", ""]);
        assert_eq!(a, id(head, &["approve", "PR_1", ""]));
        assert!(a.starts_with("p1.0123456789ab."), "{a}");
        assert_eq!(a.len(), "p1.".len() + 12 + 1 + 16);
        // A pinned value (FNV-1a of "x" and a NUL, checked outside Rust): the hash
        // must not change between releases.
        assert_eq!(id("abc", &["x"]), "p1.abc.08f0d807b58d20e5");
        assert_ne!(a, id(head, &["approve", "PR_2", ""]));
        assert_ne!(
            id(head, &["a", "bc"]),
            id(head, &["ab", "c"]),
            "parts are kept apart"
        );
        assert_ne!(a, id("fedcba9876543210", &["approve", "PR_1", ""]));
    }

    #[test]
    fn a_stale_plan_says_why_and_sends_nothing() {
        let now = id("bbbbbbbbbbbbbbbb", &["x"]);
        assert!(check(&now, &now).is_ok());
        let moved = check(&id("aaaaaaaaaaaaaaaa", &["x"]), &now).unwrap_err();
        assert_eq!(moved.code(), crate::ErrorCode::PlanStale);
        assert!(moved.to_string().contains("head moved"), "{moved}");
        let changed = check(&id("bbbbbbbbbbbbbbbb", &["y"]), &now).unwrap_err();
        assert!(changed.to_string().contains("changed"), "{changed}");
        let junk = check("yes", &now).unwrap_err();
        assert!(junk.to_string().contains("not a plan ID"), "{junk}");
    }
}
