//! Where the token comes from (NEX-14, ADR 0010).
//!
//! Order: `GH_TOKEN`, then `GITHUB_TOKEN` (github.com) or `GH_ENTERPRISE_TOKEN`,
//! then `GITHUB_ENTERPRISE_TOKEN` (other hosts); else `gh auth token`. The
//! token lives only in a `SecretString`: it never reaches logs, errors or
//! remediation text (Vercel CVE-2026-44479).

use std::process::Output;

use ngt_core::{Error, Result};
use ngt_proto::Host;
use secrecy::SecretString;

/// Where a token came from. Safe to show; never the token itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TokenSource {
    Env(&'static str),
    GhCli,
}

pub struct Token {
    pub secret: SecretString,
    pub source: TokenSource,
}

impl Token {
    /// Whether both hold the same secret (NEX-153: doctor tests a token
    /// once). The secret is compared, never shown.
    pub fn same_secret(&self, other: &Token) -> bool {
        use secrecy::ExposeSecret;
        self.secret.expose_secret() == other.secret.expose_secret()
    }
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("secret", &"[redacted]")
            .field("source", &self.source)
            .finish()
    }
}

/// Resolve a token for `host`, optionally for one gh account (`login`).
/// `env` reads variables; `gh` runs the gh CLI with the given arguments.
pub fn resolve(
    host: &Host,
    login: Option<&str>,
    env: impl Fn(&str) -> Option<String>,
    gh: impl FnOnce(&[&str]) -> std::io::Result<Output>,
) -> Result<Token> {
    // gh treats github.com and GHE.com tenancies alike: GH_TOKEN, GITHUB_TOKEN.
    let cloud = host.is_github_com() || crate::client::is_ghe_com(host);
    let vars: [&'static str; 2] = if cloud {
        ["GH_TOKEN", "GITHUB_TOKEN"]
    } else {
        ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"]
    };
    // An explicit account must come from gh: an env token has no account name.
    if login.is_none() {
        for var in vars {
            if let Some(value) = env(var)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
            {
                return Ok(Token {
                    secret: SecretString::from(value),
                    source: TokenSource::Env(var),
                });
            }
        }
    }

    let mut args = vec!["auth", "token", "--hostname", host.domain()];
    if let Some(login) = login {
        args.extend(["--user", login]);
    }
    let fix = remediation(host, &env);
    match gh(&args) {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8(out.stdout).unwrap_or_default();
            let token = text.trim();
            if token.is_empty() || token.contains(char::is_whitespace) {
                return Err(Error::Auth {
                    message: format!("gh returned no usable token for {host}"),
                    remediation: fix,
                });
            }
            Ok(Token {
                secret: SecretString::from(token.to_owned()),
                source: TokenSource::GhCli,
            })
        }
        Ok(_) => Err(Error::Auth {
            message: match login {
                Some(l) => format!("gh has no token for account {l} on {host}"),
                None => format!("gh is not logged in to {host}"),
            },
            remediation: fix,
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::Auth {
            message: "no GitHub token found and the gh CLI is not installed".into(),
            remediation: fix,
        }),
        Err(e) => Err(Error::Auth {
            message: format!("cannot run gh: {}", e.kind()),
            remediation: fix,
        }),
    }
}

/// Context-aware hint, as gh does: Actions, other CI, or a person.
fn remediation(host: &Host, env: &impl Fn(&str) -> Option<String>) -> String {
    let var = if host.is_github_com() {
        "GH_TOKEN"
    } else {
        "GH_ENTERPRISE_TOKEN"
    };
    if env("GITHUB_ACTIONS").as_deref() == Some("true") {
        format!("Set {var}: ${{{{ github.token }}}} in the workflow step's env.")
    } else if env("CI").is_some_and(|v| !v.is_empty()) {
        format!("Set {var} in the CI environment.")
    } else if host.is_github_com() {
        "Run `gh auth login`, or set GH_TOKEN.".into()
    } else {
        format!("Run `gh auth login --hostname {host}`, or set {var}.")
    }
}

