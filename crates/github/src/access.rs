//! Answers where an organization keeps its data from this token (NEX-63):
//! SAML single sign-on, OAuth-app access restrictions, and an IP allow
//! list. The `gh` token is an OAuth app's, so all happen to real users.
//! Each gets its cause and what to do, not a bare "HTTP 403".
//!
//! GitHub's shapes (docs, cli/cli#5587, cli/cli#507):
//! - SSO: header `X-GitHub-SSO: required; url=<authorize URL>` (the link
//!   works for one hour). GraphQL answers HTTP 200 with a `null` per
//!   blocked node and an error `type: FORBIDDEN`, `extensions.saml_failure`.
//! - OAuth restriction: no header; REST 403 or GraphQL FORBIDDEN, message
//!   "Although you appear to have the correct authorization credentials,
//!   the `<org>` organization has enabled OAuth App access restrictions…".
//! - IP allow list: GraphQL FORBIDDEN, `extensions.ip_allow_list_failure`,
//!   message "Although you appear to have the correct authorization
//!   credentials, the `<org>` organization has an IP allow list enabled,
//!   and your IP address is not permitted to access this resource." (live,
//!   2026-12-31).

use gic_core::Error;
use gic_core::error::ORG_DENIAL;
use gic_core::provider::Hidden;
use gic_proto::Host;
use reqwest::header::HeaderMap;

/// Why the host kept data from this token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denied {
    Sso { url: Option<String> },
    OAuthApp { org: Option<String> },
    IpAllowList { org: Option<String> },
}

const OAUTH_MARK: &str = "OAuth App access restrictions";
const IP_MARK: &str = "has an IP allow list enabled";

/// A GraphQL error, or a REST 403 message, that is one of the three.
pub fn denied(
    kind: Option<&str>,
    saml_failure: bool,
    message: &str,
    headers: &HeaderMap,
    host: &Host,
) -> Option<Denied> {
    if message.contains(OAUTH_MARK) {
        return Some(Denied::OAuthApp {
            org: org_named(message),
        });
    }
    if message.contains(IP_MARK) {
        return Some(Denied::IpAllowList {
            org: org_named(message),
        });
    }
    let sso = saml_failure
        || message.contains("SAML enforcement")
        || (kind == Some("FORBIDDEN") && headers.contains_key("x-github-sso"));
    sso.then(|| Denied::Sso {
        url: sso_url(headers, host),
    })
}

/// The authorize link of `X-GitHub-SSO: required; url=…`, if it is a
/// plain https link on this host. Shown to the user, never opened.
fn sso_url(headers: &HeaderMap, host: &Host) -> Option<String> {
    let value = headers.get("x-github-sso")?.to_str().ok()?;
    let url = value
        .split(';')
        .map(str::trim)
        .find_map(|part| part.strip_prefix("url="))?;
    let ok = url.starts_with(&format!("https://{host}/"))
        && url.len() <= 500
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && !b"\"'<>\\`{}|^".contains(&b));
    ok.then(|| url.to_owned())
}

/// The organization in "the `<org>` organization has …", if it is a valid
/// organization name.
fn org_named(message: &str) -> Option<String> {
    let (_, rest) = message.split_once('`')?;
    let (org, _) = rest.split_once('`')?;
    let ok = !org.is_empty()
        && org.len() <= 39
        && org.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| org.to_owned())
}

impl Denied {
    /// What happened and what to do, for the status line and the doctor.
    /// The first part reaches the log (`Error::log_text`): only our own
    /// words there; the org and the link go in the second.
    pub fn words(&self, host: &Host) -> (String, String) {
        match self {
            Self::Sso { url } => (
                format!("{ORG_DENIAL}on {host} requires SAML single sign-on for this token"),
                match url {
                    Some(u) => format!(
                        "Authorize the token in the browser (the link works for 1 hour): {u}"
                    ),
                    None => {
                        "Run `gh auth refresh`, then authorize the organization in the browser."
                            .into()
                    }
                },
            ),
            Self::OAuthApp { org } => (
                format!("{ORG_DENIAL}blocks the GitHub CLI app (OAuth app access restrictions)"),
                format!(
                    "Ask an owner of {} to approve GitHub CLI, or set GH_TOKEN to a personal access token.",
                    org.as_ref()
                        .map_or("the organization".into(), |o| format!("`{o}`"))
                ),
            ),
            Self::IpAllowList { org } => (
                format!("{ORG_DENIAL}lets only some IP addresses in, and not yours"),
                format!(
                    "Connect to the network or VPN that {} allows, then sync again.",
                    org.as_ref()
                        .map_or("the organization".into(), |o| format!("`{o}`"))
                ),
            ),
        }
    }

    /// The error when nothing of the answer can be used: an
    /// organization's denial (`Error::org_denial`), never a refused token.
    pub fn error(&self, host: &Host) -> Error {
        let (message, remediation) = self.words(host);
        let what = message
            .strip_prefix(ORG_DENIAL)
            .expect("built with ORG_DENIAL");
        Error::org_denial(what, remediation)
    }

    /// `count` rows kept from the token, for a search that keeps the rest.
    pub fn hidden(&self, host: &Host, count: u64) -> Hidden {
        let (why, hint) = self.words(host);
        Hidden { count, why, hint }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-400: core passes over a PR an organization keeps from the
    /// token by `Error::is_org_denial`, which reads these words. A
    /// refused token is no such denial: it still stops every read.
    #[test]
    fn every_denial_is_an_org_denial_and_a_refused_token_is_not() {
        let host = Host::parse("github.com").unwrap();
        for denied in [
            Denied::Sso { url: None },
            Denied::OAuthApp {
                org: Some("acme".into()),
            },
            Denied::IpAllowList { org: None },
        ] {
            assert!(denied.error(&host).is_org_denial(), "{denied:?}");
        }
        let refused = Error::Auth {
            message: "the token was refused".into(),
            remediation: "Run `gh auth login` again.".into(),
        };
        assert!(!refused.is_org_denial());
    }
}
