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
    /// Parse `login@host`. Both parts must be non-empty; the host is lower-cased.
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
        Ok(Self {
            login: login.to_owned(),
            host: host.to_ascii_lowercase(),
        })
    }

    /// `--account` wins; else `NGT_ACCOUNT`; else none (use gh's active account).
    pub fn from_flag_or_env(flag: Option<&str>, env: Option<&str>) -> Result<Option<Self>> {
        flag.or(env)
            .filter(|s| !s.is_empty())
            .map(Self::parse)
            .transpose()
    }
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
    fn flag_beats_env() {
        let s = Selector::from_flag_or_env(Some("a@h.com"), Some("b@h.com")).unwrap();
        assert_eq!(s.unwrap().login, "a");
        let s = Selector::from_flag_or_env(None, Some("b@h.com")).unwrap();
        assert_eq!(s.unwrap().login, "b");
        assert_eq!(Selector::from_flag_or_env(None, Some("")).unwrap(), None);
    }
}
