//! The host's web page of a PR, a commit or a push, and a browser to open
//! it (NEX-70). Line comments, merge and CI logs are better in the browser.
//!
//! A URL is built only from checked parts: the host, `owner/name`, a
//! number, object IDs. Never from host text, with one exception: a file's
//! path, percent-encoded (`Page::Blob`, NEX-301) or as its SHA-256
//! (`Page::InDiff`). The browser starts as gh
//! starts it: `GH_BROWSER`, then `BROWSER`, then the system's opener; no
//! shell, the URL as the last argument, and no terminal (streams go to
//! null), so a launcher cannot write over the screen.

use std::process::{Command, Stdio};
use std::time::Duration;

use gic_proto::{Host, is_oid};

use crate::session::CopyWhat;

/// A page of the host's web site.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    /// A PR, or its Files tab.
    Pr {
        repo: String,
        number: u64,
        files: bool,
    },
    Commit {
        repo: String,
        oid: String,
    },
    /// One check run's page (`/runs/<id>`, GitHub's own address for it),
    /// else the PR's Checks tab (NEX-31). Never a check's own link: that
    /// is host text and can point anywhere.
    Checks {
        repo: String,
        number: u64,
        check_run: Option<u64>,
    },
    /// A workflow run's page, or one job's in it (NEX-290): a landing
    /// with no PR has no Checks tab. Built from IDs, never a link of the
    /// host's.
    Run {
        repo: String,
        run_id: u64,
        job: Option<u64>,
    },
    /// A PR's Commits tab (NEX-33): `o` on the tree's PR-level rows.
    PrCommits {
        repo: String,
        number: u64,
    },
    /// The change from one commit to another (two dots), as GitHub links
    /// a force push: two versions of a PR (NEX-233), and what a push in
    /// the activity feed changed (NEX-244). Three dots would diff from
    /// the merge base and show the base's changes too.
    Range {
        repo: String,
        from: String,
        to: String,
    },
    /// An issue (NEX-422).
    Issue {
        repo: String,
        number: u64,
    },
    /// A file at one commit, at lines of it (NEX-301): a diff's hunk.
    /// The path is host text; `url` encodes it.
    Blob {
        repo: String,
        oid: String,
        path: String,
        /// The first and the last line; the same one for one line.
        lines: (u32, u32),
    },
    /// A comment of a review thread, by its database ID (NEX-301).
    Comment {
        repo: String,
        number: u64,
        comment: u64,
    },
    /// A file in a page that shows a diff (a PR's files, a commit or a
    /// range), at a line of it when one is known. GitHub names the file by
    /// the SHA-256 of its path, the new one of a renamed file (read from
    /// its pages, 2027-01-02). The path is host text; only its hash goes
    /// into the URL.
    InDiff {
        page: Box<Page>,
        path: String,
        line: Option<DiffLine>,
    },
}

/// A line of a diff on GitHub's page, by its number on one side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffLine {
    Old(u32),
    New(u32),
}

/// Before the SHA-256 in `Page::InDiff`'s URL.
const PLACE: &str = "#diff-";

/// `url` without the place in a diff that `Page::InDiff` adds.
pub fn without_place(url: &str) -> &str {
    url.split_once(PLACE).map_or(url, |(page, _)| page)
}

/// A longer encoded path has no link: terminals leave out a link of more
/// than about 2,000 bytes (VTE: 2,083).
const MAX_PATH: usize = 1_800;

/// A file's path as it goes into a URL: each byte but ASCII letters,
/// digits, `-`, `_`, `.` and `/` as `%XX`. `None` for a path with an empty
/// part, `.` or `..`: a browser would make another address of it.
fn encoded_path(path: &str) -> Option<String> {
    path.split('/')
        .all(|part| !matches!(part, "" | "." | ".."))
        .then_some(())?;
    // GitHub's text for bytes that are not UTF-8: no page has that name.
    (!path.contains('\u{fffd}')).then_some(())?;
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-_./".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    (out.len() <= MAX_PATH).then_some(out)
}

