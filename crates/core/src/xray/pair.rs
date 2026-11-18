//! `xray compare <PR> <A> <B>` (NEX-345): the two versions a command
//! names, as head oids.
//!
//! Founder decision (2026-11-11): a version is a head oid, or `vN` as a
//! shortcut. A version number is a place in the versions ngt stored: it
//! can name another head after a sync learns a new push fact. So every
//! output prints both head oids, and an agent repeats the exact compare
//! with them. A short oid names a version whose head starts with it.

use crate::xray::versions::Versions;
use crate::{Error, Result};

/// The shortest oid a command takes, as git's default abbreviation.
pub const SHORT_OID: usize = 7;

/// One version as the command line names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Named {
    /// `vN`: the version numbered N.
    Number(u32),
    /// A head oid, whole (40 or 64 hex) or the start of one.
    Oid(String),
}

impl Named {
    /// `v3`, `de5cbc7` or a whole oid. Anything else is a usage error.
    pub fn parse(text: &str) -> Result<Self> {
        let text = text.trim();
        if let Some(n) = text.strip_prefix('v') {
            let digits =
                !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && !n.starts_with('0');
            return n
                .parse::<u32>()
                .ok()
                .filter(|_| digits)
                .map(Self::Number)
                .ok_or_else(|| bad(text));
        }
        let hex = text.bytes().all(|b| b.is_ascii_hexdigit());
        if hex && (SHORT_OID..=64).contains(&text.len()) {
            return Ok(Self::Oid(text.to_ascii_lowercase()));
        }
        Err(bad(text))
    }

    /// As the user can type it again: `v3`, or the oid.
    pub fn word(&self) -> String {
        match self {
            Self::Number(n) => format!("v{n}"),
            Self::Oid(o) => o.clone(),
        }
    }
}

fn bad(text: &str) -> Error {
    Error::Usage(format!(
        "`{}` is not a version: use vN (such as v3) or a head commit's oid ({SHORT_OID} to 40 hex \
         characters)",
        crate::text::clean(text)
    ))
}

/// One side of a compare: its head, and the version it is when ngt
/// knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub head: String,
    /// Its place in the versions; `None`: no stored version has this
    /// head.
    pub place: Option<usize>,
    /// Its number; `None`: not a numbered version.
    pub number: Option<u32>,
}

/// The versions' numbers, for an error: `v1 to v4`, or none.
fn known(versions: &Versions) -> String {
    let numbers: Vec<u32> = versions.versions.iter().filter_map(|v| v.number).collect();
    match (numbers.first(), numbers.last()) {
        (Some(first), Some(last)) if first == last => format!("v{first}"),
        (Some(first), Some(last)) => format!("v{first} to v{last}"),
        _ => "no numbered version".to_owned(),
    }
}

/// A version not among the stored ones: not in the cache before a sync,
/// not on GitHub after one.
fn missing(what: String, synced: bool) -> Error {
    if synced {
        Error::NotFound { what }
    } else {
        Error::not_cached(what)
    }
}

/// The head `named` picks in `versions` (`None`: the PR's versions are
/// not stored). `synced`: the versions were read from GitHub in this
/// run, so a version they do not hold is not on GitHub either.
pub fn pick(named: &Named, versions: Option<&Versions>, synced: bool) -> Result<Picked> {
    let at = |place: usize, v: &crate::xray::versions::Version, head: &str| Picked {
        head: head.to_owned(),
        place: Some(place),
        number: v.number,
    };
    match named {
        Named::Number(n) => {
            let Some(versions) = versions else {
                return Err(missing(
                    "this PR's versions are not in the local cache".into(),
                    synced,
                ));
            };
            let Some((place, v)) = versions
                .versions
                .iter()
                .enumerate()
                .find(|(_, v)| v.number == Some(*n))
            else {
                return Err(missing(
                    format!(
                        "v{n} is not a version of this PR that ngt knows ({})",
                        known(versions)
                    ),
                    synced,
                ));
            };
            match &v.head {
                Some(head) => Ok(at(place, v, head)),
                None => Err(Error::NotFound {
                    what: format!("v{n}'s head on GitHub (collected after a force push)"),
                }),
            }
        }
        // A whole oid is a commit: a compare takes it even when no stored
        // version has it as its head.
        Named::Oid(oid) if crate::xray::compare::is_oid(oid) => {
            let found = versions.and_then(|vs| {
                vs.versions
                    .iter()
                    .enumerate()
                    .find(|(_, v)| v.head.as_deref() == Some(oid.as_str()))
            });
            Ok(match found {
                Some((place, v)) => at(place, v, oid),
                None => Picked {
                    head: oid.clone(),
                    place: None,
                    number: None,
                },
            })
        }
        Named::Oid(short) => {
            let Some(versions) = versions else {
                return Err(missing(
                    format!(
                        "this PR's versions are not in the local cache, so `{short}` names no head"
                    ),
                    synced,
                ));
            };
            let mut found = versions.versions.iter().enumerate().filter_map(|(i, v)| {
                v.head
                    .as_deref()
                    .filter(|h| h.starts_with(short.as_str()))
                    .map(|h| (i, v, h))
            });
            match (found.next(), found.next()) {
                (Some((place, v, head)), None) => Ok(at(place, v, head)),
                (Some(_), Some(_)) => Err(Error::Usage(format!(
                    "`{short}` starts the heads of more than one version: give more of the oid"
                ))),
                (None, _) => Err(missing(
                    format!(
                        "no version of this PR that ngt knows has a head that starts with `{short}`"
                    ),
                    synced,
                )),
            }
        }
    }
}

