//! The repo of a bare PR or issue number in the shell (NEX-245,
//! NEX-425), as gh finds it: `GH_REPO`, else the git checkout that holds
//! the current folder.
//!
//! Reads files only: the checkout's `.git` (a folder, or a file that
//! points to one, as in a worktree) and its `config`. It runs no git
//! command and writes nothing. Remote URLs and `GH_REPO` are the user's
//! text: a value that is not a repo is left out, never guessed.
//!
//! As git does, the search for `.git` stops at a `.git` that another
//! user owns ("dubious ownership") and does not go up into a folder of
//! `GIT_CEILING_DIRECTORIES`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use gic_proto::Host;

use crate::{Error, Result};

/// The most of a git config file gic reads; a real one is a few KB.
const CONFIG_CAP: u64 = 1024 * 1024;

/// A repo for a bare PR number, and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    /// `None`: the account's host (a `GH_REPO` without a host).
    pub host: Option<Host>,
    /// `owner/name`.
    pub full_name: String,
    /// For `meta.repo_from`: `GH_REPO`, or `git remote <name>`.
    pub from: String,
}

impl Found {
    /// The PR `number` of this repo, as `PrTarget::parse` reads it: a
    /// URL when the host is known, so a PR of another host is refused
    /// there, never read on the account's host.
    pub fn pr(&self, number: &str) -> String {
        match &self.host {
            Some(host) => format!("https://{host}/{}/pull/{number}", self.full_name),
            None => format!("{}#{number}", self.full_name),
        }
    }

    /// The issue `number` of this repo, as `IssueTarget::parse` reads it
    /// (NEX-425): a URL when the host is known, as [`pr`](Self::pr).
    pub fn issue(&self, number: &str) -> String {
        match &self.host {
            Some(host) => format!("https://{host}/{}/issues/{number}", self.full_name),
            None => format!("{}#{number}", self.full_name),
        }
    }
}

/// Whether `text` is a bare PR number (`123`), which needs a repo.
pub fn is_bare_number(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// `GH_REPO` as gh reads it: `[HOST/]OWNER/REPO`, or a repo URL (gh's
/// `git.IsURL`: a scheme, or scp-like `git@HOST:OWNER/REPO`). Unset or
/// empty: `None`. Anything else is a usage error that names it.
pub fn gh_repo(value: Option<&str>) -> Result<Option<Found>> {
    let Some(value) = value.map(str::trim).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let bad = || {
        Error::Usage(format!(
            "GH_REPO `{value}` is not a repo: use OWNER/REPO or HOST/OWNER/REPO, or unset it"
        ))
    };
    let (host, full_name) = if value.contains("://") || value.starts_with("git@") {
        let (host, full_name) = repo_of_url(value).ok_or_else(bad)?;
        (Some(host), full_name)
    } else {
        let parts: Vec<&str> = value.split('/').collect();
        match parts.as_slice() {
            [owner, repo] => (None, format!("{owner}/{repo}")),
            [host, owner, repo] => (
                Some(normal_host(host).ok_or_else(bad)?),
                format!("{owner}/{repo}"),
            ),
            _ => return Err(bad()),
        }
    };
    if !crate::grammar::is_repo_name(&full_name) {
        return Err(bad());
    }
    Ok(Some(Found {
        host,
        full_name,
        from: "GH_REPO".into(),
    }))
}

/// What the checkout of a folder says about the repo of a bare number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checkout {
    /// No checkout holds the folder, or no remote of it names a repo.
    None,
    /// The repo, on the account's host.
    Found(Found),
    /// Remotes name repos, but none on the account's host: their hosts.
    OtherHosts(Vec<Host>),
}