/// `owner/name` with only the characters the host allows in them.
fn checked_repo(repo: &str) -> Option<&str> {
    let (owner, name) = repo.split_once('/')?;
    let part = |s: &str| {
        !s.is_empty()
            && s != "."
            && s != ".."
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    (part(owner) && part(name)).then_some(repo)
}

/// A branch name that is safe to paste into a shell or git (NEX-170):
/// ASCII letters, digits and `/ . _ -`; not starting with `-` (an
/// option); and, as `git check-ref-format` asks, no `..`, no part that is
/// empty or starts with `.` (`git checkout .` drops every change), no end
/// in `/`, `.` or `.lock`. The name is host text; anything else is not
/// copied, and never cleaned or changed into another name.
pub fn checked_branch(name: &str) -> Option<&str> {
    let ok = !name.starts_with('-')
        && !name.contains("..")
        && !name.ends_with('.')
        && !name.ends_with(".lock")
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        && name
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.'));
    ok.then_some(name)
}

/// The page's URL on `host`, or `None` if a part does not pass its check.
pub fn url(page: &Page, host: &Host) -> Option<String> {
    let base = |repo: &str| checked_repo(repo).map(|r| format!("https://{host}/{r}"));
    match page {
        Page::Pr {
            repo,
            number,
            files,
        } => {
            let tab = if *files { "/files" } else { "" };
            (*number > 0).then_some(())?;
            Some(format!("{}/pull/{number}{tab}", base(repo)?))
        }
        Page::Checks {
            repo,
            number,
            check_run,
        } => {
            (*number > 0).then_some(())?;
            Some(match check_run {
                Some(id) => format!("{}/runs/{id}", base(repo)?),
                None => format!("{}/pull/{number}/checks", base(repo)?),
            })
        }
        Page::Commit { repo, oid } => {
            is_oid(oid).then_some(())?;
            Some(format!("{}/commit/{oid}", base(repo)?))
        }
        Page::Run { repo, run_id, job } => {
            (*run_id > 0).then_some(())?;
            let run = format!("{}/actions/runs/{run_id}", base(repo)?);
            Some(match job {
                Some(id) => format!("{run}/job/{id}"),
                None => run,
            })
        }
        Page::PrCommits { repo, number } => {
            (*number > 0).then_some(())?;
            Some(format!("{}/pull/{number}/commits", base(repo)?))
        }
        Page::Range { repo, from, to } => {
            (is_oid(from) && is_oid(to)).then_some(())?;
            Some(format!("{}/compare/{from}..{to}", base(repo)?))
        }
        Page::Issue { repo, number } => {
            (*number > 0).then_some(())?;
            Some(format!("{}/issues/{number}", base(repo)?))
        }
        Page::Blob {
            repo,
            oid,
            path,
            lines: (first, last),
        } => {
            (is_oid(oid) && *first > 0 && first <= last).then_some(())?;
            let lines = if first == last {
                format!("L{first}")
            } else {
                format!("L{first}-L{last}")
            };
            let path = encoded_path(path)?;
            Some(format!("{}/blob/{oid}/{path}#{lines}", base(repo)?))
        }
        Page::Comment {
            repo,
            number,
            comment,
        } => {
            (*number > 0 && *comment > 0).then_some(())?;
            Some(format!(
                "{}/pull/{number}#discussion_r{comment}",
                base(repo)?
            ))
        }
        Page::InDiff { page, path, line } => {
            matches!(
                **page,
                Page::Pr { files: true, .. } | Page::Commit { .. } | Page::Range { .. }
            )
            .then_some(())?;
            // GitHub's text for bytes that are not UTF-8: another path.
            (!path.is_empty() && !path.contains('\u{fffd}')).then_some(())?;
            let line = match line {
                None => String::new(),
                Some(DiffLine::Old(0) | DiffLine::New(0)) => return None,
                Some(DiffLine::Old(n)) => format!("L{n}"),
                Some(DiffLine::New(n)) => format!("R{n}"),
            };
            let file = crate::sha256::hex(path);
            Some(format!("{}{PLACE}{file}{line}", url(page, host)?))
        }
    }
}

/// The page as GitHub links it in text (NEX-84): `owner/name#123` for a
/// PR and its checks, `owner/name@` and 12 hex digits for a commit, both
/// ends for a push, and `owner/name run 123` for a run, which GitHub has
/// no text form for. `None` if a part does not pass its check.
pub fn label(page: &Page) -> Option<String> {
    let short = |oid: &str| is_oid(oid).then(|| oid[..12].to_owned());
    match page {
        Page::Pr { repo, number, .. }
        | Page::Checks { repo, number, .. }
        | Page::PrCommits { repo, number }
        | Page::Comment { repo, number, .. }
        | Page::Issue { repo, number } => {
            (*number > 0).then_some(())?;
            Some(format!("{}#{number}", checked_repo(repo)?))
        }
        Page::Commit { repo, oid } => Some(format!("{}@{}", checked_repo(repo)?, short(oid)?)),
        Page::Run { repo, run_id, .. } => {
            (*run_id > 0).then_some(())?;
            Some(format!("{} run {run_id}", checked_repo(repo)?))
        }
        Page::Range { repo, from, to } => Some(format!(
            "{}@{}..{}",
            checked_repo(repo)?,
            short(from)?,
            short(to)?
        )),
        Page::InDiff { page, .. } => label(page),
        // Only a link of the terminal: nothing copies it.
        Page::Blob { .. } => None,
    }
}

/// The PR a page names: its checked `owner/name` and number.
fn pr_of(page: &Page) -> Option<(&str, u64)> {
    match page {
        Page::Pr { repo, number, .. }
        | Page::Checks { repo, number, .. }
        | Page::PrCommits { repo, number }
            if *number > 0 =>
        {
            Some((checked_repo(repo)?, *number))
        }
        Page::InDiff { page, .. } => pr_of(page),
        _ => None,
    }
}

/// `login@host` as a word of a shell: only characters that no shell reads.
fn checked_account(account: &str) -> Option<&str> {
    let (login, host) = account.split_once('@')?;
    let login_ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let host_ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':');
    let ok = login.starts_with(|c: char| c.is_ascii_alphanumeric())
        && !host.is_empty()
        && login.bytes().all(login_ok)
        && host.bytes().all(host_ok);
    ok.then_some(account)
}