/// The two sides of a compare, the older first: by their places in the
/// versions when both are versions, else in the order given. The same
/// head twice is a usage error.
pub fn pair(
    a: &Named,
    b: &Named,
    versions: Option<&Versions>,
    synced: bool,
) -> Result<(Picked, Picked)> {
    let (a, b) = (pick(a, versions, synced)?, pick(b, versions, synced)?);
    if a.head == b.head {
        return Err(Error::Usage(
            "the two versions name the same head: a compare needs two".into(),
        ));
    }
    Ok(match (a.place, b.place) {
        (Some(x), Some(y)) if x > y => (b, a),
        _ => (a, b),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::versions::{Boundaries, Commits, Facts, How, Version};

    const V1: &str = "1673ecb45252f38ebbd69fb66c8f9a230c60e6a8";
    const V3: &str = "de5cbc7ac9d5cdc5e1b68c88d7eae39c6b51a46d";
    const GROUP: &str = "1c3c9cff55ab8acfbbe6cbb02a7718f6b4df028d";

    fn version(number: Option<u32>, head: Option<&str>) -> Version {
        Version {
            number,
            after: None,
            how: How::Push,
            head: head.map(str::to_owned),
            headline: None,
            pushed_at_ms: None,
            ended_at_ms: None,
            pusher: None,
            commits: Commits::NotListed,
            ci: None,
            reviews: Vec::new(),
            reviews_complete: true,
            new: None,
            mine: false,
        }
    }

    /// ratatui/ratatui#1997's versions: v2's head collected here, and a
    /// group with no number after v3.
    fn versions() -> Versions {
        Versions {
            versions: vec![
                version(Some(1), Some(V1)),
                version(Some(2), None),
                version(Some(3), Some(V3)),
                version(None, Some(GROUP)),
            ],
            boundaries: Boundaries::PartlyKnown,
            force_pushes: 2,
            unplaced_reviews: Vec::new(),
            facts: Facts {
                base_oid: "2b".repeat(20),
                base_ref: None,
                opened_at_ms: 0,
                events: Vec::new(),
                events_listed: 0,
                events_total: 0,
                reviews: Vec::new(),
                reviews_listed: 0,
                reviews_total: 0,
            },
        }
    }

    #[test]
    fn a_version_is_a_number_or_an_oid() {
        assert_eq!(Named::parse("v3").unwrap(), Named::Number(3));
        assert_eq!(
            Named::parse("DE5CBC7").unwrap(),
            Named::Oid("de5cbc7".into())
        );
        assert_eq!(Named::parse(V3).unwrap(), Named::Oid(V3.into()));
        for bad in [
            "v0",
            "v",
            "v03",
            "v+3",
            "3",
            "de5cbc",
            "head",
            "v3x",
            &"a".repeat(65),
        ] {
            let e = Named::parse(bad).unwrap_err();
            assert_eq!(e.code(), crate::ErrorCode::Usage, "{bad}: {e}");
        }
    }

    #[test]
    fn a_number_or_a_short_oid_picks_a_versions_head() {
        let vs = versions();
        let p = pick(&Named::Number(3), Some(&vs), false).unwrap();
        assert_eq!((p.head.as_str(), p.place, p.number), (V3, Some(2), Some(3)));
        // The group has no number: its oid names it.
        let p = pick(&Named::Oid("1c3c9cf".into()), Some(&vs), false).unwrap();
        assert_eq!((p.head.as_str(), p.place, p.number), (GROUP, Some(3), None));
        // A whole oid that no version has is still a commit to compare.
        let other = "ab".repeat(20);
        let p = pick(&Named::Oid(other.clone()), None, false).unwrap();
        assert_eq!((p.head, p.place, p.number), (other, None, None));
    }

    /// A number ngt does not know: not cached before a sync (the hint
    /// says --sync), not found after one. A collected head is not found.
    #[test]
    fn a_version_ngt_cannot_name_says_why() {
        let vs = versions();
        let e = pick(&Named::Number(9), Some(&vs), false).unwrap_err();
        assert!(matches!(e, Error::NotCached { .. }), "{e:?}");
        assert!(e.to_string().contains("v1 to v3"), "{e}");
        let e = pick(&Named::Number(9), Some(&vs), true).unwrap_err();
        assert!(matches!(e, Error::NotFound { .. }), "{e:?}");
        let e = pick(&Named::Number(2), Some(&vs), false).unwrap_err();
        assert!(matches!(e, Error::NotFound { .. }), "{e:?}");
        assert!(e.to_string().contains("collected"), "{e}");
        let e = pick(&Named::Number(1), None, false).unwrap_err();
        assert!(matches!(e, Error::NotCached { .. }), "{e:?}");
        let e = pick(&Named::Oid("fffffff".into()), Some(&vs), false).unwrap_err();
        assert!(matches!(e, Error::NotCached { .. }), "{e:?}");
    }

    #[test]
    fn the_older_version_comes_first() {
        let vs = versions();
        let (a, b) = pair(
            &Named::Oid("1c3c9cf".into()),
            &Named::Number(3),
            Some(&vs),
            false,
        )
        .unwrap();
        assert_eq!((a.head.as_str(), b.head.as_str()), (V3, GROUP));
        let e = pair(&Named::Number(3), &Named::Oid(V3.into()), Some(&vs), false).unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::Usage, "{e}");
        let shared = Versions {
            versions: vec![
                version(Some(1), Some(V1)),
                version(Some(2), Some("1673ecb0")),
            ],
            ..versions()
        };
        let e = pick(&Named::Oid("1673ecb".into()), Some(&shared), false).unwrap_err();
        assert_eq!(e.code(), crate::ErrorCode::Usage, "{e}");
    }
}