/// The repo of the git checkout that holds `dir`, as gh picks it. First,
/// as gh does, only the remotes on `host` (the account's host) count:
/// gh drops the remotes of hosts it is not logged in to, and with
/// `GH_HOST` all but that host's. Of those, the remote that `gh repo
/// set-default` marked (`remote.<name>.gh-resolved`: `base`, or the
/// `owner/repo` to use on that remote's host), else the first of
/// `upstream`, `github`, `origin` and then the other remotes by name.
/// Only remotes whose URL names a repo, and whose name has only git's
/// usual characters, count. `ceilings`: see [`ceilings`].
pub fn from_checkout(dir: &Path, host: &Host, ceilings: &[PathBuf]) -> Checkout {
    from_checkout_owned(dir, host, ceilings, owned_by_me)
}

fn from_checkout_owned(
    dir: &Path,
    host: &Host,
    ceilings: &[PathBuf],
    mine: impl Fn(&std::fs::Metadata) -> bool,
) -> Checkout {
    let Some(text) = config_file(dir, ceilings, mine).and_then(|c| read_capped(&c)) else {
        return Checkout::None;
    };
    let all: Vec<(String, (Host, String), Option<String>)> = remotes(&text)
        .into_iter()
        .filter(|r| is_remote_name(&r.name))
        .filter_map(|r| {
            let url = r.url.or(r.push_url)?;
            Some((r.name, repo_of_url(&url)?, r.resolved))
        })
        .collect();
    let mut others: Vec<Host> = Vec::new();
    let mut seen = HashSet::new();
    let mut remotes = Vec::new();
    for remote in all {
        if remote.1.0 == *host {
            remotes.push(remote);
        } else if seen.insert(remote.1.0.clone()) {
            others.push(remote.1.0.clone());
        }
    }
    if remotes.is_empty() {
        return if others.is_empty() {
            Checkout::None
        } else {
            Checkout::OtherHosts(others)
        };
    }
    let score = |name: &str| match name.to_ascii_lowercase().as_str() {
        "upstream" => 3,
        "github" => 2,
        "origin" => 1,
        _ => 0,
    };
    remotes.sort_by(|a, b| score(&b.0).cmp(&score(&a.0)).then_with(|| a.0.cmp(&b.0)));
    let found = |name: &str, host: Host, full_name: String| Found {
        host: Some(host),
        full_name,
        from: format!("git remote {name}"),
    };
    for (name, (host, full_name), resolved) in &remotes {
        match resolved.as_deref().map(str::trim) {
            Some("base") => return Checkout::Found(found(name, host.clone(), full_name.clone())),
            Some(other) if crate::grammar::is_repo_name(other) => {
                return Checkout::Found(found(name, host.clone(), other.to_owned()));
            }
            _ => {}
        }
    }
    let (name, (host, full_name), _) = remotes.swap_remove(0);
    Checkout::Found(found(&name, host, full_name))
}

/// `GIT_CEILING_DIRECTORIES` as git reads it: absolute folders, split as
/// `PATH` is; the search for `.git` never goes up into one. Other
/// entries are left out.
pub fn ceilings(value: Option<OsString>) -> Vec<PathBuf> {
    value
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|p| p.is_absolute())
                .collect()
        })
        .unwrap_or_default()
}

/// A remote name as git makes them, short: ASCII letters, digits and
/// `._-/`, at most 64 bytes. It goes to agents in `meta.repo_from`;
/// another name is the config's own text, and the remote is left out.
fn is_remote_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
}