/// Run the real gh CLI.
pub fn run_gh(args: &[&str]) -> std::io::Result<Output> {
    std::process::Command::new("gh")
        .args(args)
        // gh sends usage telemetry by default since v2.91; ngt sends none
        // and makes gh send none (NEX-77). `gh help environment`.
        .env("GH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1")
        .stdin(std::process::Stdio::null())
        .output()
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;
    use std::collections::HashMap;

    #[cfg(unix)]
    fn output(code: i32, stdout: &str) -> Output {
        use std::os::unix::process::ExitStatusExt;
        Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: stdout.as_bytes().to_vec(),
            stderr: Vec::new(),
        }
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).into(), (*v).into()))
            .collect();
        move |k| map.get(k).cloned()
    }

    fn no_gh(_: &[&str]) -> std::io::Result<Output> {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    }

    #[test]
    fn env_order_for_github_com() {
        let t = resolve(
            &Host::github_com(),
            None,
            env(&[("GITHUB_TOKEN", "b"), ("GH_TOKEN", "a")]),
            no_gh,
        )
        .unwrap();
        assert_eq!(
            (t.secret.expose_secret(), t.source),
            ("a", TokenSource::Env("GH_TOKEN"))
        );
        let t = resolve(
            &Host::github_com(),
            None,
            env(&[("GITHUB_TOKEN", " b\n")]),
            no_gh,
        )
        .unwrap();
        assert_eq!(t.secret.expose_secret(), "b");
    }

    #[test]
    fn ghe_com_tenancies_use_gh_token() {
        let tenant = Host::parse("acme.ghe.com").unwrap();
        let t = resolve(&tenant, None, env(&[("GH_TOKEN", "t")]), no_gh).unwrap();
        assert_eq!(t.source, TokenSource::Env("GH_TOKEN"));
    }

    #[test]
    fn enterprise_hosts_ignore_github_com_tokens() {
        let ghe = Host::parse("ghe.corp").unwrap();
        let err = resolve(&ghe, None, env(&[("GH_TOKEN", "a")]), no_gh).unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::Auth);
        let t = resolve(&ghe, None, env(&[("GH_ENTERPRISE_TOKEN", "e")]), no_gh).unwrap();
        assert_eq!(t.source, TokenSource::Env("GH_ENTERPRISE_TOKEN"));
    }

    #[cfg(unix)]
    #[test]
    fn falls_back_to_gh_with_host_and_account() {
        let mut seen = Vec::new();
        let t = resolve(
            &Host::github_com(),
            Some("octocat"),
            env(&[("GH_TOKEN", "a")]),
            |args: &[&str]| {
                seen = args.iter().map(|s| (*s).to_owned()).collect();
                Ok(output(0, "gho_abc\n"))
            },
        )
        .unwrap();
        assert_eq!(
            t.source,
            TokenSource::GhCli,
            "an explicit account never uses env tokens"
        );
        assert_eq!(t.secret.expose_secret(), "gho_abc");
        assert_eq!(
            seen,
            [
                "auth",
                "token",
                "--hostname",
                "github.com",
                "--user",
                "octocat"
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn gh_failures_are_auth_errors_with_a_fix() {
        let host = Host::github_com();
        let err = resolve(&host, None, env(&[]), |_: &[&str]| Ok(output(1, ""))).unwrap_err();
        assert_eq!(err.to_string(), "gh is not logged in to github.com");
        assert_eq!(
            err.remediation().unwrap(),
            "Run `gh auth login`, or set GH_TOKEN."
        );
        let err = resolve(&host, None, env(&[]), no_gh).unwrap_err();
        assert!(err.to_string().contains("not installed"));
        let err = resolve(&host, None, env(&[]), |_: &[&str]| Ok(output(0, "  \n"))).unwrap_err();
        assert!(err.to_string().contains("no usable token"));
    }

    #[test]
    fn remediation_follows_the_context() {
        let host = Host::github_com();
        let ci = resolve(&host, None, env(&[("CI", "true")]), no_gh).unwrap_err();
        assert_eq!(
            ci.remediation().unwrap(),
            "Set GH_TOKEN in the CI environment."
        );
        let gha = resolve(
            &host,
            None,
            env(&[("GITHUB_ACTIONS", "true"), ("CI", "true")]),
            no_gh,
        )
        .unwrap_err();
        assert_eq!(
            gha.remediation().unwrap(),
            "Set GH_TOKEN: ${{ github.token }} in the workflow step's env."
        );
    }

    #[test]
    fn debug_never_shows_the_token() {
        let t = Token {
            secret: SecretString::from("gho_supersecret".to_owned()),
            source: TokenSource::GhCli,
        };
        assert!(!format!("{t:?}").contains("supersecret"));
    }
}
