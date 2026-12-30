//! Where the token comes from (NEX-14, ADR 0010).
//!
//! Order: `GH_TOKEN`, then `GITHUB_TOKEN` (github.com and *.ghe.com) or
//! `GH_ENTERPRISE_TOKEN`, then `GITHUB_ENTERPRISE_TOKEN` (the other host
//! that `GH_HOST` names); else `gh auth token`. The token lives only in a `SecretString`: it never reaches logs, errors or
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
    let (vars, _) = token_vars(host);
    // An explicit account must come from gh: an env token has no account name.
    if login.is_none() && names_this_host(host, &env) {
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
    let fix = match login {
        Some(login) => account_fix(host, login, vars[0]),
        None => remediation(host, &env),
    };
    // A token variable that is set but not read here says so (NEX-245).
    let note = unread_token(host, login, &env);
    let said = |message: String| match &note {
        Some(note) => format!("{message}; {note}"),
        None => message,
    };
    // gh says "not logged in" also when its keyring did not answer
    // (cli/cli#13318): name the keyring after the login (NEX-148).
    let logged_out = logged_out(&fix, &env);
    match gh(&args) {
        Ok(out) if out.status.success() => {
            let text = String::from_utf8(out.stdout).unwrap_or_default();
            let token = text.trim();
            if token.is_empty() || token.contains(char::is_whitespace) {
                return Err(Error::Auth {
                    message: said(format!("gh returned no usable token for {host}")),
                    remediation: logged_out,
                });
            }
            Ok(Token {
                secret: SecretString::from(token.to_owned()),
                source: TokenSource::GhCli,
            })
        }
        Ok(_) => Err(Error::Auth {
            message: said(match login {
                Some(l) => format!("gh has no token for account {l} on {host}"),
                None => format!("gh is not logged in to {host}"),
            }),
            remediation: logged_out,
        }),
        // gh waits for a locked keyring's password (NEX-148): the
        // keyring first.
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => Err(Error::Auth {
            message: said(format!("gh did not give a token for {host} in time")),
            remediation: keyring(&fix, &env),
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(Error::Auth {
            message: said("no GitHub token found and the gh CLI is not installed".into()),
            remediation: ngt_core::error::install_gh(fix),
        }),
        Err(e) => Err(Error::Auth {
            message: said(format!("cannot run gh: {}", e.kind())),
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

/// Whether the token variables of `host`'s kind are for this host.
///
/// `GH_TOKEN` is for GitHub's cloud. The Enterprise variables name no
/// server, and ngt can know more than one: a host in the cache or in the
/// last session's state file. Without `GH_HOST` the token of one server
/// went to the operator of another (security audit 2026-12-30; gh had the
/// same fault, CVE-2026-48501).
fn names_this_host(host: &Host, env: &impl Fn(&str) -> Option<String>) -> bool {
    token_vars(host) == CLOUD
        || ngt_core::account::gh_host(env("GH_HOST").as_deref())
            .is_ok_and(|named| named.as_ref() == Some(host))
}

/// The variables gh reads a token from for `host`, in its order, and
/// the hosts they are for (go-gh `auth.tokenForHost`): github.com,
/// GHE.com tenancies and localhost, else every other host.
fn token_vars(host: &Host) -> TokenVars {
    if host.is_github_com() || crate::client::is_ghe_com(host) {
        CLOUD
    } else {
        ENTERPRISE
    }
}

type TokenVars = ([&'static str; 2], &'static str);
const CLOUD: TokenVars = (["GH_TOKEN", "GITHUB_TOKEN"], "github.com and GHE.com");
const ENTERPRISE: TokenVars = (
    ["GH_ENTERPRISE_TOKEN", "GITHUB_ENTERPRISE_TOKEN"],
    "GitHub Enterprise Server",
);

/// A token variable that is set but not read for `host` and `login`,
/// and why, naming the host it is for (NEX-245). With an account
/// (`--account`, `NGT_ACCOUNT`) the token comes from gh only: an env
/// token has no account name. A variable of the other kind of host is
/// for those hosts. Names only: never a value.
fn unread_token(
    host: &Host,
    login: Option<&str>,
    env: &impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let set = |var: &&&str| env(var).is_some_and(|v| !v.trim().is_empty());
    let (own, _) = token_vars(host);
    if let Some(login) = login
        && let Some(var) = own.iter().find(&set)
    {
        return Some(format!(
            "{var} is set for {host}, but the account {login}@{host} (--account or \
             NGT_ACCOUNT) takes its token from gh only"
        ));
    }
    if !names_this_host(host, env)
        && let Some(var) = own.iter().find(&set)
    {
        return Some(format!(
            "{var} is set, but ngt sends it only to the host that GH_HOST names"
        ));
    }
    let (theirs, hosts) = if own == CLOUD.0 { ENTERPRISE } else { CLOUD };
    theirs
        .iter()
        .find(&set)
        .map(|var| format!("{var} is set, but it is a token for {hosts}, not for {host}"))
}

/// The hint for an account (`--account`, `NGT_ACCOUNT`) that has no
/// token in gh: log gh in as it, or leave the account out to use the
/// token variable (NEX-245).
fn account_fix(host: &Host, login: &str, var: &str) -> String {
    let flag = if host.is_github_com() {
        String::new()
    } else {
        format!(" --hostname {host}")
    };
    format!(
        "Run `gh auth login{flag}` as {login}, or leave out --account and NGT_ACCOUNT to use \
         {var}."
    )
}

/// Context-aware hint, as gh does: Actions, other CI, or a person.
fn remediation(host: &Host, env: &impl Fn(&str) -> Option<String>) -> String {
    let var = token_vars(host).0[0];
    let var = if names_this_host(host, env) {
        var.to_owned()
    } else {
        format!("GH_HOST={host} and {var}")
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
    let mut cmd = std::process::Command::new(child::program("gh")?);
    cmd.args(args)
        // gh sends usage telemetry by default since v2.91; ngt sends none
        // and makes gh send none (NEX-77). `gh help environment`.
        .env("GH_TELEMETRY", "0")
        .env("DO_NOT_TRACK", "1");
    // `resolve` reads the token variables itself. gh reads them too, and
    // gives an Enterprise one for any Enterprise host it is asked for.
    for (vars, _) in [CLOUD, ENTERPRISE] {
        for var in vars {
            cmd.env_remove(var);
        }
    }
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
        let named = env(&[("GH_ENTERPRISE_TOKEN", "e"), ("GH_HOST", "GHE.corp")]);
        let t = resolve(&ghe, None, named, no_gh).unwrap();
        assert_eq!(t.source, TokenSource::Env("GH_ENTERPRISE_TOKEN"));
    }

    /// Security audit 2026-12-30: ngt knows a second Enterprise host from
    /// its cache or its last session. The variable names no server, so it
    /// goes only to the one that `GH_HOST` names.
    #[cfg(unix)]
    #[test]
    fn an_enterprise_token_goes_only_to_the_host_gh_host_names() {
        let token = "ngt-test-not-a-token";
        let other = Host::parse("ghe.other").unwrap();
        for vars in [
            vec![("GH_ENTERPRISE_TOKEN", token)],
            vec![("GH_ENTERPRISE_TOKEN", token), ("GH_HOST", "ghe.corp")],
            vec![
                ("GITHUB_ENTERPRISE_TOKEN", token),
                ("GH_HOST", "github.com"),
            ],
            vec![("GH_ENTERPRISE_TOKEN", token), ("GH_HOST", "not a host")],
        ] {
            let t = resolve(&other, None, env(&vars), |_: &[&str]| {
                Ok(output(0, "gho_abc\n"))
            })
            .unwrap();
            assert_eq!(t.source, TokenSource::GhCli, "{:?}", vars.last());
            assert_eq!(t.secret.expose_secret(), "gho_abc");
        }
        let vars = [("GH_ENTERPRISE_TOKEN", token), ("GH_HOST", "ghe.corp")];
        let err = resolve(&other, None, env(&vars), |_: &[&str]| Ok(output(1, ""))).unwrap_err();
        assert_eq!(
            err.to_string(),
            "gh is not logged in to ghe.other; GH_ENTERPRISE_TOKEN is set, but ngt sends it \
             only to the host that GH_HOST names"
        );
        assert!(
            err.remediation().unwrap().starts_with(
                "Run `gh auth login --hostname ghe.other`, or set GH_HOST=ghe.other and \
                 GH_ENTERPRISE_TOKEN."
            ),
            "{err:?}"
        );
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
             ghe.acme.com`, or set GH_HOST=ghe.acme.com and GH_ENTERPRISE_TOKEN."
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

    /// NEX-245: a token variable that is set but not read says so, and
    /// names the host it is for. Never its value.
    #[cfg(unix)]
    #[test]
    fn an_unread_token_variable_names_its_host() {
        let host = Host::github_com();
        let token = "ngt-test-not-a-token";
        let err = resolve(&host, Some("octocat"), env(&[("GH_TOKEN", token)]), no_gh).unwrap_err();
        assert_eq!(err.code(), ngt_core::ErrorCode::Auth);
        assert_eq!(
            err.to_string(),
            "no GitHub token found and the gh CLI is not installed; GH_TOKEN is set for \
             github.com, but the account octocat@github.com (--account or NGT_ACCOUNT) takes \
             its token from gh only"
        );
        assert_eq!(
            err.remediation().unwrap(),
            "Install gh (https://cli.github.com), then run `gh auth login` as octocat, or \
             leave out --account and NGT_ACCOUNT to use GH_TOKEN."
        );
        let logged_out = |_: &[&str]| Ok(output(1, ""));
        let ghes = Host::parse("ghe.corp").unwrap();
        let err = resolve(
            &ghes,
            Some("me"),
            env(&[("GITHUB_ENTERPRISE_TOKEN", token)]),
            logged_out,
        )
        .unwrap_err();
        assert!(
            err.to_string().starts_with(
                "gh has no token for account me on ghe.corp; GITHUB_ENTERPRISE_TOKEN is set \
                 for ghe.corp"
            ),
            "{err}"
        );
        assert!(
            err.remediation()
                .unwrap()
                .starts_with("Run `gh auth login --hostname ghe.corp` as me, or leave out"),
            "{:?}",
            err.remediation()
        );
        // A token of the other kind of host.
        let err = resolve(&ghes, None, env(&[("GH_TOKEN", token)]), no_gh).unwrap_err();
        assert!(
            err.to_string().ends_with(
                "; GH_TOKEN is set, but it is a token for github.com and GHE.com, not for \
                 ghe.corp"
            ),
            "{err}"
        );
        let err = resolve(
            &host,
            None,
            env(&[("GH_ENTERPRISE_TOKEN", token)]),
            logged_out,
        )
        .unwrap_err();
        assert!(
            err.to_string().ends_with(
                "; GH_ENTERPRISE_TOKEN is set, but it is a token for GitHub Enterprise \
                 Server, not for github.com"
            ),
            "{err}"
        );
        assert!(!err.to_string().contains(token));
        assert!(!err.remediation().unwrap_or_default().contains(token));
        // Nothing set: the messages stay as they were.
        let err = resolve(&host, Some("octocat"), env(&[]), logged_out).unwrap_err();
        assert_eq!(
            err.to_string(),
            "gh has no token for account octocat on github.com"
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
