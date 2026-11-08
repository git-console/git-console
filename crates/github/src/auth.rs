//! Where the token comes from (NEX-14, ADR 0010).
//!
//! Order: `GH_TOKEN`, then `GITHUB_TOKEN` (github.com and *.ghe.com) or
//! `GH_ENTERPRISE_TOKEN`, then `GITHUB_ENTERPRISE_TOKEN` (other hosts);
//! else `gh auth token`. The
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
    // gh says "not logged in" also when its keyring did not answer
    // (cli/cli#13318): name the keyring after the login (NEX-148).
    let logged_out = logged_out(&fix, &env);
    match gh(&args) {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8(out.stdout).unwrap_or_default();
            let token = text.trim();
            if token.is_empty() || token.contains(char::is_whitespace) {
                return Err(Error::Auth {
                    message: format!("gh returned no usable token for {host}"),
                    remediation: logged_out,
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
            remediation: logged_out,
        }),
        // gh waits for a locked keyring's password (NEX-148): the
        // keyring first.
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Err(Error::Auth {
            message: format!("gh did not give a token for {host} in time"),
            remediation: keyring(&fix, &env),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::Auth {
            message: "no GitHub token found and the gh CLI is not installed".into(),
            remediation: install_gh(fix),
        }),
        Err(e) => Err(Error::Auth {
            message: format!("cannot run gh: {}", e.kind()),
            remediation: logged_out,
        }),
    }
}

/// `fix`, for a person whose gh did not answer in time: a locked keyring
/// waits for its password. `gh auth status` reads the token from the
/// keyring too, so the keyring asks, and it prints no token (NEX-224).
/// CI has no keyring.
fn keyring(fix: &str, env: &impl Fn(&str) -> Option<String>) -> String {
    if env("CI").is_some_and(|v| !v.is_empty()) {
        return fix.to_owned();
    }
    format!(
        "Run `gh auth status` in a terminal: a locked keyring may ask for its password. \
         {fix}"
    )
}

/// `fix`, for a person whose gh said it is not logged in or gave no
/// token: gh says so also when its keyring did not answer. The login
/// first, then the keyring check, which prints no token (NEX-224). CI
/// has no keyring.
fn logged_out(fix: &str, env: &impl Fn(&str) -> Option<String>) -> String {
    if env("CI").is_some_and(|v| !v.is_empty()) {
        return fix.to_owned();
    }
    format!(
        "{fix} If gh is logged in, run `gh auth status` in a terminal: a locked keyring may \
         ask for its password."
    )
}

/// `fix`, when gh is not on `PATH`: a person installs gh before
/// `gh auth login` (NEX-224). CI hints name only the token variable.
fn install_gh(fix: String) -> String {
    match fix.strip_prefix("Run ") {
        Some(rest) => format!("Install gh (https://cli.github.com), then run {rest}"),
        None => fix,
    }
}

/// Context-aware hint, as gh does: Actions, other CI, or a person.
fn remediation(host: &Host, env: &impl Fn(&str) -> Option<String>) -> String {
    let var = if host.is_github_com() || crate::client::is_ghe_com(host) {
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

/// How long ngt waits for gh (NEX-148). gh waits up to 60 s for a
/// locked keyring, so a person can type its password (cli/cli#11005);
/// ngt waits a little longer. gh before v2.31 and wrappers named `gh`
/// can wait forever.
pub const GH_LIMIT: std::time::Duration = std::time::Duration::from_secs(65);

/// The most ngt reads of gh's output: a token is a few hundred bytes.
const GH_OUTPUT_CAP: usize = 64 * 1024;

/// Run the real gh CLI, for at most `GH_LIMIT`. Its output is read only
/// into the returned value: never into an error or the log.
pub fn run_gh(args: &[&str]) -> std::io::Result<Output> {
    use ngt_core::child::{self, Ended};
    let mut cmd = std::process::Command::new("gh");
    cmd.args(args)
        // gh sends usage telemetry by default since v2.91; ngt sends none
        // and makes gh send none (NEX-77). `gh help environment`.
        .env("GH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1");
    match child::run(&mut cmd, None, Some(GH_OUTPUT_CAP), gh_limit())? {
        Ended::Exited { status, stdout } => Ok(Output {
            status,
            stdout,
            stderr: Vec::new(),
        }),
        Ended::TimedOut => Err(std::io::ErrorKind::TimedOut.into()),
    }
}

/// `GH_LIMIT`; a debug build takes `NGT_DEBUG_GH_TIMEOUT_MS`, so tests
/// need not wait 65 s.
fn gh_limit() -> std::time::Duration {
    #[cfg(debug_assertions)]
    if let Some(ms) = std::env::var("NGT_DEBUG_GH_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        return std::time::Duration::from_millis(ms);
    }
    GH_LIMIT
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
    fn ghe_com_remediation_names_a_token_the_resolver_reads() {
        let tenant = Host::parse("acme.ghe.com").unwrap();
        for (vars, expected) in [
            (
                vec![],
                "Install gh (https://cli.github.com), then run `gh auth login --hostname \
                 acme.ghe.com`, or set GH_TOKEN.",
            ),
            (vec![("CI", "true")], "Set GH_TOKEN in the CI environment."),
            (
                vec![("GITHUB_ACTIONS", "true"), ("CI", "true")],
                "Set GH_TOKEN: ${{ github.token }} in the workflow step's env.",
            ),
        ] {
            let err = resolve(&tenant, None, env(&vars), no_gh).unwrap_err();
            assert_eq!(err.remediation().unwrap(), expected);
            let mut with_token = vars;
            with_token.push(("GH_TOKEN", "test-token"));
            let token = resolve(&tenant, None, env(&with_token), no_gh).unwrap();
            assert_eq!(token.source, TokenSource::Env("GH_TOKEN"));
        }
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
        // gh says so also when its keyring did not answer (NEX-148). The
        // login comes first; the keyring check prints no token (NEX-224).
        let logged_out = "Run `gh auth login`, or set GH_TOKEN. If gh is logged in, run \
                          `gh auth status` in a terminal: a locked keyring may ask for its \
                          password.";
        assert_eq!(err.remediation().unwrap(), logged_out);
        let ci = resolve(&host, None, env(&[("CI", "true")]), |_: &[&str]| {
            Ok(output(1, ""))
        })
        .unwrap_err();
        assert_eq!(
            ci.remediation().unwrap(),
            "Set GH_TOKEN in the CI environment."
        );
        let err = resolve(&host, None, env(&[]), no_gh).unwrap_err();
        assert!(err.to_string().contains("not installed"));
        // NEX-224: `gh auth login` needs gh first.
        assert_eq!(
            err.remediation().unwrap(),
            "Install gh (https://cli.github.com), then run `gh auth login`, or set GH_TOKEN."
        );
        let ghes = Host::parse("ghe.acme.com").unwrap();
        let err = resolve(&ghes, None, env(&[]), no_gh).unwrap_err();
        assert_eq!(
            err.remediation().unwrap(),
            "Install gh (https://cli.github.com), then run `gh auth login --hostname \
             ghe.acme.com`, or set GH_ENTERPRISE_TOKEN."
        );
        let err = resolve(&host, None, env(&[]), |_: &[&str]| Ok(output(0, "  \n"))).unwrap_err();
        assert!(err.to_string().contains("no usable token"));
        assert_eq!(err.remediation().unwrap(), logged_out);
        // NEX-148: gh did not answer within its limit.
        let hung = |_: &[&str]| Err(std::io::ErrorKind::TimedOut.into());
        let err = resolve(&host, None, env(&[]), hung).unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::Auth);
        assert_eq!(
            err.to_string(),
            "gh did not give a token for github.com in time"
        );
        // NEX-224: never a command that prints the token.
        assert_eq!(
            err.remediation().unwrap(),
            "Run `gh auth status` in a terminal: a locked keyring may ask for its password. \
             Run `gh auth login`, or set GH_TOKEN."
        );
        let ci = resolve(&host, None, env(&[("CI", "true")]), hung).unwrap_err();
        assert!(!ci.remediation().unwrap().contains("keyring"));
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