/// The text `y` copies (NEX-84, NEX-158). Everything but a title is built
/// from checked parts; a title is host text and is cleaned, so it holds no
/// newline that a shell would run on paste. `None` when a part does not
/// pass its check, the page names no PR, or the URL has no host.
pub fn copy_text(page: &Page, what: &CopyWhat, host: Option<&Host>) -> Option<String> {
    match what {
        CopyWhat::Url => url(page, host?).map(|u| without_place(&u).to_owned()),
        CopyWhat::Place => match page {
            Page::InDiff { .. } => url(page, host?),
            _ => None,
        },
        CopyWhat::Label => label(page),
        CopyWhat::Number => pr_of(page).map(|(_, n)| format!("#{n}")),
        CopyWhat::Checkout => {
            let (repo, n) = pr_of(page)?;
            // gh takes `[HOST/]OWNER/REPO`; github.com is its default.
            Some(match host.filter(|h| !h.is_github_com()) {
                Some(h) => format!("gh pr checkout {n} -R {h}/{repo}"),
                None => format!("gh pr checkout {n} -R {repo}"),
            })
        }
        CopyWhat::AgentContext(account) => {
            let (repo, number) = pr_of(page)?;
            // The URL names its host; a ref is of the shell's (`GH_HOST`).
            let pr = Page::Pr {
                repo: repo.to_owned(),
                number,
                files: false,
            };
            let url = url(&pr, host?)?;
            let account = match account.as_deref().map(checked_account) {
                None => String::new(),
                Some(Some(a)) => format!(" --account {a}"),
                // Never the command without the account it needs.
                Some(None) => return None,
            };
            Some(format!("gic agent-context '{url}'{account}"))
        }
        CopyWhat::Branch(name) => {
            pr_of(page)?;
            checked_branch(name).map(str::to_owned)
        }
        CopyWhat::Text(text) => Some(text.clone()),
        CopyWhat::Title(title) => {
            pr_of(page)?;
            let title = crate::text::clean(title);
            let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
            (!title.is_empty()).then_some(title)
        }
    }
}

/// What starting the browser did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Started,
    /// Linux with no display (an SSH session): nothing was started; the
    /// user opens the URL where they are.
    NoDisplay,
}

/// What the choice of browser depends on, read once per `o`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Env {
    pub gh_browser: Option<String>,
    pub browser: Option<String>,
    /// `DISPLAY` or `WAYLAND_DISPLAY` is set.
    pub display: bool,
    /// Windows Subsystem for Linux: `wslview` opens the Windows browser.
    pub wsl: bool,
}

