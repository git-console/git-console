//! Which account a command runs as (ADR 0010).
//!
//! A selector names an account as `login@host`. It is resolved to a numeric
//! user ID later, by the provider. The account is explicit context: there is
//! no global "current account".

use std::fmt;

use crate::{Error, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selector {
    pub login: String,
    pub host: String,
}

impl Selector {
    /// Parse `login@host`. Both parts must be non-empty; the host is
    /// lower-cased, and a subdomain of github.com is github.com, as gh has
    /// it and as `GH_HOST` does ([`gh_host`]).
    pub fn parse(text: &str) -> Result<Self> {
        let bad = || {
            Error::Usage(format!(
                "invalid account `{text}`: use login@host, for example octocat@github.com"
            ))
        };
        let (login, host) = text.rsplit_once('@').ok_or_else(bad)?;
        let valid_host = !host.is_empty()
            && host
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':');
        let valid_login = !login.is_empty() && !login.contains(char::is_whitespace);
        if !valid_login || !valid_host {
            return Err(bad());
        }
        let mut host = host.to_ascii_lowercase();
        if host.ends_with(".github.com") {
            host = "github.com".into();
        }
        Ok(Self {
            login: login.to_owned(),
            host,
        })
    }

    /// `--account` wins; else `GIC_ACCOUNT`; else none (use gh's active account).
    pub fn from_flag_or_env(flag: Option<&str>, env: Option<&str>) -> Result<Option<Self>> {
        flag.or(env)
            .filter(|s| !s.is_empty())
            .map(Self::parse)
            .transpose()
    }
}

/// `GH_HOST` (NEX-245): the host to use when no account is named, as gh
/// reads it (go-gh `auth.DefaultHost`). It wins over the last session's
/// host. Unset or empty: none. A subdomain of github.com is github.com, as
/// gh normalizes it. A value that is no host is a usage error that names
/// the variable.
pub fn gh_host(value: Option<&str>) -> Result<Option<gic_proto::Host>> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let host = gic_proto::Host::parse(value).map_err(|_| {
        Error::Usage(format!(
            "GH_HOST `{value}` is not a host: use a domain such as github.com or \
             ghe.example.com, or unset it"
        ))
    })?;
    if host.domain().ends_with(".github.com") {
        return Ok(Some(gic_proto::Host::github_com()));
    }
    Ok(Some(host))
}

impl fmt::Display for Selector {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}@{}", self.login, self.host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_normalizes() {
        let s = Selector::parse("octocat@GitHub.com").unwrap();
        assert_eq!(
            (s.login.as_str(), s.host.as_str()),
            ("octocat", "github.com")
        );
        assert_eq!(s.to_string(), "octocat@github.com");
        // As gh does, and never another domain (#1022).
        for (text, host) in [
            ("me@api.GitHub.com", "github.com"),
            ("me@mygithub.com", "mygithub.com"),
            ("me@github.com.example.com", "github.com.example.com"),
        ] {
            assert_eq!(Selector::parse(text).unwrap().host, host);
        }
        // GitHub Enterprise with a port.
        assert!(Selector::parse("me@ghe.corp:8443").is_ok());
    }

    #[test]
    fn rejects_malformed() {
        for bad in [
            "octocat",
            "@github.com",
            "octocat@",
            "a b@github.com",
            "x@host/path",
        ] {
            assert!(Selector::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn gh_host_reads_a_host_as_gh_does() {
        let host = |v| gh_host(v).unwrap().map(|h| h.domain().to_owned());
        assert_eq!(host(None), None);
        assert_eq!(host(Some(" ")), None);
        assert_eq!(
            host(Some("GHE.Corp.example")).as_deref(),
            Some("ghe.corp.example")
        );
        assert_eq!(host(Some("api.github.com")).as_deref(), Some("github.com"));
        assert_eq!(host(Some("acme.ghe.com")).as_deref(), Some("acme.ghe.com"));
        let err = gh_host(Some("https://ghe.corp/")).unwrap_err();
        assert_eq!(err.code(), crate::ErrorCode::Usage);
        assert!(err.to_string().contains("GH_HOST"), "{err}");
    }

    #[test]
    fn flag_beats_env() {
        let s = Selector::from_flag_or_env(Some("a@h.com"), Some("b@h.com")).unwrap();
        assert_eq!(s.unwrap().login, "a");
        let s = Selector::from_flag_or_env(None, Some("b@h.com")).unwrap();
        assert_eq!(s.unwrap().login, "b");
        assert_eq!(Selector::from_flag_or_env(None, Some("")).unwrap(), None);
    }
}
