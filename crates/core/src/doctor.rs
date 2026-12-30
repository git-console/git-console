//! `gic doctor`: what the setup looks like and what is wrong with it (NEX-23).
//!
//! The binary gathers the facts into a [`Report`]; [`evaluate`] turns them
//! into checks. The rules are pure, so every case has a unit test. The JSON
//! field names are a contract (additive-only after 1.0); see
//! `docs/specs/cli.md`.
//!
//! Nothing here holds a token. Token facts are only where a token came from.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cache::inspect::{CacheInfo, SchemaState};
use crate::session::Section;
use crate::time::ago;
use crate::{Error, ErrorCode};

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub version: &'static str,
    pub os: &'static str,
    pub arch: &'static str,
    pub paths: Paths,
    pub config: ConfigState,
    /// `--account` or `GIC_ACCOUNT`, as `login@host`.
    pub selected_account: Option<String>,
    /// `GH_HOST` when no account is selected (NEX-245): the host a
    /// session uses before the last account's.
    pub gh_host: Option<String>,
    /// The account the last TUI session used, as `login@host`.
    pub last_account: Option<String>,
    pub gh: Gh,
    /// Token lookup per host, as a session without an account would do it.
    pub hosts: Vec<HostAuth>,
    /// Every account with a cache on this machine.
    pub accounts: Vec<Account>,
    /// The configured sections, in order (NEX-153): each cache reports
    /// their age. The defaults when the config cannot be read.
    pub sections: Vec<ConfiguredSection>,
    /// The last TUI run's startup phases and frame times (NEX-93).
    pub last_run: Option<crate::timing::LastRun>,
    /// True when `--online` ran the network checks.
    pub online: bool,
    pub checks: Vec<Check>,
    /// True when no check failed.
    pub ok: bool,
    /// When the checks ran: UTC Unix milliseconds (NEX-153).
    pub checked_at_ms: i64,
}

/// A section from the config: its title and its query, the cache key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfiguredSection {
    pub title: String,
    pub key: String,
}