impl Env {
    pub fn read() -> Self {
        let set = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self {
            gh_browser: set("GH_BROWSER"),
            browser: set("BROWSER"),
            display: set("DISPLAY").is_some() || set("WAYLAND_DISPLAY").is_some(),
            wsl: set("WSL_DISTRO_NAME").is_some(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    pub fn this() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// Whether `url` has the shape `url` builds: https, then only letters,
/// digits, `-_./:` and, for a file's path, `%` and two hex digits; at its
/// end `#` and lines of a file, a comment or a place in a diff. Checked again where it
/// leaves gic (a command line, a terminal link), so no escape, quote or
/// space can reach it.
pub fn is_built(url: &str) -> bool {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    let line = |s: &str| s.strip_prefix('L').is_some_and(number);
    let place = |s: &str| {
        let hex = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        s.is_ascii()
            && s.len() >= 64
            && s.as_bytes()[..64].iter().all(hex)
            && (s.len() == 64 || s[64..].strip_prefix(['L', 'R']).is_some_and(number))
    };
    let (page, at) = match url.split_once('#') {
        Some((page, at)) => (page, Some(at)),
        None => (url, None),
    };
    let mut parts = page.split('%');
    let plain = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./:".contains(&b))
    };
    page.starts_with("https://")
        && parts.next().is_some_and(plain)
        && parts.all(|p| {
            let hex = |b: &u8| matches!(b, b'0'..=b'9' | b'A'..=b'F');
            p.len() >= 2 && p.as_bytes()[..2].iter().all(hex) && plain(p)
        })
        && at.is_none_or(|at| match at.split_once('-') {
            Some(("diff", at)) => place(at),
            Some((a, b)) => line(a) && line(b),
            None => line(at) || at.strip_prefix("discussion_r").is_some_and(number),
        })
}

/// The command that opens `url`, as its words. `Ok(None)`: no display.
/// `on_path` says whether a program is on `PATH`.
pub fn command(
    url: &str,
    env: &Env,
    os: Os,
    on_path: &dyn Fn(&str) -> bool,
) -> Result<Option<Vec<String>>, String> {
    // Built by `url`: https and checked parts, never an option or a shell
    // word. Checked again, as this is what reaches a command line.
    // A `%` is for links of the terminal only: `cmd` reads `%NAME%`.
    if !is_built(url) || url.contains('%') {
        return Err("not a page gic builds".into());
    }
    if let Some(launcher) = env.gh_browser.as_ref().or(env.browser.as_ref()) {
        let mut words =
            crate::child::words(launcher).ok_or("GH_BROWSER or BROWSER does not parse as words")?;
        if words.is_empty() {
            return Err("GH_BROWSER or BROWSER is empty".into());
        }
        words.push(url.into());
        return Ok(Some(words));
    }
    let words = |w: &[&str]| w.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    match os {
        Os::Mac => Ok(Some(words(&["open", url]))),
        // `start` is a cmd built-in. The URL holds no cmd special
        // characters (checked above); the empty title keeps `start` from
        // reading the URL as one.
        Os::Windows => Ok(Some(words(&["cmd", "/C", "start", "", url]))),
        Os::Linux if !env.display && !env.wsl => Ok(None),
        Os::Linux => {
            let order: &[&str] = if env.wsl {
                &["wslview", "xdg-open", "x-www-browser", "www-browser"]
            } else {
                &["xdg-open", "x-www-browser", "www-browser", "wslview"]
            };
            order
                .iter()
                .find(|p| on_path(p))
                .map(|p| Some(words(&[p, url])))
                .ok_or_else(|| "no browser opener found (xdg-open)".into())
        }
    }
}

pub(crate) fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some() && crate::child::program(program).is_ok()
}

/// Open `url` in the browser. Blocking: run it in a worker. Waits up to
/// 2 s for the launcher to say whether it failed; a launcher still running
/// then (a browser in the foreground) is left to finish on its own.
pub fn open(url: &str) -> Result<Opened, String> {
    let Some(words) = command(url, &Env::read(), Os::this(), &on_path)? else {
        return Ok(Opened::NoDisplay);
    };
    let (program, args) = words.split_first().ok_or("no browser command")?;
    let found =
        crate::child::program(program).map_err(|e| format!("cannot start `{program}`: {e}"))?;
    let mut child = Command::new(found)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot start `{program}`: {e}"))?;
    for _ in 0..40 {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(Opened::Started),
            Ok(Some(status)) => return Err(format!("`{program}` failed ({status})")),
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("`{program}`: {e}")),
        }
    }
    std::thread::spawn(move || child.wait());
    Ok(Opened::Started)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OID: &str = "38316c1c4f275030e3df6666382922e75410d68b";

    /// Every page `url` builds is one `command` opens: its second check
    /// never refuses what the first built (NEX-31 found one it did).
    #[test]
    fn every_built_page_passes_the_command_check() {
        let gh = Host::github_com();
        let repo = || "cli/cli".to_owned();
        let pages = [
            Page::Pr {
                repo: repo(),
                number: 1,
                files: true,
            },
            Page::Checks {
                repo: repo(),
                number: 1,
                check_run: Some(105_788_209_802),
            },
            Page::Checks {
                repo: repo(),
                number: 1,
                check_run: None,
            },
            Page::Commit {
                repo: repo(),
                oid: OID.into(),
            },
            Page::PrCommits {
                repo: repo(),
                number: 1,
            },
            Page::Range {
                repo: repo(),
                from: OID.into(),
                to: OID.into(),
            },
        ];
        let env = Env {
            gh_browser: Some("log-it".into()),
            ..Env::default()
        };
        for page in &pages {
            let u = url(page, &gh).unwrap();
            assert!(command(&u, &env, Os::Mac, &|_| true).is_ok(), "{u}");
        }
    }

