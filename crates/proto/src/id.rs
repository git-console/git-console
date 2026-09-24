//! Stable IDs and readable references.
//!
//! `PrId` text form, frozen at 1.0:
//! - `pr:gh:<repo_db_id>:<number>` on github.com
//! - `pr:gh@<host>:<repo_db_id>:<number>` on GitHub Enterprise
//!
//! The repo database ID and the PR number both survive renames and transfers
//! (checked on a transferred repo, see ADR 0006). Names do not.

use std::fmt;
use std::str::FromStr;

const GITHUB_COM: &str = "github.com";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {what} `{input}`: {reason}")]
pub struct IdError {
    what: &'static str,
    input: String,
    reason: &'static str,
}

fn bad(what: &'static str, input: &str, reason: &'static str) -> IdError {
    IdError {
        what,
        input: input.to_owned(),
        reason,
    }
}

/// A code host, by lower-case domain (and port, if any).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Host(String);

impl Host {
    pub fn github_com() -> Self {
        Self(GITHUB_COM.to_owned())
    }

    pub fn parse(domain: &str) -> Result<Self, IdError> {
        let d = domain.to_ascii_lowercase();
        let ok = !d.is_empty()
            && !d.starts_with(['.', '-', ':'])
            && d.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':'));
        if ok {
            Ok(Self(d))
        } else {
            Err(bad("host", domain, "use a domain such as github.com"))
        }
    }

    pub fn domain(&self) -> &str {
        &self.0
    }

    pub fn is_github_com(&self) -> bool {
        self.0 == GITHUB_COM
    }

    /// `gh` for github.com, `gh@<domain>` otherwise.
    fn id_code(&self) -> String {
        if self.is_github_com() {
            "gh".to_owned()
        } else {
            format!("gh@{}", self.0)
        }
    }
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One account on one host. Keys the cache file (ADR 0010).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AccountId {
    pub host: Host,
    pub user_db_id: u64,
}

/// The frozen, stable ID of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PrId {
    pub host: Host,
    pub repo_db_id: u64,
    pub number: u64,
}

impl fmt::Display for PrId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "pr:{}:{}:{}",
            self.host.id_code(),
            self.repo_db_id,
            self.number
        )
    }
}

impl FromStr for PrId {
    type Err = IdError;

    fn from_str(s: &str) -> Result<Self, IdError> {
        let err = |reason| bad("pull request ID", s, reason);
        let rest = s
            .strip_prefix("pr:")
            .ok_or_else(|| err("must start with `pr:`"))?;
        // The host may contain `:` (a port), so split the two numbers off the end.
        let (rest, number) = rest.rsplit_once(':').ok_or_else(|| err("missing number"))?;
        let (code, repo) = rest
            .rsplit_once(':')
            .ok_or_else(|| err("missing repo ID"))?;
        let host = match code {
            "gh" => Host::github_com(),
            _ => {
                let domain = code
                    .strip_prefix("gh@")
                    .ok_or_else(|| err("host must be `gh` or `gh@<domain>`"))?;
                let host = Host::parse(domain).map_err(|_| err("invalid host"))?;
                if host.is_github_com() {
                    return Err(err("github.com is written as `gh`"));
                }
                host
            }
        };
        Ok(Self {
            host,
            repo_db_id: canonical_number(repo)
                .ok_or_else(|| err("repo ID must be a positive number"))?,
            number: canonical_number(number)
                .ok_or_else(|| err("number must be a positive number"))?,
        })
    }
}

/// Digits only, no sign, no leading zero, not zero. One text per value, so
/// every accepted ID round-trips to the same string.
fn canonical_number(s: &str) -> Option<u64> {
    if s.is_empty() || s.starts_with('0') || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// A readable reference: `owner/repo#123`, with `host/` in front off github.com.
/// For display and input only; it changes when a repo is renamed (ADR 0006).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRef {
    pub host: Host,
    pub full_name: String,
    pub number: u64,
}

impl fmt::Display for PrRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.host.is_github_com() {
            write!(f, "{}#{}", self.full_name, self.number)
        } else {
            write!(f, "{}/{}#{}", self.host, self.full_name, self.number)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(host: &str, repo: u64, number: u64) -> PrId {
        PrId {
            host: Host::parse(host).unwrap(),
            repo_db_id: repo,
            number,
        }
    }

    #[test]
    fn ids_have_one_frozen_text_form() {
        assert_eq!(
            id("github.com", 20580498, 1234).to_string(),
            "pr:gh:20580498:1234"
        );
        assert_eq!(
            id("GHE.corp:8443", 7, 9).to_string(),
            "pr:gh@ghe.corp:8443:7:9"
        );
    }

    #[test]
    fn every_id_round_trips() {
        for pr in [
            id("github.com", 1, 1),
            id("github.com", u64::MAX, u64::MAX),
            id("ghe.corp", 42, 7),
            id("ghe.corp:8443", 42, 7),
        ] {
            let text = pr.to_string();
            assert_eq!(text.parse::<PrId>().unwrap(), pr, "{text}");
        }
    }

    #[test]
    fn non_canonical_or_malformed_ids_are_rejected() {
        for bad in [
            "",
            "pr:gh:1",
            "pr:gh:01:2",
            "pr:gh:1:0",
            "pr:gh:-1:2",
            "pr:gh:+1:2",
            "pr:gh:1:2:3",
            "issue:gh:1:2",
            "pr:gl:1:2",
            "pr:gh@github.com:1:2",
            "pr:gh@:1:2",
            "pr:gh@bad/host:1:2",
            "pr:gh:18446744073709551616:1",
        ] {
            assert!(bad.parse::<PrId>().is_err(), "{bad}");
        }
    }

    #[test]
    fn refs_read_like_github() {
        let r = PrRef {
            host: Host::github_com(),
            full_name: "cli/cli".into(),
            number: 42,
        };
        assert_eq!(r.to_string(), "cli/cli#42");
        let r = PrRef {
            host: Host::parse("ghe.corp").unwrap(),
            ..r
        };
        assert_eq!(r.to_string(), "ghe.corp/cli/cli#42");
    }
}
