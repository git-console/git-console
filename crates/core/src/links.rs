//! Open PRs that link the same issue (NEX-261, founder 2026-11-02): a
//! `:next` row whose issue other open PRs also close may be a duplicate.
//! GitHub's `closingIssuesReferences` gives a PR's issues (a closing
//! keyword or a manual link), and each issue's
//! `closedByPullRequestsReferences` the PRs that close it: in any repo,
//! by anyone, also PRs outside my queue.
//!
//! Live on cli/cli (2026-11-02): `includeClosedPrs: false` still gives
//! merged PRs, and `totalCount` counts them. So only open PRs are kept,
//! and a group's count is the open PRs read, never GitHub's total.

use ngt_proto::{AuthorKind, CiState, ReviewDecision};

use crate::{Error, Result};

/// A PR's issues read, at most.
pub const ISSUES_READ: usize = 3;
/// PRs read for each issue, at most: open, merged or closed.
pub const PRS_READ: usize = 10;

/// The issues one PR closes, as the host said at one read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Links {
    pub issues: Vec<Issue>,
    /// The PR closes more issues than were read.
    pub more_issues: bool,
}

impl Links {
    /// The issues that more than one open PR closes, in the host's order.
    pub fn groups(&self) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(|i| i.is_group())
    }
}

/// One issue and the open PRs that close it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    /// `owner/name`, host text.
    pub repo: String,
    pub number: u64,
    /// The open PRs read, in the host's order.
    pub prs: Vec<LinkingPr>,
    /// More PRs close it than were read: the open ones can be more.
    pub more: bool,
}

impl Issue {
    /// More than one open PR closes it.
    pub fn is_group(&self) -> bool {
        self.prs.len() > 1
    }

    /// Its open PRs by bots, when every PR that closes it was read;
    /// `None` otherwise, or when a kind is not known.
    pub fn bots(&self) -> Option<usize> {
        if self.more
            || self
                .prs
                .iter()
                .any(|p| p.author_kind == AuthorKind::Unknown)
        {
            return None;
        }
        Some(
            self.prs
                .iter()
                .filter(|p| p.author_kind == AuthorKind::Bot)
                .count(),
        )
    }
}

/// One open PR that closes an issue. Title and logins are host text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkingPr {
    pub node_id: String,
    /// `owner/name`.
    pub repo: String,
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub author_kind: AuthorKind,
    pub draft: bool,
    pub created_at_ms: i64,
    /// GitHub's review decision; `None` inside: none (no review
    /// required). Outer `None`: a word new to ngt, not known.
    pub review: Option<Option<ReviewDecision>>,
    /// GitHub's rollup of the head's checks at the read; `None` inside: no
    /// checks. Outer `None`: not read, or a word new to ngt. To show it:
    /// `ci_now`.
    pub ci: Option<Option<CiState>>,
    /// The CI of the PR's own row, read at or after the links (#714), or
    /// its approval check of `head_oid` that found `ci` (#766). Not stored
    /// with them: only `:next`'s read fills it.
    pub row: Option<crate::ci::HeadCi>,
    /// The PR's head commit, from the same answer as `ci` (#766). `None`:
    /// not read (links stored before it was asked).
    pub head_oid: Option<String>,
}

impl LinkingPr {
    /// The CI to show (#714).
    pub fn ci_now(&self, now_ms: i64) -> crate::ci::CiNow {
        crate::ci::linked(self.ci, self.row.as_ref(), now_ms)
    }
}