    /// NEX-301: a file's lines at a commit. The path is host text: each
    /// byte that is not plain is encoded, and a path a browser would
    /// change is refused. The result passes `is_built`, but never goes to
    /// a command line with a `%`.
    #[test]
    fn a_files_lines_link_with_an_encoded_path() {
        let gh = Host::github_com();
        let blob = |path: &str, lines| Page::Blob {
            repo: "cli/cli".into(),
            oid: OID.into(),
            path: path.into(),
            lines,
        };
        let at = |path: &str| url(&blob(path, (82, 86)), &gh);
        let base = format!("https://github.com/cli/cli/blob/{OID}");
        assert_eq!(
            at("src/a-b_c.rs"),
            Some(format!("{base}/src/a-b_c.rs#L82-L86"))
        );
        assert_eq!(
            url(&blob("a.rs", (5, 5)), &gh),
            Some(format!("{base}/a.rs#L5"))
        );
        assert_eq!(
            at("a b/\u{e9}#?%41\u{1b}]8;;\"'~.rs"),
            Some(format!(
                "{base}/a%20b/%C3%A9%23%3F%2541%1B%5D8%3B%3B%22%27%7E.rs#L82-L86"
            ))
        );
        for bad in ["", "/a", "a/", "a//b", "../a", "a/../../b", "./a", "a/."] {
            assert_eq!(at(bad), None, "{bad:?}");
        }
        assert_eq!(at("caf\u{fffd}.rs"), None, "bytes that are not UTF-8");
        assert!(at(&"a".repeat(MAX_PATH)).is_some());
        assert_eq!(at(&"a".repeat(MAX_PATH + 1)), None);
        assert_eq!(url(&blob("a", (0, 4)), &gh), None);
        assert_eq!(url(&blob("a", (5, 4)), &gh), None);
        let oid = Page::Blob {
            repo: "cli/cli".into(),
            oid: "main".into(),
            path: "a".into(),
            lines: (1, 2),
        };
        assert_eq!(url(&oid, &gh), None);

        let comment = |number, comment| Page::Comment {
            repo: "cli/cli".into(),
            number,
            comment,
        };
        assert_eq!(
            url(&comment(12, 1857), &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/12#discussion_r1857")
        );
        assert_eq!(url(&comment(12, 0), &gh), None, "no ID stored");
        assert_eq!(url(&comment(0, 1), &gh), None);

        for path in ["src/a.rs", "a b/\u{202e}%PATH%.rs"] {
            assert!(is_built(&at(path).unwrap()), "{path}");
        }
        assert!(is_built(&url(&comment(12, 1), &gh).unwrap()));
        for bad in [
            "https://github.com/a%2",
            "https://github.com/a%zz",
            "https://github.com/a%2f",
            "https://github.com/a%",
            "https://github.com/a%20b c",
            "https://github.com/a#L",
            "https://github.com/a#L1-L",
            "https://github.com/a#L1-2",
            "https://github.com/a#x",
            "https://github.com/a#discussion_r",
            "https://github.com/a#L1#L2",
            "http://github.com/a#L1",
        ] {
            assert!(!is_built(bad), "{bad}");
        }
        let env = Env {
            gh_browser: Some("log-it".into()),
            ..Env::default()
        };
        let opens = |path: &str| command(&at(path).unwrap(), &env, Os::Windows, &|_| true);
        assert!(opens("src/a.rs").is_ok());
        assert!(opens("%PATH%").is_err());
    }

    /// A place in a diff as GitHub's own page links it (cli/cli#14796,
    /// 2027-01-02). The path is host text: only its hash is in the URL.
    /// It opens, and the copy menu has the page's URL and the place's.
    #[test]
    fn a_line_of_a_diff_links_as_githubs_page_does() {
        const FILE: &str = "e96522c432194385a40054017f7cd2a8be967546c871fc9c8632dc25e54bdfd6";
        let gh = Host::github_com();
        let pr = || Page::Pr {
            repo: "cli/cli".into(),
            number: 14796,
            files: true,
        };
        let at = |page: Page, path: &str, line| Page::InDiff {
            page: Box::new(page),
            path: path.into(),
            line,
        };
        let doc = "docs/install_linux.md";
        let files = "https://github.com/cli/cli/pull/14796/files";
        let range = Page::Range {
            repo: "cli/cli".into(),
            from: OID.into(),
            to: OID.into(),
        };
        let compare = format!("https://github.com/cli/cli/compare/{OID}..{OID}");
        let commit = Page::Commit {
            repo: "cli/cli".into(),
            oid: OID.into(),
        };
        let env = Env {
            gh_browser: Some("log-it".into()),
            ..Env::default()
        };
        for (page, line, base, end) in [
            (pr(), Some(DiffLine::New(254)), files, "R254"),
            (pr(), Some(DiffLine::Old(251)), files, "L251"),
            (pr(), None, files, ""),
            (range, Some(DiffLine::New(7)), &*compare, "R7"),
            (
                commit,
                None,
                &*format!("https://github.com/cli/cli/commit/{OID}"),
                "",
            ),
        ] {
            let place = at(page, doc, line);
            let u = url(&place, &gh).unwrap();
            assert_eq!(u, format!("{base}#diff-{FILE}{end}"));
            assert_eq!(without_place(&u), base);
            assert!(command(&u, &env, Os::Windows, &|_| true).is_ok(), "{u}");
            let copied = |what| copy_text(&place, &what, Some(&gh));
            assert_eq!(copied(CopyWhat::Url).as_deref(), Some(base));
            assert_eq!(copied(CopyWhat::Place), Some(u));
        }
        let line = Some(DiffLine::New(1));
        let hostile = url(&at(pr(), "a b/%PATH%\u{1b};.rs", line), &gh).unwrap();
        assert!(is_built(&hostile) && !hostile.contains('%'), "{hostile}");
        assert_eq!(
            label(&at(pr(), doc, line)).as_deref(),
            Some("cli/cli#14796")
        );
        assert_eq!(copy_text(&pr(), &CopyWhat::Place, Some(&gh)), None);

        assert_eq!(url(&at(pr(), "", line), &gh), None);
        assert_eq!(url(&at(pr(), "caf\u{fffd}.rs", line), &gh), None);
        assert_eq!(url(&at(pr(), doc, Some(DiffLine::New(0))), &gh), None);
        let talk = Page::Pr {
            repo: "cli/cli".into(),
            number: 14796,
            files: false,
        };
        assert_eq!(url(&at(talk, doc, line), &gh), None, "shows no diff");
        for bad in ["", "R1", "x", "-R1", "M1", "R1-R2"] {
            let cut = if bad.is_empty() { &FILE[1..] } else { FILE };
            let u = format!("{files}#diff-{cut}{bad}");
            assert_eq!(is_built(&u), bad == "R1", "{u}");
        }
    }

    /// NEX-233: two versions compare with two dots, from checked parts.
    #[test]
    fn a_range_compares_two_commits_with_two_dots() {
        let gh = Host::github_com();
        let range = |from: &str| Page::Range {
            repo: "cli/cli".into(),
            from: from.into(),
            to: OID.into(),
        };
        assert_eq!(
            url(&range(OID), &gh).as_deref(),
            Some(format!("https://github.com/cli/cli/compare/{OID}..{OID}").as_str())
        );
        assert_eq!(
            label(&range(OID)).as_deref(),
            Some("cli/cli@38316c1c4f27..38316c1c4f27")
        );
        assert_eq!(url(&range("main"), &gh), None);
        assert_eq!(label(&range("main")), None);
    }

    /// NEX-84: labels come from the same checked parts as URLs.
    #[test]
    fn labels_come_only_from_checked_parts() {
        let pr = |repo: &str| Page::Pr {
            repo: repo.into(),
            number: 14437,
            files: true,
        };
        assert_eq!(label(&pr("cli/cli")).as_deref(), Some("cli/cli#14437"));
        assert_eq!(label(&pr("../evil")), None);
        let commit = |oid: &str| Page::Commit {
            repo: "cli/cli".into(),
            oid: oid.into(),
        };
        assert_eq!(label(&commit(OID)).as_deref(), Some("cli/cli@38316c1c4f27"));
        assert_eq!(label(&commit("main; rm -rf ~")), None);
    }

    /// NEX-158: the copy menu's texts. The number, the checkout command
    /// and the title only for a page that names a PR; the checkout names
    /// another host; a title loses control characters and newlines.
    #[test]
    fn copy_texts_come_from_checked_parts() {
        let gh = Host::github_com();
        let ghe = Host::parse("ghe.example.com").unwrap();
        let pr = |repo: &str| Page::Pr {
            repo: repo.into(),
            number: 12,
            files: false,
        };
        let text = |page: &Page, what: CopyWhat, host: &Host| copy_text(page, &what, Some(host));
        assert_eq!(
            text(&pr("cli/cli"), CopyWhat::Url, &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/12")
        );
        assert_eq!(copy_text(&pr("cli/cli"), &CopyWhat::Url, None), None);
        assert_eq!(
            text(&pr("cli/cli"), CopyWhat::Number, &gh).as_deref(),
            Some("#12")
        );
        assert_eq!(
            text(&pr("cli/cli"), CopyWhat::Checkout, &gh).as_deref(),
            Some("gh pr checkout 12 -R cli/cli")
        );
        assert_eq!(
            text(&pr("cli/cli"), CopyWhat::Checkout, &ghe).as_deref(),
            Some("gh pr checkout 12 -R ghe.example.com/cli/cli")
        );
        assert_eq!(text(&pr("a/b;rm -rf ~"), CopyWhat::Checkout, &gh), None);
        // The command for an agent names the PR by its URL, so no shell's
        // `GH_HOST` changes it; with two accounts it names its own. Never
        // host text.
        let agent = |account: Option<&str>| CopyWhat::AgentContext(account.map(str::to_owned));
        for (host, name) in [(&gh, "github.com"), (&ghe, "ghe.example.com")] {
            let url = format!("https://{name}/cli/cli/pull/12");
            let own = format!("me_corp@{name}");
            for (account, want) in [
                (None, format!("gic agent-context '{url}'")),
                (
                    Some(own.as_str()),
                    format!("gic agent-context '{url}' --account {own}"),
                ),
            ] {
                assert_eq!(text(&pr("cli/cli"), agent(account), host), Some(want));
            }
            assert_eq!(text(&pr("a/b;rm -rf ~"), agent(None), host), None);
            assert_eq!(
                crate::grammar::PrTarget::parse(&url).unwrap(),
                crate::grammar::PrTarget::Ref {
                    host: Some(host.clone()),
                    full_name: "cli/cli".into(),
                    number: 12,
                }
            );
        }
        for bad in [
            "-x@github.com",
            "me;rm -rf ~@github.com",
            "me@git hub",
            "me",
            "@github.com",
            "$(x)@h",
        ] {
            assert_eq!(text(&pr("cli/cli"), agent(Some(bad)), &gh), None, "{bad}");
        }
        assert_eq!(copy_text(&pr("cli/cli"), &agent(None), None), None);
        let title = |t: &str| CopyWhat::Title(t.into());
        assert_eq!(
            text(
                &pr("cli/cli"),
                title("Fix\n\x1b[31mred\x1b[0m  title\r"),
                &gh
            )
            .as_deref(),
            Some("Fix [31mred [0m title")
        );
        assert_eq!(text(&pr("cli/cli"), title(" \n\t"), &gh), None);
        let commit = Page::Commit {
            repo: "cli/cli".into(),
            oid: OID.into(),
        };
        // NEX-170: a branch is copied as it is, or not at all.
        let branch = |b: &str| CopyWhat::Branch(b.into());
        for good in ["main", "feat/copy-branch_1.2", "release-2026.10", "a-"] {
            assert_eq!(
                text(&pr("cli/cli"), branch(good), &gh).as_deref(),
                Some(good)
            );
        }
        for bad in [
            "",
            "-d",
            "--force",
            "a..b",
            "fix it",
            "fix;rm",
            "a\nb",
            "a$(x)",
            "caf\u{e9}",
            "a`b`",
            "x|y",
            "a\\b",
            "~x",
            ".",
            "a/.b",
            ".hidden",
            "x.lock",
            "a/",
            "a.",
            "a//b",
            "/a",
        ] {
            assert_eq!(text(&pr("cli/cli"), branch(bad), &gh), None, "{bad:?}");
        }
        for what in [
            CopyWhat::Number,
            CopyWhat::Checkout,
            agent(None),
            title("t"),
            branch("main"),
        ] {
            assert_eq!(text(&commit, what, &gh), None);
        }
    }

    #[test]
    fn urls_come_only_from_checked_parts() {
        let gh = Host::github_com();
        let pr = |repo: &str, files| Page::Pr {
            repo: repo.into(),
            number: 14437,
            files,
        };
        assert_eq!(
            url(&pr("cli/cli", false), &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/14437")
        );
        assert_eq!(
            url(&pr("cli/cli", true), &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/14437/files")
        );
        // NEX-33: the Commits tab, from the same checked parts.
        let commits = |repo: &str, number| Page::PrCommits {
            repo: repo.into(),
            number,
        };
        assert_eq!(
            url(&commits("cli/cli", 14437), &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/14437/commits")
        );
        assert_eq!(url(&commits("cli/../x", 14437), &gh), None);
        assert_eq!(url(&commits("cli/cli", 0), &gh), None);
        assert_eq!(
            label(&commits("cli/cli", 14437)).as_deref(),
            Some("cli/cli#14437")
        );
        let checks = |check_run| Page::Checks {
            repo: "cli/cli".into(),
            number: 14437,
            check_run,
        };
        assert_eq!(
            url(&checks(Some(103_156_848_767)), &gh).as_deref(),
            Some("https://github.com/cli/cli/runs/103156848767")
        );
        assert_eq!(
            url(&checks(None), &gh).as_deref(),
            Some("https://github.com/cli/cli/pull/14437/checks")
        );
        // NEX-422: an issue, from the same checked parts.
        let issue = |repo: &str, number| Page::Issue {
            repo: repo.into(),
            number,
        };
        assert_eq!(
            url(&issue("cli/cli", 14090), &gh).as_deref(),
            Some("https://github.com/cli/cli/issues/14090")
        );
        assert_eq!(url(&issue("cli/../x", 14090), &gh), None);
        assert_eq!(url(&issue("cli/cli", 0), &gh), None);
        assert_eq!(
            label(&issue("cli/cli", 14090)).as_deref(),
            Some("cli/cli#14090")
        );
        // NEX-290: a run, and a job in it, built from their IDs.
        let run = |repo: &str, run_id, job| Page::Run {
            repo: repo.into(),
            run_id,
            job,
        };
        assert_eq!(
            url(&run("cli/cli", 41, None), &gh).as_deref(),
            Some("https://github.com/cli/cli/actions/runs/41")
        );
        assert_eq!(
            url(&run("cli/cli", 41, Some(7)), &gh).as_deref(),
            Some("https://github.com/cli/cli/actions/runs/41/job/7")
        );
        assert_eq!(url(&run("cli/../x", 41, None), &gh), None);
        assert_eq!(url(&run("cli/cli", 0, None), &gh), None);
        assert_eq!(
            label(&run("cli/cli", 41, None)).as_deref(),
            Some("cli/cli run 41")
        );
        let bad = Page::Checks {
            repo: "cli/../x".into(),
            number: 1,
            check_run: None,
        };
        assert_eq!(url(&bad, &gh), None);
        let ghe = Host::parse("git.example.com").unwrap();
        assert_eq!(
            url(
                &Page::Range {
                    repo: "o/r".into(),
                    from: "a".repeat(40),
                    to: OID.into()
                },
                &ghe
            ),
            Some(format!(
                "https://git.example.com/o/r/compare/{}..{OID}",
                "a".repeat(40)
            ))
        );
        // Anything else is refused: no URL is made from other text.
        for repo in [
            "cli",
            "cli/cli/x",
            "../x",
            "a/..",
            "a/b?x=1",
            "a/b#1",
            "a/ b",
            "-a/b ",
        ] {
            assert_eq!(url(&pr(repo, false), &gh), None, "{repo}");
        }
        let commit = |oid: &str| Page::Commit {
            repo: "cli/cli".into(),
            oid: oid.into(),
        };
        assert_eq!(url(&commit("main"), &gh), None);
        assert_eq!(url(&commit(&format!("{OID};x")), &gh), None);
        let zero = Page::Pr {
            repo: "cli/cli".into(),
            number: 0,
            files: false,
        };
        assert_eq!(url(&zero, &gh), None);
    }

    /// As gh: GH_BROWSER, then BROWSER, then the system's opener; no shell.
    #[test]
    fn the_browser_is_chosen_as_gh_chooses_it() {
        let u = "https://github.com/cli/cli/pull/1";
        let none = |_: &str| false;
        let only = |p: &'static str| move |q: &str| q == p;
        let env = |gh: Option<&str>, b: Option<&str>, display, wsl| Env {
            gh_browser: gh.map(Into::into),
            browser: b.map(Into::into),
            display,
            wsl,
        };
        let got = |e: &Env, os, path: &dyn Fn(&str) -> bool| command(u, e, os, path);
        assert_eq!(
            got(
                &env(Some("firefox --new-tab"), Some("x"), false, false),
                Os::Linux,
                &none
            ),
            Ok(Some(vec!["firefox".into(), "--new-tab".into(), u.into()]))
        );
        assert_eq!(
            got(
                &env(None, Some("'/opt/my browser/run'"), false, false),
                Os::Mac,
                &none
            ),
            Ok(Some(vec!["/opt/my browser/run".into(), u.into()]))
        );
        assert_eq!(
            got(&Env::default(), Os::Mac, &none),
            Ok(Some(vec!["open".into(), u.into()]))
        );
        assert_eq!(
            got(&Env::default(), Os::Windows, &none),
            Ok(Some(vec![
                "cmd".into(),
                "/C".into(),
                "start".into(),
                String::new(),
                u.into()
            ]))
        );
        // Linux: the first opener on PATH; with no display, none at all.
        assert_eq!(
            got(
                &env(None, None, true, false),
                Os::Linux,
                &only("www-browser")
            ),
            Ok(Some(vec!["www-browser".into(), u.into()]))
        );
        assert_eq!(
            got(&env(None, None, false, false), Os::Linux, &none),
            Ok(None)
        );
        assert_eq!(
            got(&env(None, None, false, true), Os::Linux, &only("wslview")),
            Ok(Some(vec!["wslview".into(), u.into()]))
        );
        assert!(got(&env(None, None, true, false), Os::Linux, &none).is_err());
        // Only a page gic builds reaches a command line.
        for bad in [
            "http://x.y",
            "https://x.y/a b",
            "https://x.y/a&b",
            "-https://x",
        ] {
            assert!(
                command(bad, &Env::default(), Os::Mac, &none).is_err(),
                "{bad}"
            );
        }
    }
}
