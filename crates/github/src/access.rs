//! Answers where an organization keeps its data from this token (NEX-63):
//! SAML single sign-on, and OAuth-app access restrictions. The `gh` token
//! is an OAuth app's, so both happen to real users. Each gets its cause
//! and what to do, not a bare "HTTP 403".
//!
//! GitHub's shapes (docs, cli/cli#5587, cli/cli#507):
//! - SSO: header `X-GitHub-SSO: required; url=<authorize URL>` (the link
//!   works for one hour). GraphQL answers HTTP 200 with a `null` per
//!   blocked node and an error `type: FORBIDDEN`, `extensions.saml_failure`.
//! - OAuth restriction: no header; REST 403 or GraphQL FORBIDDEN, message
//!   "Although you appear to have the correct authorization credentials,
//!   the `<org>` organization has enabled OAuth App access restrictions…".

use ngt_core::Error;
use ngt_core::provider::Hidden;
use ngt_proto::Host;
use reqwest::header::HeaderMap;

/// Why the host kept data from this token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Denied {
    Sso { url: Option<String> },
    OAuthApp { org: Option<String> },
}

const OAUTH_MARK: &str = "OAuth App access restrictions";

/// A GraphQL error, or a REST 403 message, that is one of the two.
pub fn denied(
    kind: Option<&str>,
    saml_failure: bool,
    message: &str,
    headers: &HeaderMap,
    host: &Host,
) -> Option<Denied> {
    if message.contains(OAUTH_MARK) {
        return Some(Denied::OAuthApp {
            org: oauth_org(message),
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

/// The organization in "the `<org>` organization has enabled OAuth App
/// access restrictions", if it is a valid organization name.
fn oauth_org(message: &str) -> Option<String> {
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
                format!("an organization on {host} requires SAML single sign-on for this token"),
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
                "an organization blocks the GitHub CLI app (OAuth app access restrictions)".into(),
                format!(
                    "Ask an owner of {} to approve GitHub CLI, or set GH_TOKEN to a personal access token.",
                    org.as_ref()
                        .map_or("the organization".into(), |o| format!("`{o}`"))
                ),
            ),
        }
    }

    /// The error when nothing of the answer can be used.
    pub fn error(&self, host: &Host) -> Error {
        let (message, remediation) = self.words(host);
        Error::Auth {
            message,
            remediation,
        }
    }

    /// `count` rows kept from the token, for a search that keeps the rest.
    pub fn hidden(&self, host: &Host, count: u64) -> Hidden {
        let (why, hint) = self.words(host);
        Hidden { count, why, hint }
    }
}