/// Whether the current user owns the file, as git asks before it trusts
/// a checkout. Unix only: elsewhere, yes.
pub(crate) fn owned_by_me(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        meta.uid() == rustix::process::geteuid().as_raw()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// The config file of the checkout that holds `dir`: the nearest `.git`
/// above it, a folder or a `gitdir:` file (a worktree or a submodule).
/// A worktree's remotes are in the main checkout's config, which its
/// `commondir` file names. As git does: a `.git` (or the folder that
/// holds it, or its git folder) that `mine` refuses stops the search,
/// and it does not go up into a folder of `ceilings`.
fn config_file(
    dir: &Path,
    ceilings: &[PathBuf],
    mine: impl Fn(&std::fs::Metadata) -> bool,
) -> Option<PathBuf> {
    let owned = |path: &Path, follow: bool| {
        let meta = if follow {
            std::fs::metadata(path)
        } else {
            std::fs::symlink_metadata(path)
        };
        meta.is_ok_and(|m| mine(&m))
    };
    for at in dir.ancestors() {
        if at != dir && ceilings.iter().any(|c| c == at) {
            return None;
        }
        let dot_git = at.join(".git");
        let git_dir = if dot_git.is_dir() {
            dot_git.clone()
        } else if dot_git.is_file() {
            let text = read_capped(&dot_git)?;
            let target = text.lines().next()?.strip_prefix("gitdir:")?.trim();
            if is_network_path(target) {
                return None;
            }
            at.join(target)
        } else {
            continue;
        };
        if !(owned(at, true) && owned(&dot_git, false) && owned(&git_dir, true)) {
            tracing::info!(
                "{} is owned by another user: not a checkout to read",
                dot_git.display()
            );
            return None;
        }
        let common = match read_capped(&git_dir.join("commondir")) {
            Some(text) if is_network_path(text.trim()) => return None,
            Some(text) => git_dir.join(text.trim()),
            None => git_dir,
        };
        return Some(common.join("config"));
    }
    None
}

/// `\\host\share` or `\\?\…` of Windows: only to look at one can send the
/// user's login to that host. An archive can hold a `.git` that names one.
fn is_network_path(path: &str) -> bool {
    let slash = |c: char| c == '\\' || c == '/';
    path.starts_with(slash) && path[1..].starts_with(slash)
}

/// A regular file's text, at most [`CONFIG_CAP`] bytes. Never opens a
/// FIFO or a device, which could block. A byte that is not UTF-8 becomes
/// U+FFFD, so one odd byte in a comment does not lose the file.
fn read_capped(path: &Path) -> Option<String> {
    use std::io::Read;
    if !std::fs::metadata(path).ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(CONFIG_CAP)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// One `[remote "name"]` section: its first `url`, its first `pushurl`
/// (gh's fallback when there is no `url`) and its `gh-resolved`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Remote {
    name: String,
    url: Option<String>,
    push_url: Option<String>,
    resolved: Option<String>,
}

/// The remotes of a git config file, in file order. Git's syntax as far
/// as remotes need it: `[remote "name"]` and the old `[remote.name]`,
/// keys in any case, quoted values, and `#` or `;` comments. A section
/// that comes twice adds to the first.
fn remotes(text: &str) -> Vec<Remote> {
    let mut out: Vec<Remote> = Vec::new();
    // Where each name is: a config can hold thousands (#1022).
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut current: Option<usize> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            current = remote_name(line).map(|name| {
                *places.entry(name).or_insert_with_key(|name| {
                    out.push(Remote {
                        name: name.clone(),
                        ..Remote::default()
                    });
                    out.len() - 1
                })
            });
            continue;
        }
        let Some(i) = current else { continue };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value_of(value);
        match key.trim().to_ascii_lowercase().as_str() {
            "url" if out[i].url.is_none() => out[i].url = Some(value),
            "pushurl" if out[i].push_url.is_none() => out[i].push_url = Some(value),
            "gh-resolved" => out[i].resolved = Some(value),
            _ => {}
        }
    }
    out
}

/// The remote a section header names, if it is a remote's.
fn remote_name(header: &str) -> Option<String> {
    let inner = header.strip_prefix('[')?.split(']').next()?.trim();
    if let Some((section, sub)) = inner.split_once(char::is_whitespace) {
        if !section.eq_ignore_ascii_case("remote") {
            return None;
        }
        let sub = sub.trim().strip_prefix('"')?.strip_suffix('"')?;
        return Some(sub.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    let (section, sub) = inner.split_once('.')?;
    section
        .eq_ignore_ascii_case("remote")
        .then(|| sub.to_ascii_lowercase())
}

/// A config value: quotes removed, `\"` and `\\` read, and a comment
/// outside quotes cut off.
fn value_of(raw: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut chars = raw.trim().chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => quoted = !quoted,
            '\\' => match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some(other) => out.push(other),
                None => {}
            },
            '#' | ';' if !quoted => break,
            c => out.push(c),
        }
    }
    out.trim().to_owned()
}