/// A commit ID: 40 or 64 lower-case hex digits.
fn is_oid(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// `links` as the cache stores it: a JSON object.
pub(crate) fn to_stored(links: &Links) -> String {
    let pr = |p: &LinkingPr| {
        serde_json::json!({
            "id": p.node_id,
            "repo": p.repo,
            "number": p.number,
            "title": p.title,
            "author": p.author,
            "kind": p.author_kind.as_str(),
            "draft": p.draft,
            "created": p.created_at_ms,
            "review_known": p.review.is_some(),
            "review": p.review.flatten().map(ReviewDecision::as_str),
            "ci_known": p.ci.is_some(),
            "ci": p.ci.flatten().map(CiState::as_str),
            "head": p.head_oid,
        })
    };
    let issues: Vec<serde_json::Value> = links
        .issues
        .iter()
        .map(|i| {
            serde_json::json!({
                "repo": i.repo,
                "number": i.number,
                "more": i.more,
                "prs": i.prs.iter().map(pr).collect::<Vec<_>>(),
            })
        })
        .collect();
    serde_json::json!({ "more": links.more_issues, "issues": issues }).to_string()
}

/// `links` from the cache's JSON. Strict: a row ngt cannot read fails,
/// never half read.
pub(crate) fn from_stored(text: &str) -> Result<Links> {
    let bad = || Error::Internal("cache holds an invalid issue links row".into());
    let v: serde_json::Value = serde_json::from_str(text).map_err(|_| bad())?;
    let text_of = |v: &serde_json::Value, k: &str| -> Result<String> {
        v[k].as_str().map(str::to_owned).ok_or_else(bad)
    };
    let number_of = |v: &serde_json::Value, k: &str| v[k].as_u64().ok_or_else(bad);
    let flag_of = |v: &serde_json::Value, k: &str| v[k].as_bool().ok_or_else(bad);
    let known = |v: &serde_json::Value, k: &str, parse: fn(&str) -> bool| -> Result<bool> {
        match &v[k] {
            serde_json::Value::Null => Ok(true),
            serde_json::Value::String(s) if parse(s) => Ok(true),
            _ => Err(bad()),
        }
    };
    let pr = |p: &serde_json::Value| -> Result<LinkingPr> {
        known(p, "review", |s| ReviewDecision::parse(s).is_some())?;
        known(p, "ci", |s| CiState::parse(s).is_some())?;
        let review = flag_of(p, "review_known")?
            .then(|| p["review"].as_str().and_then(ReviewDecision::parse));
        let ci = flag_of(p, "ci_known")?.then(|| p["ci"].as_str().and_then(CiState::parse));
        Ok(LinkingPr {
            node_id: text_of(p, "id")?,
            repo: text_of(p, "repo")?,
            number: number_of(p, "number")?,
            title: text_of(p, "title")?,
            author: match &p["author"] {
                serde_json::Value::Null => None,
                a => Some(a.as_str().ok_or_else(bad)?.to_owned()),
            },
            author_kind: AuthorKind::parse(&text_of(p, "kind")?).ok_or_else(bad)?,
            draft: flag_of(p, "draft")?,
            created_at_ms: p["created"].as_i64().ok_or_else(bad)?,
            review,
            ci,
            row: None,
            // Absent in links stored before #766: not read.
            head_oid: match &p["head"] {
                serde_json::Value::Null => None,
                h => Some(h.as_str().filter(|h| is_oid(h)).ok_or_else(bad)?.to_owned()),
            },
        })
    };
    let issues = v["issues"]
        .as_array()
        .ok_or_else(bad)?
        .iter()
        .map(|i| {
            Ok(Issue {
                repo: text_of(i, "repo")?,
                number: number_of(i, "number")?,
                more: flag_of(i, "more")?,
                prs: i["prs"]
                    .as_array()
                    .ok_or_else(bad)?
                    .iter()
                    .map(pr)
                    .collect::<Result<_>>()?,
            })
        })
        .collect::<Result<_>>()?;
    Ok(Links {
        issues,
        more_issues: flag_of(&v, "more")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64, kind: AuthorKind) -> LinkingPr {
        LinkingPr {
            node_id: format!("PR_{number}"),
            repo: "cli/cli".into(),
            number,
            title: format!("Fix {number}"),
            author: Some("someone".into()),
            author_kind: kind,
            draft: number.is_multiple_of(2),
            created_at_ms: 1_700_000_000_000 + number as i64,
            review: Some(Some(ReviewDecision::ReviewRequired)),
            ci: Some(None),
            row: None,
            head_oid: Some(format!("{number:040x}")),
        }
    }

    /// What is stored reads back the same, with every kind of "not
    /// known" kept apart from "none".
    #[test]
    fn links_round_trip() {
        let mut odd = pr(3, AuthorKind::Unknown);
        odd.author = None;
        odd.review = None;
        odd.ci = Some(Some(CiState::Failure));
        let mut unread = pr(4, AuthorKind::Bot);
        unread.review = Some(None);
        unread.ci = None;
        // No head read (#766): none, not a guess.
        unread.head_oid = None;
        let links = Links {
            issues: vec![
                Issue {
                    repo: "cli/cli".into(),
                    number: 11247,
                    prs: vec![pr(1, AuthorKind::User), odd, unread],
                    more: true,
                },
                Issue {
                    repo: "cli/go-gh".into(),
                    number: 7,
                    prs: vec![],
                    more: false,
                },
            ],
            more_issues: true,
        };
        assert_eq!(from_stored(&to_stored(&links)).unwrap(), links);
        // Links stored before #766 have no `head`: not read. A head that
        // is no commit ID is a row ngt cannot read.
        let text = to_stored(&links);
        let old = text.replace(&format!(r#","head":"{:040x}""#, 1), "");
        assert_ne!(old, text);
        let read = from_stored(&old).unwrap();
        assert_eq!(read.issues[0].prs[0].head_oid, None);
        let odd = text.replace(&format!("{:040x}", 1), "ABC");
        assert!(from_stored(&odd).is_err());
    }

    /// A stored word ngt does not know fails the read: never shown as
    /// "none".
    #[test]
    fn an_unknown_stored_word_fails() {
        let links = Links {
            issues: vec![Issue {
                repo: "cli/cli".into(),
                number: 1,
                prs: vec![pr(1, AuthorKind::User)],
                more: false,
            }],
            more_issues: false,
        };
        let text = to_stored(&links).replace("review_required", "maybe");
        assert!(from_stored(&text).is_err());
    }

    /// A group is two open PRs or more. Bots are counted only when every
    /// PR was read and each one's kind is known.
    #[test]
    fn groups_and_bots() {
        let mut issue = Issue {
            repo: "cli/cli".into(),
            number: 1,
            prs: vec![pr(1, AuthorKind::User)],
            more: false,
        };
        assert!(!issue.is_group());
        issue.prs.push(pr(2, AuthorKind::Bot));
        assert!(issue.is_group());
        assert_eq!(issue.bots(), Some(1));
        issue.more = true;
        assert_eq!(issue.bots(), None);
        issue.more = false;
        issue.prs.push(pr(3, AuthorKind::Unknown));
        assert_eq!(issue.bots(), None);
    }
}