impl From<&Section> for ConfiguredSection {
    fn from(s: &Section) -> Self {
        Self {
            title: s.title.clone(),
            key: s.key.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Paths {
    pub config_file: String,
    pub cache_dir: String,
    pub state_dir: String,
    pub log_dir: String,
    /// gic's folders that are not safe, each with why (#1022): the
    /// `folders` check says it.
    #[serde(skip)]
    pub unsafe_folders: Vec<(String, &'static str)>,
}

impl Paths {
    pub fn new(config_file: &Path, cache: &Path, state: &Path) -> Self {
        let s = |p: &Path| p.display().to_string();
        let config = config_file.parent().unwrap_or(config_file);
        let logs = state.join("logs");
        Self {
            unsafe_folders: [config, cache, state, &logs]
                .into_iter()
                .filter_map(|p| Some((s(p), crate::paths::folder_problem(p)?)))
                .collect(),
            config_file: s(config_file),
            cache_dir: s(cache),
            state_dir: s(state),
            log_dir: s(&logs),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ConfigState {
    pub exists: bool,
    /// Why the file cannot be used. Every command but `doctor` stops here.
    pub error: Option<Problem>,
    /// Keys the app does not know; it ignores them.
    pub unknown_keys: Vec<String>,
    /// Writes are off (NEX-82): `[safety] read_only` or `GIC_READ_ONLY`.
    /// `None` when the config or the variable cannot be read.
    pub read_only: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Gh {
    pub installed: bool,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostAuth {
    pub host: String,
    /// `GH_TOKEN`, `GITHUB_TOKEN`, … or `gh`. Never the token.
    pub token_source: Option<String>,
    pub token_error: Option<Problem>,
    /// The account gh uses for this host, if gh knows the host.
    pub gh_active_login: Option<String>,
    /// With `--online`: whose token this is.
    pub check: Option<OnlineCheck>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Account {
    /// `login@host`, or the file path when the cache cannot say.
    pub account: String,
    pub cache: CacheState,
    /// Whether gh has a token for this account: `gh`, or an error.
    pub token_source: Option<String>,
    pub token_error: Option<Problem>,
    /// With `--online`: whether the account's token works.
    pub check: Option<OnlineCheck>,
    /// With `--verify`: how a sample of the cache compares with the host
    /// (NEX-92). Only for the account a session would use.
    pub verify: Option<VerifyState>,
    /// The account's history file (ADR 0037), read-only: counts, never a
    /// repo name. `None`: the cache does not name the account's ID.
    pub history: Option<crate::history_file::Info>,
}

/// The outcome of `--verify` for one account.
#[derive(Debug, Clone, Serialize)]
pub struct VerifyState {
    pub result: Option<crate::verify::Verify>,
    /// Why it could not verify.
    pub error: Option<Problem>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CacheState {
    pub path: String,
    pub bytes: u64,
    /// `current`, `older` (upgraded on next start) or `incompatible`
    /// (rebuilt on next start).
    pub schema: Option<&'static str>,
    pub sections: Vec<SectionState>,
    pub error: Option<Problem>,
    /// SQLite's check and gic's own rules (NEX-92); `None` when the file
    /// could not be read.
    pub integrity: Option<IntegrityState>,
}

/// What `cache::inspect` found about a file's soundness: names and counts.
#[derive(Debug, Clone, Serialize)]
pub struct IntegrityState {
    /// `quick_check`, or `integrity_check` with `--full`.
    pub check: &'static str,
    /// What SQLite found; empty when the file is sound.
    pub problems: Vec<String>,
    /// References to rows that are gone, per table.
    pub broken_refs: std::collections::BTreeMap<String, u64>,
    /// gic's own times after now (beyond the clock-step margin), per
    /// `table.column`.
    pub future_times: std::collections::BTreeMap<String, u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SectionState {
    pub section: String,
    pub last_synced_at_ms: Option<i64>,
    pub last_attempt_at_ms: Option<i64>,
    pub last_error_code: Option<String>,
    /// PRs the last good sync could not see, why, and what to do (NEX-63).
    /// The hint's authorize link is left out: it is personal, and doctor
    /// output goes into bug reports.
    pub hidden: Option<crate::provider::Hidden>,
}

#[derive(Debug, Clone, Serialize)]
pub struct OnlineCheck {
    pub ok: bool,
    /// The login the host reports for the token.
    pub login: Option<String>,
    /// Classic token scopes. Empty for fine-grained tokens.
    pub scopes: Option<String>,
    pub error: Option<Problem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub code: ErrorCode,
    pub message: String,
    /// Absent when there is no fix to suggest, as in an error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

impl From<&Error> for Problem {
    fn from(e: &Error) -> Self {
        Self {
            code: e.code(),
            message: e.to_string(),
            remediation: e.remediation(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    /// Stable: `config`, `folders`, `gh`, `token:<host>`, `cache:<account>`,
    /// `online:<host or account>`.
    pub id: String,
    pub status: Status,
    pub message: String,
    /// Absent when there is no fix to suggest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
    /// Failed checks only: the error code, which sets the exit status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<ErrorCode>,
}

impl Check {
    fn ok(id: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            status: Status::Ok,
            message: message.into(),
            remediation: None,
            code: None,
        }
    }

    fn warn(id: impl Into<String>, message: impl Into<String>, fix: Option<String>) -> Self {
        Self {
            id: id.into(),
            status: Status::Warn,
            message: message.into(),
            remediation: fix,
            code: None,
        }
    }

    fn fail(id: impl Into<String>, p: &Problem) -> Self {
        Self {
            id: id.into(),
            status: Status::Fail,
            message: p.message.clone(),
            remediation: p.remediation.clone(),
            code: Some(p.code),
        }
    }
}

impl CacheState {
    pub fn from_info(info: &CacheInfo) -> Self {
        Self {
            path: info.path.display().to_string(),
            bytes: info.bytes,
            schema: Some(match info.schema {
                SchemaState::Current => "current",
                SchemaState::Older => "older",
                SchemaState::Incompatible => "incompatible",
            }),
            sections: info
                .sections
                .iter()
                .map(|s| SectionState {
                    section: s.section_key.clone(),
                    last_synced_at_ms: s.last_synced_at_ms,
                    last_attempt_at_ms: s.last_attempt_at_ms,
                    last_error_code: s.last_error_code.clone(),
                    hidden: s.hidden.clone().map(|h| crate::provider::Hidden {
                        hint: without_links(&h.hint),
                        ..h
                    }),
                })
                .collect(),
            error: None,
            integrity: Some(IntegrityState {
                check: info.integrity.check,
                problems: info.integrity.problems.clone(),
                broken_refs: info.integrity.broken_refs.iter().cloned().collect(),
                future_times: info.integrity.future_times.iter().cloned().collect(),
            }),
        }
    }

    pub fn unreadable(path: &Path, err: &Error) -> Self {
        let mut error = Problem::from(err);
        // Damage, not a passing I/O failure: only then say rebuild (NEX-92).
        if err.is_damaged_cache() {
            error.message = format!("the cache file is damaged: {}", err.log_text());
            error.remediation = Some(REBUILD.into());
        }
        Self {
            path: path.display().to_string(),
            bytes: 0,
            schema: None,
            sections: Vec::new(),
            error: Some(error),
            integrity: None,
        }
    }
}

/// The host a session would use: the selected account's, else `GH_HOST`,
/// else the last account's, else github.com.
pub fn primary_host(selected: Option<&str>, gh_host: Option<&str>, last: Option<&str>) -> String {
    let host_of = |a: &str| a.rsplit_once('@').map(|(_, h)| h.to_owned());
    selected
        .and_then(host_of)
        .or_else(|| gh_host.map(str::to_owned))
        .or_else(|| last.and_then(host_of))
        .unwrap_or_else(|| "github.com".into())
}

/// Turn the facts into checks, in the order a person should fix them, and
/// set `ok`.
pub fn evaluate(report: &mut Report, now_ms: i64) {
    let mut checks = Vec::new();
    let primary = primary_host(
        report.selected_account.as_deref(),
        report.gh_host.as_deref(),
        report.last_account.as_deref(),
    );

    checks.push(match (&report.config.error, report.config.exists) {
        (Some(p), _) => Check::fail("config", p),
        (None, _) if !report.config.unknown_keys.is_empty() => Check::warn(
            "config",
            format!(
                "unknown keys are ignored: {}",
                report.config.unknown_keys.join(", ")
            ),
            Some(format!(
                "Check the spelling in {}.",
                report.paths.config_file
            )),
        ),
        (None, true) => Check::ok("config", "config file loaded"),
        (None, false) => Check::ok("config", "no config file; defaults in use"),
    });
    if report.config.read_only == Some(true)
        && let Some(c) = checks.last_mut()
        && c.status != Status::Fail
    {
        c.message.push_str("; read-only: writes are off");
    }

    let open = &report.paths.unsafe_folders;
    if !open.is_empty() {
        let list: Vec<String> = open.iter().map(|(p, why)| format!("{p}: {why}")).collect();
        checks.push(Check::warn(
            "folders",
            format!("gic's folders are not safe: {}", list.join("; ")),
            Some("Make each folder yours, then run `chmod go-w` on it.".into()),
        ));
    }

    for h in &report.hosts {
        let id = format!("token:{}", h.host);
        checks.push(match (&h.token_error, h.token_source.as_deref()) {
            (Some(p), _) if h.host == primary => Check::fail(id, p),
            (Some(p), _) => Check::warn(id, p.message.clone(), p.remediation.clone()),
            (None, Some("gh")) => Check::ok(
                id,
                match &h.gh_active_login {
                    Some(login) => format!("token from gh, active account {login}"),
                    None => "token from gh".into(),
                },
            ),
            (None, Some(var)) => Check::ok(
                id,
                format!("token from {var}; it is used instead of gh's accounts"),
            ),
            (None, None) => Check::warn(id, "no token lookup ran", None),
        });
    }

    checks.push(match (&report.gh.installed, &report.gh.version) {
        (true, Some(v)) => Check::ok("gh", format!("gh {v}")),
        (true, None) => Check::ok("gh", "gh is installed"),
        (false, _) => Check::warn(
            "gh",
            "gh is not installed; only tokens from environment variables work",
            Some("Install gh from https://cli.github.com and run `gh auth login`.".into()),
        ),
    });

    if report.accounts.is_empty() {
        checks.push(Check::ok(
            "cache",
            "no cached accounts yet; `gic` or `gic sync` creates one",
        ));
    }
    for a in &report.accounts {
        checks.push(cache_check(a, &report.sections, now_ms));
        if let Some(c) = a
            .history
            .as_ref()
            .and_then(|h| history_check(&a.account, h))
        {
            checks.push(c);
        }
        if let Some(v) = &a.verify {
            checks.push(verify_check(&a.account, v));
        }
    }

    if report.online {
        for h in &report.hosts {
            if let Some(c) = &h.check {
                checks.push(online_check(
                    &format!("online:{}", h.host),
                    c,
                    h.host == primary,
                ));
            }
        }
        for a in &report.accounts {
            if let Some(c) = &a.check {
                checks.push(online_check(&format!("online:{}", a.account), c, false));
            } else if let Some(p) = &a.token_error {
                checks.push(Check::warn(
                    format!("online:{}", a.account),
                    p.message.clone(),
                    p.remediation.clone(),
                ));
            }
        }
    }

    report.ok = !checks.iter().any(|c| c.status == Status::Fail);
    report.checks = checks;
    report.checked_at_ms = now_ms;
}

/// `text` with each link replaced by where to find it.
fn without_links(text: &str) -> String {
    text.split(' ')
        .map(|w| {
            if w.starts_with("https://") {
                "(the link is in the TUI status line)"
            } else {
                w
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// What to do about drift (NEX-92): read the data again first.
const RESYNC: &str = "Run `gic sync --full` (or `:resync` in gic) to read the data again. If \
    it still differs, report it with the output of `gic doctor --verify --json`.";

/// What to do with a damaged cache. It holds only copies of host data.
const REBUILD: &str = "Quit gic, then delete the folder that holds this cache file (with its \
    -wal and -shm files); the next start builds a new cache from the host. It holds only \
    copies of host data.";

/// `verify`: `--verify` found no cache to compare (NEX-224). It warns,
/// so the exit status stays; without it the report read as if the
/// cache had been checked.
pub fn nothing_verified(report: &Report) -> Check {
    let primary = report
        .selected_account
        .as_ref()
        .or(report.last_account.as_ref());
    let (message, fix) = match primary {
        _ if report.accounts.is_empty() => (
            "nothing verified: there is no cache yet".to_owned(),
            "Start `gic` or run `gic sync`, then run `gic doctor --verify` again.".to_owned(),
        ),
        None => (
            "nothing verified: no account selected and no earlier session".to_owned(),
            "Pass --account login@host to name the account to verify.".to_owned(),
        ),
        Some(a) => (
            format!("nothing verified: there is no cache of {a} yet"),
            "Start `gic` or run `gic sync`, then run `gic doctor --verify` again.".to_owned(),
        ),
    };
    Check::warn("verify", message, Some(fix))
}

/// `verify:<account>`: drift warns; nothing differing is ok (NEX-92).
fn verify_check(account: &str, v: &VerifyState) -> Check {
    let id = format!("verify:{account}");
    let Some(r) = &v.result else {
        let p = v.error.as_ref();
        return Check::warn(
            id,
            format!(
                "cannot verify: {}",
                p.map_or("no answer", |p| p.message.as_str())
            ),
            p.and_then(|p| p.remediation.clone()),
        );
    };
    let section = r.section.as_ref().map_or(String::new(), |s| {
        if s.compared {
            format!(", section {} missing and {} extra", s.missing, s.extra)
        } else {
            ", section not compared (its list moved while read)".into()
        }
    });
    let summary = format!(
        "{} PRs ({} changed since, {} gone){section}, {} landed commits",
        r.prs.checked, r.prs.changed_since, r.prs.gone, r.landed.checked
    );
    if r.drift() == 0 {
        return Check::ok(id, format!("matches the host: {summary}"));
    }
    let fields: Vec<String> = r
        .prs
        .fields
        .iter()
        .map(|(f, n)| format!("{f} {n}"))
        .collect();
    Check::warn(
        id,
        format!(
            "differs from the host: {} PRs ({}), {} landed commits; {summary}",
            r.prs.drifted,
            fields.join(", "),
            r.landed.drifted
        ),
        Some(RESYNC.into()),
    )
}

/// The history file warns only when this gic cannot use it (ADR 0037):
/// a newer gic's file, or one it cannot read. Its numbers then say "not
/// read"; nothing else stops.
fn history_check(account: &str, h: &crate::history_file::Info) -> Option<Check> {
    let id = format!("history:{account}");
    if h.newer {
        return Some(Check::warn(
            id,
            "the history file is from a newer gic; this gic does not read or write it",
            Some("Update gic, or remove the file with `gic stats forget --confirm`.".into()),
        ));
    }
    h.error.as_ref().map(|e| {
        Check::warn(
            id,
            format!("the history file cannot be read: {e}"),
            Some(
                "Quit every gic, then remove the file with `gic stats forget --confirm`; \
                 gic starts a new one at its next sync."
                    .into(),
            ),
        )
    })
}

fn cache_check(a: &Account, sections: &[ConfiguredSection], now_ms: i64) -> Check {
    let check = cache_state_check(a, sections, now_ms);
    // Times in the future only matter when all else is fine.
    match a.cache.integrity.as_ref().map(|i| &i.future_times) {
        Some(future) if !future.is_empty() && check.status == Status::Ok => {
            let n: u64 = future.values().sum();
            Check::warn(
                check.id,
                format!(
                    "{n} stored time{} lie after now ({}): the clock went back, or was ahead; \
                     gic handles it",
                    if n == 1 { "" } else { "s" },
                    future.keys().cloned().collect::<Vec<_>>().join(", ")
                ),
                None,
            )
        }
        _ => check,
    }
}

fn cache_state_check(a: &Account, sections: &[ConfiguredSection], now_ms: i64) -> Check {
    let id = format!("cache:{}", a.account);
    let c = &a.cache;
    if let Some(p) = &c.error {
        return Check::fail(id, p);
    }
    if let Some(i) = &c.integrity {
        let damaged = |message: String| Problem {
            code: ErrorCode::Cache,
            message,
            remediation: Some(REBUILD.into()),
        };
        if !i.problems.is_empty() {
            let p = damaged(format!(
                "the cache file is damaged ({} found {} problem{})",
                i.check,
                i.problems.len(),
                if i.problems.len() == 1 { "" } else { "s" }
            ));
            return Check::fail(id, &p);
        }
        if !i.broken_refs.is_empty() {
            let n: u64 = i.broken_refs.values().sum();
            let p = damaged(format!(
                "the cache holds {n} reference{} to rows that are gone ({})",
                if n == 1 { "" } else { "s" },
                i.broken_refs.keys().cloned().collect::<Vec<_>>().join(", ")
            ));
            return Check::fail(id, &p);
        }
    }
    match c.schema {
        Some("older") => {
            return Check::warn(
                id,
                "the cache is from an older version; the next start upgrades it",
                None,
            );
        }
        Some("incompatible") => {
            return Check::warn(
                id,
                "the cache is from an incompatible version; the next start rebuilds it",
                None,
            );
        }
        _ => {}
    }
    // Each configured section, in order (NEX-153): a failed sync of any
    // of them warns, not only the review queue's.
    let states: Vec<(&ConfiguredSection, Option<&SectionState>)> = sections
        .iter()
        .map(|s| (s, c.sections.iter().find(|st| st.section == s.key)))
        .collect();
    let failed: Vec<(&ConfiguredSection, &SectionState, &String, i64)> = states
        .iter()
        .filter_map(|(cfg, st)| {
            let st = (*st)?;
            Some((
                *cfg,
                st,
                st.last_error_code.as_ref()?,
                st.last_attempt_at_ms?,
            ))
        })
        .collect();
    if let Some((cfg, st, code, at)) = failed.first() {
        let more = match failed.len() - 1 {
            0 => String::new(),
            n => format!("; {n} more section{} failed too", plural(n)),
        };
        return Check::warn(
            id,
            format!(
                "the last sync of {} failed ({code}) {}; {}{more}",
                cfg.title,
                ago(now_ms, *at),
                section_data(st, now_ms)
            ),
            Some(
                "Run `gic doctor --online` (or `:doctor --online` in gic) to test the \
                 token and the network."
                    .into(),
            ),
        );
    }
    // Some PRs could not be seen (NEX-63): say why and what to do.
    if let Some((cfg, st, h)) = states
        .iter()
        .find_map(|(cfg, st)| st.and_then(|st| Some((*cfg, st, st.hidden.as_ref()?))))
    {
        return Check::warn(
            id,
            format!(
                "{} {}; {} PR{} hidden: {}",
                cfg.title,
                section_data(st, now_ms),
                h.count,
                if h.count == 1 { "" } else { "s" },
                h.why
            ),
            Some(h.hint.clone()),
        );
    }
    let synced: Vec<(&ConfiguredSection, i64)> = states
        .iter()
        .filter_map(|(cfg, st)| Some((*cfg, st.and_then(|st| st.last_synced_at_ms)?)))
        .collect();
    let never = states.len() - synced.len();
    let Some(&(oldest, at)) = synced.iter().min_by_key(|(_, at)| *at) else {
        return Check::ok(id, "no section synced yet");
    };
    let mut message = if synced.len() == 1 {
        format!("{} data from {}", oldest.title, ago(now_ms, at))
    } else {
        format!(
            "{} sections, the oldest data from {} ({})",
            synced.len(),
            ago(now_ms, at),
            oldest.title
        )
    };
    if never > 0 {
        message.push_str(&format!(
            "; {never} section{} not synced yet",
            plural(never)
        ));
    }
    Check::ok(id, message)
}

/// How old a section's data is: "data from 2m ago" or "no data yet".
pub fn section_data(s: &SectionState, now_ms: i64) -> String {
    match s.last_synced_at_ms {
        Some(at) => format!("data from {}", ago(now_ms, at)),
        None => "no data yet".into(),
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

fn online_check(id: &str, c: &OnlineCheck, required: bool) -> Check {
    if let Some(p) = &c.error {
        return if required {
            Check::fail(id, p)
        } else {
            Check::warn(id, p.message.clone(), p.remediation.clone())
        };
    }
    let login = c.login.as_deref().unwrap_or("an unknown account");
    match c.scopes.as_deref() {
        // Classic tokens list their scopes; without `repo` a token sees no
        // private repositories. Fine-grained tokens list none.
        Some(scopes) if !scopes.is_empty() && !scopes.split(',').any(|s| s.trim() == "repo") => {
            Check::warn(
                id,
                format!(
                    "the token works for {login} but has no `repo` scope ({scopes}); private repositories stay hidden"
                ),
                Some("Run `gh auth refresh --scopes repo`.".into()),
            )
        }
        Some(scopes) if !scopes.is_empty() => Check::ok(
            id,
            format!("the token works for {login} (scopes: {scopes})"),
        ),
        _ => Check::ok(id, format!("the token works for {login}")),
    }
}

/// The exit status: 0 when nothing failed, else the first failed check's.
pub fn exit_status(report: &Report) -> u8 {
    report
        .checks
        .iter()
        .find(|c| c.status == Status::Fail)
        .and_then(|c| c.code)
        .map_or(0, ErrorCode::exit_status)
}

/// The cache files of every account on this machine, read without change.
pub fn accounts_from_caches(
    cache_root: &Path,
    full: bool,
    now_ms: i64,
) -> Vec<(PathBuf, crate::Result<CacheInfo>)> {
    crate::cache::inspect::find(cache_root)
        .into_iter()
        .map(|p| {
            let info = crate::cache::inspect::inspect(&p, full, now_ms);
            (p, info)
        })
        .collect()
}

/// What the TUI's doctor view shows (NEX-153).
#[derive(Debug, Clone)]
pub struct Shown {
    /// The flags it ran with.
    pub args: crate::grammar::DoctorArgs,
    pub report: Report,
    /// The text `gic doctor` prints, each line cleaned: what `y` copies.
    /// It holds the login and local paths, never a token.
    pub text: String,
}

type RunFn = dyn Fn(&crate::grammar::DoctorArgs) -> Report + Send + Sync;

/// Runs doctor for the TUI (NEX-153). The binary passes it in, as it does
/// `connect`: only the binary knows gh and the provider.
#[derive(Clone)]
pub struct Runner {
    run: std::sync::Arc<RunFn>,
    /// Shown as `~` in the text.
    home: Option<PathBuf>,
}

impl std::fmt::Debug for Runner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runner").finish_non_exhaustive()
    }
}

impl Runner {
    /// `run` gathers the facts, runs the network checks the flags ask
    /// for, and judges them: [`evaluate`] has run on what it returns.
    pub fn new(
        home: Option<PathBuf>,
        run: impl Fn(&crate::grammar::DoctorArgs) -> Report + Send + Sync + 'static,
    ) -> Self {
        Self {
            run: std::sync::Arc::new(run),
            home,
        }
    }

    /// Run it. Blocks on gh, files and the network: call it only on the
    /// blocking pool, never on an async worker or the UI loop.
    pub fn shown(&self, args: &crate::grammar::DoctorArgs) -> Shown {
        let report = (self.run)(args);
        let text = human(&report, self.home.as_deref(), ":doctor")
            .lines()
            .map(crate::text::clean)
            .collect::<Vec<_>>()
            .join("\n");
        Shown {
            args: args.clone(),
            report,
            text,
        }
    }
}

mod human;
pub use human::{human, label};

#[cfg(test)]
mod tests;