/// The host and `owner/name` of a remote URL: `https://host/o/r(.git)`,
/// `ssh://[user@]host[:port]/o/r`, `git://…`, `git+https://…` (gh reads
/// it as https), or scp-like `[user@]host:o/r`. A local path or any
/// other shape is `None`.
fn repo_of_url(url: &str) -> Option<(Host, String)> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let known = [
            "https",
            "http",
            "ssh",
            "git",
            "git+ssh",
            "ssh+git",
            "git+https",
        ];
        if !known.contains(&scheme.to_ascii_lowercase().as_str()) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        let host = authority.rsplit('@').next()?;
        let host = host.split(':').next()?;
        (host, path)
    } else {
        // scp-like: a `:` before any `/`.
        let (left, path) = url.split_once(':')?;
        if left.contains('/') || left.is_empty() {
            return None;
        }
        (left.rsplit('@').next()?, path)
    };
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    if !crate::grammar::is_repo_name(path) {
        return None;
    }
    Some((normal_host(host)?, path.to_owned()))
}

/// A host as gh normalizes it: lower case; `ssh.github.com` (git over
/// port 443) and `www.github.com` are github.com.
fn normal_host(host: &str) -> Option<Host> {
    let host = Host::parse(host).ok()?;
    if host.domain().ends_with(".github.com") {
        return Some(Host::github_com());
    }
    Some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(url: &str) -> Option<String> {
        repo_of_url(url).map(|(h, r)| format!("{h} {r}"))
    }

    #[test]
    fn remote_urls_name_their_repo() {
        for (url, want) in [
            ("https://github.com/cli/cli.git", "github.com cli/cli"),
            ("https://github.com/cli/cli", "github.com cli/cli"),
            ("https://user@GitHub.com/cli/cli/", "github.com cli/cli"),
            ("git@github.com:cli/cli.git", "github.com cli/cli"),
            (
                "ssh://git@ssh.github.com:443/cli/cli.git",
                "github.com cli/cli",
            ),
            ("git://github.com/o/r.git", "github.com o/r"),
            ("git@ghe.corp:org/app.git", "ghe.corp org/app"),
            ("https://ghe.corp:8443/org/app", "ghe.corp org/app"),
            ("git+https://github.com/o/r.git", "github.com o/r"),
        ] {
            assert_eq!(repo(url).as_deref(), Some(want), "{url}");
        }
        for url in [
            "/srv/git/app.git",
            "../app",
            "file:///srv/git/o/r.git",
            "https://gitlab.com/group/sub/app.git",
            "C:/repos/o/r",
            "",
        ] {
            assert_eq!(repo(url), None, "{url}");
        }
    }

    #[test]
    fn gh_repo_reads_host_owner_repo() {
        let read = |v| gh_repo(Some(v)).unwrap().unwrap();
        let f = read("cli/cli");
        assert_eq!((&f.host, f.full_name.as_str()), (&None, "cli/cli"));
        assert_eq!(f.pr("12"), "cli/cli#12");
        assert_eq!(f.issue("12"), "cli/cli#12");
        let f = read("GHE.corp/org/app");
        assert_eq!(f.host.as_ref().map(Host::domain), Some("ghe.corp"));
        assert_eq!(f.pr("12"), "https://ghe.corp/org/app/pull/12");
        // NEX-425: an issue of that repo, as `IssueTarget::parse` reads it.
        assert_eq!(f.issue("12"), "https://ghe.corp/org/app/issues/12");
        let parsed = crate::grammar::IssueTarget::parse(&f.issue("12")).unwrap();
        assert!(
            matches!(&parsed, crate::grammar::IssueTarget::Ref { host: Some(h), full_name, number: 12 }
                if h.domain() == "ghe.corp" && full_name == "org/app"),
            "{parsed:?}"
        );
        let f = read("https://github.com/o/r");
        assert_eq!(f.pr("3"), "https://github.com/o/r/pull/3");
        // gh takes a remote URL too: scp-like with `git@`.
        let f = read("git@github.com:o/r.git");
        assert_eq!(f.pr("3"), "https://github.com/o/r/pull/3");
        assert_eq!(gh_repo(None).unwrap(), None);
        assert_eq!(gh_repo(Some(" ")).unwrap(), None);
        for bad in ["cli", "a/b/c/d", "o/r#1", "https://x/y"] {
            let err = gh_repo(Some(bad)).unwrap_err();
            assert_eq!(err.code(), crate::ErrorCode::Usage, "{bad}");
            assert!(err.to_string().contains("GH_REPO"), "{err}");
        }
    }

    #[test]
    fn config_remotes_parse_as_git_writes_them() {
        let text = "[core]\n\turl = https://not/a/remote\n\
                    [remote \"origin\"]\n\turl = git@github.com:me/fork.git\n\
                    \tfetch = +refs/heads/*:refs/remotes/origin/*\n\
                    [Remote \"up\\\"q\"] # a comment\n\tURL = \"https://github.com/o/r\" ; note\n\
                    [remote.Old]\n\turl = https://github.com/o/old\n\
                    [remote \"origin\"]\n\tgh-resolved = base\n\
                    [remote \"push\"]\n\tpushurl = git@github.com:o/push.git\n";
        let r = remotes(text);
        let names: Vec<&str> = r.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, ["origin", "up\"q", "old", "push"]);
        assert_eq!(r[3].push_url.as_deref(), Some("git@github.com:o/push.git"));
        assert_eq!(r[0].url.as_deref(), Some("git@github.com:me/fork.git"));
        assert_eq!(r[0].resolved.as_deref(), Some("base"));
        assert_eq!(r[1].url.as_deref(), Some("https://github.com/o/r"));
    }

    /// A checkout in a test folder: `.git/config` with `config`.
    fn checkout(name: &str, config: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("gic-local-repo-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join("src/deep")).unwrap();
        std::fs::write(root.join(".git/config"), config).unwrap();
        root
    }

    fn shown(checkout: Checkout) -> Option<String> {
        match checkout {
            Checkout::Found(f) => Some(format!("{} {} {}", f.from, f.host.unwrap(), f.full_name)),
            Checkout::OtherHosts(hosts) => Some(format!("other hosts {hosts:?}")),
            Checkout::None => None,
        }
    }

    #[test]
    fn a_checkout_picks_the_remote_as_gh_does() {
        let pick = |name, config: &str| {
            let root = checkout(name, config);
            let found = from_checkout(&root.join("src/deep"), &Host::github_com(), &[]);
            let _ = std::fs::remove_dir_all(&root);
            shown(found)
        };
        let both = "[remote \"origin\"]\n\turl = git@github.com:me/fork.git\n\
                    [remote \"upstream\"]\n\turl = https://github.com/cli/cli.git\n";
        assert_eq!(
            pick("upstream", both).as_deref(),
            Some("git remote upstream github.com cli/cli")
        );
        // `gh repo set-default` wins, with `base` or with a repo.
        let set = format!("{both}[remote \"origin\"]\n\tgh-resolved = base\n");
        assert_eq!(
            pick("base", &set).as_deref(),
            Some("git remote origin github.com me/fork")
        );
        let set = format!("{both}[remote \"origin\"]\n\tgh-resolved = cli/other\n");
        assert_eq!(
            pick("resolved", &set).as_deref(),
            Some("git remote origin github.com cli/other")
        );
        let others = "[remote \"zeta\"]\n\turl = https://github.com/z/z\n\
                      [remote \"alpha\"]\n\turl = /srv/local.git\n\
                      [remote \"beta\"]\n\turl = https://github.com/b/b\n";
        assert_eq!(
            pick("others", others).as_deref(),
            Some("git remote beta github.com b/b")
        );
        assert_eq!(pick("none", "[core]\n\tbare = false\n"), None);
        // A remote with only a push URL counts, as in gh; a remote name
        // with other characters does not.
        let push = "[remote \"origin\"]\n\tpushurl = git@github.com:o/p.git\n";
        assert_eq!(
            pick("push", push).as_deref(),
            Some("git remote origin github.com o/p")
        );
        let odd = "[remote \"up\\u001b[2J\"]\n\turl = https://github.com/o/odd\n";
        assert_eq!(pick("odd", odd), None);
        // One byte that is not UTF-8 loses nothing.
        let root = checkout("latin1", "");
        let mut bytes = b"# caf\xe9\n".to_vec();
        bytes.extend_from_slice(b"[remote \"origin\"]\n\turl = https://github.com/o/r\n");
        std::fs::write(root.join(".git/config"), bytes).unwrap();
        let found = from_checkout(&root, &Host::github_com(), &[]);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            shown(found).as_deref(),
            Some("git remote origin github.com o/r")
        );
    }

    /// NEX-245, review of #605: as gh does, only the remotes on the
    /// account's host count, before the order and `gh-resolved`. With
    /// none there, the hosts the remotes name are said.
    #[test]
    fn only_remotes_on_the_accounts_host_count() {
        let pick = |name, host: &str, config: &str| {
            let root = checkout(name, config);
            let host = Host::parse(host).unwrap();
            let found = from_checkout(&root.join("src/deep"), &host, &[]);
            let _ = std::fs::remove_dir_all(&root);
            shown(found)
        };
        let mixed = "[remote \"origin\"]\n\turl = https://github.com/cli/cli.git\n\
                     [remote \"upstream\"]\n\turl = git@gitlab.com:o/r.git\n\
                     [remote \"github\"]\n\turl = git@work-alias:o/r.git\n\
                     [remote \"ghe\"]\n\turl = https://ghe.corp/org/app\n\
                     [remote \"ghe\"]\n\tgh-resolved = base\n";
        assert_eq!(
            pick("hosts-gh", "github.com", mixed).as_deref(),
            Some("git remote origin github.com cli/cli")
        );
        assert_eq!(
            pick("hosts-ghe", "ghe.corp", mixed).as_deref(),
            Some("git remote ghe ghe.corp org/app")
        );
        let elsewhere = "[remote \"origin\"]\n\turl = git@gitlab.com:o/r.git\n\
                         [remote \"ghe\"]\n\turl = https://ghe.corp/org/app\n";
        assert_eq!(
            pick("hosts-none", "github.com", elsewhere).as_deref(),
            Some(r#"other hosts [Host("gitlab.com"), Host("ghe.corp")]"#)
        );
    }

    /// NEX-245, review of #605: as git does, a `.git` another user owns
    /// is no checkout to read, and the search stops there; it never goes
    /// up into a folder of GIT_CEILING_DIRECTORIES; a FIFO is never
    /// opened.
    #[test]
    fn the_search_for_git_stops_where_git_stops() {
        let root = checkout(
            "ceiling",
            "[remote \"origin\"]\n\turl = https://github.com/o/r\n",
        );
        let deep = root.join("src/deep");
        let gh = Host::github_com();
        let found = |dir: &Path, ceilings: &[PathBuf]| shown(from_checkout(dir, &gh, ceilings));
        assert!(found(&deep, &[]).is_some());
        assert_eq!(found(&deep, std::slice::from_ref(&root)), None);
        assert_eq!(found(&deep, &[root.join("src")]), None);
        // The ceiling itself is read when the search starts there.
        assert!(found(&root, std::slice::from_ref(&root)).is_some());
        assert!(found(&deep, &[root.join("other")]).is_some());
        let theirs = from_checkout_owned(&deep, &gh, &[], |_| false);
        assert_eq!(theirs, Checkout::None);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(
            ceilings(Some(
                std::env::join_paths([root.clone(), "rel".into()]).unwrap()
            )),
            vec![root]
        );
    }

    /// Review of #605: a FIFO in place of the config is never opened; an
    /// open would wait for a writer for ever.
    #[cfg(unix)]
    #[test]
    fn a_fifo_config_is_not_read() {
        let root = checkout("fifo", "");
        let config = root.join(".git/config");
        std::fs::remove_file(&config).unwrap();
        let made = std::process::Command::new("mkfifo")
            .arg(&config)
            .status()
            .unwrap();
        assert!(made.success());
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = root.clone();
        std::thread::spawn(move || {
            let _ = tx.send(from_checkout(&dir, &Host::github_com(), &[]));
        });
        let found = rx.recv_timeout(std::time::Duration::from_secs(5));
        if found.is_err() {
            // Let the stuck open end, so the test process can exit.
            let _ = std::fs::write(&config, "");
        }
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.expect("the read waited on the FIFO"), Checkout::None);
    }

    #[test]
    fn a_worktree_reads_the_main_checkouts_remotes() {
        let main = checkout(
            "worktree-main",
            "[remote \"origin\"]\n\turl = https://github.com/o/r.git\n",
        );
        let git_dir = main.join(".git/worktrees/wt");
        std::fs::create_dir_all(&git_dir).unwrap();
        std::fs::write(git_dir.join("commondir"), "../..\n").unwrap();
        let wt = main.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", git_dir.display())).unwrap();
        let Checkout::Found(found) = from_checkout(&wt, &Host::github_com(), &[]) else {
            panic!("no repo in the worktree");
        };
        let _ = std::fs::remove_dir_all(&main);
        assert_eq!(
            (found.from.as_str(), found.full_name.as_str()),
            ("git remote origin", "o/r")
        );
    }

    /// Security audit 2026-12-30: on Windows, only to look at a network
    /// path can send the user's login to its host.
    #[test]
    fn a_git_file_never_names_a_network_path() {
        for path in [
            r"\\host\share",
            "//host/share",
            r"\/host/share",
            r"\\?\C:\x",
        ] {
            assert!(is_network_path(path), "{path}");
        }
        for path in [
            "/home/u/r/.git",
            r"C:\src\r\.git",
            "../.git/modules/m",
            r"\src",
            "/",
            "",
            "é",
        ] {
            assert!(!is_network_path(path), "{path}");
        }
    }

    #[test]
    fn a_bare_number_is_digits_only() {
        assert!(is_bare_number("123") && is_bare_number(" 7 "));
        for not in ["", "#1", "o/r#1", "1a", "-1"] {
            assert!(!is_bare_number(not), "{not}");
        }
    }

    /// #1022: 24,000 remotes took 2.2 s, on each start in that folder.
    #[test]
    fn a_config_with_thousands_of_remotes_reads_fast() {
        use std::fmt::Write as _;
        let mut text = String::new();
        for i in 0..20_000 {
            writeln!(text, "[remote \"r{i}\"]\nurl = https://h/o/r{i}").unwrap();
        }
        text.push_str("[remote \"r7\"]\ngh-resolved = base\n");
        let start = std::time::Instant::now();
        let read = remotes(&text);
        let took = start.elapsed();
        assert_eq!(read.len(), 20_000);
        assert_eq!(
            read[7].resolved.as_deref(),
            Some("base"),
            "a second section adds"
        );
        assert!(took < std::time::Duration::from_millis(700), "{took:?}");
    }
}
