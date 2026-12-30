//! Update notice (NEX-191, founder decisions in NEX-165).
//!
//! The TUI asks once a day whether a newer gic was released: one GET of
//! the latest release, with no token and no identifiers. A newer version
//! shows as a message in the header, and as a line on stderr after the
//! TUI quits. Never in the CLI, JSON, agent mode or CI. gic never updates
//! itself.
//!
//! The words come from the parsed version numbers and a fixed URL, never
//! from the release's own text: that is host text.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::name::{COMMAND, PACKAGE, installer_var};

/// The repository whose releases are gic's. Renamed with the name (NEX-7).
pub const RELEASES_REPO: &str = "git-console/git-console";

/// That repository's numeric ID on GitHub. The check asks by this ID and
/// not by the name: after a rename, GitHub sends the old name to whoever
/// takes it, and their release would then get gic's update command
/// (GHSA-q2rq-2r2v-2jm5 was this in `gh skill`). A new repository has a
/// new ID; `the_releases_repo_id_is_the_repos` fails in its CI until this
/// is it. Read it with `gh api repos/<owner>/<name> --jq .id`.
pub const RELEASES_REPO_ID: u64 = 1518239607;

/// At most one check a day.
pub const CHECK_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

const FILE: &str = "update-check.json";

/// Whether the check may run: not with `GIC_NO_UPDATE_NOTIFIER` or
/// `DO_NOT_TRACK` set (any value but empty or `0`), and not in CI.
pub fn enabled(env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| env(k).is_some_and(|v| !v.trim().is_empty() && v.trim() != "0");
    ![
        "GIC_NO_UPDATE_NOTIFIER",
        "DO_NOT_TRACK",
        "CI",
        "BUILD_NUMBER",
        "RUN_ID",
    ]
    .into_iter()
    .any(set)
}

/// The last check, kept in the state directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checked {
    pub checked_at_ms: i64,
    /// The newest release seen, as `major.minor.patch`; none if GitHub
    /// had none or the check failed every time so far.
    pub latest: Option<String>,
    /// The repo's name in that answer, when it is not `RELEASES_REPO`:
    /// the repo was renamed after this gic was built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
}

/// Whether a check is due at `now_ms`. A stored time far ahead of now is
/// from before a backward clock step, so it does not count (NEX-91).
pub fn due(last: Option<&Checked>, now_ms: i64) -> bool {
    match last {
        None => true,
        Some(c) if c.checked_at_ms > now_ms + crate::time::CLOCK_STEP_MS => true,
        Some(c) => now_ms - c.checked_at_ms >= CHECK_EVERY_MS,
    }
}

/// The stored check, if there is one that reads.
pub fn load(state_dir: &Path) -> Option<Checked> {
    let path = state_dir.join(FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text)
            .inspect_err(|e| tracing::warn!("cannot read {}: {e}", path.display()))
            .ok(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", path.display());
            None
        }
    }
}

/// Store the check (0600). Slow: not on the render path.
pub fn save(state_dir: &Path, checked: &Checked) -> crate::Result<()> {
    crate::paths::ensure_private_dir(state_dir)?;
    let text = serde_json::to_string(checked).expect("the check serializes");
    crate::paths::write_private(&state_dir.join(FILE), &text)
}

/// A release version: `major.minor.patch`, and whether it is a
/// pre-release (`-rc.1`). Build metadata (`+…`) is ignored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: bool,
}

impl Version {
    /// Parse `1.2.3`, `v1.2.3` or `1.2.3-rc.1`. Anything else is `None`.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let text = text.split_once('+').map_or(text, |(v, _)| v);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, true),
            Some(_) => return None,
            None => (text, false),
        };
        let mut parts = core.split('.');
        let mut number = || -> Option<u64> {
            let p = parts.next()?;
            (!p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
                .then(|| p.parse().ok())
                .flatten()
        };
        let (major, minor, patch) = (number()?, number()?, number()?);
        parts.next().is_none().then_some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    fn numbers(self) -> (u64, u64, u64) {
        (self.major, self.minor, self.patch)
    }

    /// Whether `self`, a release, is newer than `current`. A release with
    /// the same numbers as a pre-release is newer (1.0.0 after 1.0.0-rc.1).
    pub fn is_newer_than(self, current: Self) -> bool {
        self.numbers() > current.numbers() || (self.numbers() == current.numbers() && current.pre)
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// How to update, found from where the binary is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Homebrew,
    /// The shell installer put this binary where it is (macOS, Linux):
    /// run it again.
    ShellInstaller,
    /// An installer put this binary where it is on Windows: run the
    /// PowerShell installer again.
    PowerShellInstaller,
    /// Release archives, `cargo install`, or gic cannot tell: get the
    /// new release.
    Release,
}

impl Channel {
    /// Homebrew installs below a `Cellar` (macOS and Linux).
    pub fn of(exe: &Path) -> Self {
        let homebrew = exe
            .components()
            .any(|c| c.as_os_str() == "Cellar" || c.as_os_str() == "Homebrew");
        if homebrew {
            Self::Homebrew
        } else {
            Self::Release
        }
    }

    /// The channel of `exe` (a canonical path) at `version`: Homebrew
    /// from the path, an installer from the receipt it wrote (NEX-432),
    /// else `Release`. Reads files: not on the render path.
    ///
    /// The shell and PowerShell installers of dist write the same
    /// receipt, so on Windows (`windows`) gic cannot tell which one ran;
    /// the PowerShell installer is the one every Windows has.
    ///
    /// The command takes no folder: it installs where the installer
    /// would install now. So an installer channel needs that folder to
    /// be the receipt's too; else the command would put a second copy
    /// elsewhere, and this one would keep running (review of #615).
    pub fn find(
        exe: &Path,
        env: impl Fn(&str) -> Option<OsString>,
        windows: bool,
        version: &str,
    ) -> Self {
        let by_path = Self::of(exe);
        if by_path != Self::Release {
            return by_path;
        }
        let Some(now) = installer_prefix(&env, windows) else {
            return Self::Release;
        };
        let file = format!("{PACKAGE}-receipt.json");
        let installed = receipt_dirs(&env, windows)
            .into_iter()
            .any(|dir| installed_by(&dir.join(PACKAGE).join(&file), exe, version, &now));
        match (installed, windows) {
            (false, _) => Self::Release,
            (true, false) => Self::ShellInstaller,
            (true, true) => Self::PowerShellInstaller,
        }
    }
}

/// Where dist 0.33's installers write the receipt, before the app's
/// folder: the shell installer `${XDG_CONFIG_HOME:-$HOME/.config}`, or
/// `$LOCALAPPDATA` in a Windows shell; the PowerShell installer
/// `$XDG_CONFIG_HOME` if set, else `$LOCALAPPDATA`. A relative path
/// counts as unset, as in `paths::Dirs`.
fn receipt_dirs(env: &impl Fn(&str) -> Option<OsString>, windows: bool) -> Vec<PathBuf> {
    let abs = |key: &str| env(key).map(PathBuf::from).filter(|p| p.is_absolute());
    if windows {
        [abs("XDG_CONFIG_HOME"), abs("LOCALAPPDATA")]
            .into_iter()
            .flatten()
            .collect()
    } else {
        abs("XDG_CONFIG_HOME")
            .or_else(|| abs("HOME").map(|h| h.join(".config")))
            .into_iter()
            .collect()
    }
}

/// The folder dist 0.33's installers would install to now, as both
/// scripts choose it: `GIT_CONSOLE_INSTALL_DIR`, then
/// `CARGO_DIST_FORCE_INSTALL_DIR`, then `CARGO_HOME`, each if not
/// empty, then `.cargo` in the home folder (`USERPROFILE` is
/// PowerShell's `$HOME`). None when gic cannot tell: with
/// `GIT_CONSOLE_UNMANAGED_INSTALL` the installer writes elsewhere and no
/// receipt, and a relative folder depends on where the command runs.
fn installer_prefix(env: &impl Fn(&str) -> Option<OsString>, windows: bool) -> Option<PathBuf> {
    let set = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    if set(&installer_var("UNMANAGED_INSTALL")).is_some() {
        return None;
    }
    let dir = match set(&installer_var("INSTALL_DIR"))
        .or_else(|| set("CARGO_DIST_FORCE_INSTALL_DIR"))
        .or_else(|| set("CARGO_HOME"))
    {
        Some(dir) => dir,
        None => set(if windows { "USERPROFILE" } else { "HOME" })?.join(".cargo"),
    };
    dir.is_absolute().then_some(dir)
}

/// A receipt is a few hundred bytes; a larger file is not one.
const RECEIPT_CAP: u64 = 64 * 1024;

/// The parts of a dist install receipt that gic checks.
#[derive(Deserialize)]
struct Receipt {
    install_prefix: PathBuf,
    install_layout: String,
    binaries: Vec<String>,
    version: String,
    provider: ReceiptProvider,
    source: ReceiptSource,
}

#[derive(Deserialize)]
struct ReceiptProvider {
    source: String,
}

#[derive(Deserialize)]
struct ReceiptSource {
    app_name: String,
    owner: String,
    name: String,
    release_type: String,
}

/// Whether the receipt in `file` says that gic's own installer put
/// `exe` at `version` where it is, in `now`, the folder it would install
/// to now. Any other case is "cannot tell": no receipt, one that does
/// not parse, or one for another place, app, repo or version (a later
/// `cargo install` of another version over the same path).
fn installed_by(file: &Path, exe: &Path, version: &str, now: &Path) -> bool {
    use std::io::Read;
    let mut text = String::new();
    let read =
        std::fs::File::open(file).and_then(|f| f.take(RECEIPT_CAP + 1).read_to_string(&mut text));
    match read {
        Ok(n) if n as u64 > RECEIPT_CAP => {
            tracing::warn!("{} is too large for a receipt", file.display());
            return false;
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return false,
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", file.display());
            return false;
        }
    }
    let receipt: Receipt = match serde_json::from_str(&text) {
        Ok(r) => r,
        // The position only: serde's message can quote the file's text.
        Err(e) => {
            tracing::warn!(
                "{} is no receipt (line {}, column {})",
                file.display(),
                e.line(),
                e.column()
            );
            return false;
        }
    };
    let Some(name) = exe.file_name() else {
        return false;
    };
    let ours = receipt.provider.source == "cargo-dist"
        && receipt.source.release_type == "github"
        && receipt.source.app_name == PACKAGE
        && format!("{}/{}", receipt.source.owner, receipt.source.name) == RELEASES_REPO
        && receipt.version == version
        // `GIT_CONSOLE_INSTALL_DIR` and the default both give this layout; an
        // install without a receipt (`GIT_CONSOLE_UNMANAGED_INSTALL`) is flat.
        && receipt.install_layout == "cargo-home"
        && receipt.install_prefix.is_absolute()
        && receipt.binaries.iter().any(|b| name == b.as_str());
    let canonical = |p: &Path| std::fs::canonicalize(p).ok();
    ours && canonical(&receipt.install_prefix.join("bin").join(name)).as_deref() == Some(exe)
        && canonical(&receipt.install_prefix).is_some_and(|p| Some(p) == canonical(now))
}

/// The repo of a release page, `https://github.com/<owner>/<name>/releases/…`,
/// as GitHub's answer names it (`html_url`).
pub fn repo_of_release(html_url: &str) -> Option<String> {
    let path = html_url.strip_prefix("https://github.com/")?;
    let (repo, _) = path.split_once("/releases/")?;
    is_repo_name(repo).then(|| repo.to_owned())
}

/// `owner/name` in GitHub's characters: safe in a URL and on a terminal.
fn is_repo_name(text: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && !p.starts_with('.')
            && p.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    };
    text.split_once('/')
        .is_some_and(|(owner, name)| part(owner) && part(name))
}

/// A newer release than the one running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub latest: Version,
    pub current: String,
    pub channel: Channel,
    /// `owner/name` of the repo that the links name.
    repo: String,
}

impl Notice {
    /// The notice for `latest` (a stored `major.minor.patch`), if it is
    /// newer than `current` and is no pre-release.
    pub fn new(latest: &str, current: &str, channel: Channel) -> Option<Self> {
        let latest = Version::parse(latest).filter(|v| !v.pre)?;
        let running = Version::parse(current)?;
        latest.is_newer_than(running).then(|| Self {
            latest,
            current: running.to_string() + if running.pre { " pre-release" } else { "" },
            channel,
            repo: RELEASES_REPO.to_owned(),
        })
    }

    /// The notice after the repo was renamed: a link to the release under
    /// its name now, and no command. The commands name the old repo, tap
    /// or program, which may be another person's now.
    pub fn moved_to(mut self, repo: Option<&str>) -> Self {
        if let Some(repo) = repo.filter(|r| *r != RELEASES_REPO && is_repo_name(r)) {
            repo.clone_into(&mut self.repo);
            self.channel = Channel::Release;
        }
        self
    }

    /// The release page, built from fixed parts and the parsed version.
    pub fn url(&self) -> String {
        format!(
            "https://github.com/{}/releases/tag/v{}",
            self.repo, self.latest
        )
    }

    /// The new version's installer script, as dist names it.
    fn installer(&self, extension: &str) -> String {
        format!(
            "https://github.com/{}/releases/download/v{}/{PACKAGE}-installer.{extension}",
            self.repo, self.latest
        )
    }

    /// One line for the header. Short, so it fits 80 columns: the link
    /// or the installer's command comes in the lines after quit.
    pub fn header(&self) -> String {
        match self.channel {
            Channel::Homebrew => {
                format!("{COMMAND} {} is out: brew upgrade {PACKAGE}", self.latest)
            }
            Channel::ShellInstaller | Channel::PowerShellInstaller => {
                format!("gic {} is out; quit to see the update command", self.latest)
            }
            Channel::Release => format!("gic {} is out; quit to see the link", self.latest),
        }
    }

    /// The lines for stderr after the TUI quits. An installer's command
    /// is the one-line command dist prints in the release notes, on a
    /// line of its own, so it copies whole.
    pub fn after_quit(&self) -> String {
        let with_installer = |command: String| {
            format!(
                "gic {} is out (you have {}). Update with the installer:\n{command}\n\
                 Release notes: {}",
                self.latest,
                self.current,
                self.url()
            )
        };
        match self.channel {
            Channel::Homebrew => format!(
                "{COMMAND} {} is out (you have {}). Update: brew upgrade {PACKAGE}\nRelease notes: {}",
                self.latest,
                self.current,
                self.url()
            ),
            Channel::ShellInstaller => with_installer(format!(
                "curl --proto '=https' --tlsv1.2 -LsSf {} | sh",
                self.installer("sh")
            )),
            Channel::PowerShellInstaller => with_installer(format!(
                "powershell -ExecutionPolicy Bypass -c \"irm {} | iex\"",
                self.installer("ps1")
            )),
            Channel::Release => format!(
                "gic {} is out (you have {}). Get it from {}",
                self.latest,
                self.current,
                self.url()
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| {
            pairs
                .iter()
                .find(|(n, _)| *n == k)
                .map(|(_, v)| (*v).to_owned())
        }
    }

    #[test]
    fn the_check_is_off_when_asked_or_in_ci() {
        assert!(enabled(env(&[])));
        assert!(enabled(env(&[("DO_NOT_TRACK", "0"), ("CI", "")])));
        for off in [
            &[("GIC_NO_UPDATE_NOTIFIER", "1")][..],
            &[("GIC_NO_UPDATE_NOTIFIER", "yes")],
            &[("DO_NOT_TRACK", "1")],
            &[("CI", "true")],
            &[("BUILD_NUMBER", "42")],
            &[("RUN_ID", "7")],
        ] {
            let pairs: &'static [(&str, &str)] = off;
            assert!(!enabled(env(pairs)), "{off:?}");
        }
    }

    #[test]
    fn a_check_is_due_once_a_day() {
        const DAY: i64 = CHECK_EVERY_MS;
        let at = |ms| Checked {
            checked_at_ms: ms,
            latest: None,
            moved_to: None,
        };
        assert!(due(None, 0));
        assert!(!due(Some(&at(1_000)), 1_000 + DAY - 1));
        assert!(due(Some(&at(1_000)), 1_000 + DAY));
        // A time from before a backward clock step does not hold the check.
        assert!(!due(Some(&at(DAY + 60_000)), DAY));
        assert!(due(Some(&at(DAY + crate::time::CLOCK_STEP_MS + 1)), DAY));
    }

    #[test]
    fn versions_parse_strictly() {
        let v = |t| Version::parse(t);
        assert_eq!(v("1.2.3").unwrap().to_string(), "1.2.3");
        assert_eq!(v("v0.4.10").unwrap().to_string(), "0.4.10");
        assert!(v("1.2.3-rc.1").unwrap().pre);
        assert!(!v("1.2.3+build.5").unwrap().pre);
        for bad in [
            "",
            "v",
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "1..3",
            "-1.2.3",
            "1.2.3-",
            "1.2.3\u{1b}[2J",
            "１.2.3",
            "1.2.3 ",
        ] {
            assert_eq!(v(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn only_a_newer_release_gives_a_notice() {
        let n = |latest, current| Notice::new(latest, current, Channel::Release);
        assert!(n("0.4.0", "0.3.9").is_some());
        assert!(n("0.10.0", "0.9.0").is_some(), "numbers, not text");
        assert!(n("1.0.0", "1.0.0-rc.1").is_some());
        assert!(n("0.4.0", "0.4.0").is_none());
        assert!(n("0.3.0", "0.4.0").is_none());
        assert!(
            n("0.5.0-rc.1", "0.4.0").is_none(),
            "pre-releases are never offered"
        );
        assert!(n("garbage", "0.4.0").is_none());
    }

    #[test]
    fn the_hint_follows_the_install() {
        let brew = Path::new("/opt/homebrew/Cellar/git-console/0.3.1/bin/gic");
        assert_eq!(Channel::of(brew), Channel::Homebrew);
        let linuxbrew = Path::new("/home/linuxbrew/.linuxbrew/Cellar/git-console/0.3.1/bin/gic");
        assert_eq!(Channel::of(linuxbrew), Channel::Homebrew);
        assert_eq!(
            Channel::of(Path::new("/home/a/.cargo/bin/gic")),
            Channel::Release
        );

        let n = Notice::new("0.4.0", "0.3.1", Channel::Homebrew).unwrap();
        assert_eq!(n.header(), "gic 0.4.0 is out: brew upgrade git-console");
        assert_eq!(
            n.after_quit(),
            "gic 0.4.0 is out (you have 0.3.1). Update: brew upgrade git-console\n\
             Release notes: https://github.com/git-console/git-console/releases/tag/v0.4.0"
        );
        let n = Notice::new("v0.4.0", "0.4.0-rc.2", Channel::Release).unwrap();
        assert_eq!(n.header(), "gic 0.4.0 is out; quit to see the link");
        assert_eq!(
            n.after_quit(),
            "gic 0.4.0 is out (you have 0.4.0 pre-release). Get it from \
             https://github.com/git-console/git-console/releases/tag/v0.4.0"
        );
    }

    /// The check reads `RELEASES_REPO_ID`. In CI, GitHub says the ID of
    /// the repo that runs it: a new public repo with this name must have
    /// its own ID here. A fork has another name, so it is not asked.
    #[test]
    fn the_releases_repo_id_is_the_repos() {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        if env("GITHUB_REPOSITORY") == RELEASES_REPO {
            assert_eq!(
                env("GITHUB_REPOSITORY_ID"),
                RELEASES_REPO_ID.to_string(),
                "set RELEASES_REPO_ID to this repo's ID"
            );
        }
    }

    /// After a rename the notice links to the new name and gives no
    /// command: the old name may be another person's.
    #[test]
    fn a_renamed_repo_gives_its_link_and_no_command() {
        let page = "https://github.com/new-owner/new.name/releases/tag/v0.4.0";
        let repo = repo_of_release(page).unwrap();
        for channel in [Channel::Homebrew, Channel::ShellInstaller, Channel::Release] {
            let n = Notice::new("0.4.0", "0.3.1", channel)
                .unwrap()
                .moved_to(Some(&repo));
            assert_eq!(
                n.after_quit(),
                format!("gic 0.4.0 is out (you have 0.3.1). Get it from {page}")
            );
            assert_eq!(n.header(), "gic 0.4.0 is out; quit to see the link");
        }
        for same in [
            None,
            Some(RELEASES_REPO),
            Some("a/b/c"),
            Some("a/b\u{1b}[m"),
        ] {
            let n = Notice::new("0.4.0", "0.3.1", Channel::Homebrew).unwrap();
            assert_eq!(n.clone().moved_to(same), n, "{same:?}");
        }
        for bad in [
            "https://github.com.evil.example/a/b/releases/tag/v1",
            "https://github.com/a/releases/tag/v1",
            "https://github.com/a/b;x/releases/tag/v1",
            "http://github.com/a/b/releases/tag/v1",
            "https://github.com/a/../releases/tag/v1",
            "",
        ] {
            assert_eq!(repo_of_release(bad), None, "{bad}");
        }
    }

    /// NEX-432: each installer gets the one-line command dist prints in
    /// the release notes, for the new version.
    #[test]
    fn an_installer_install_is_told_its_command() {
        let n = Notice::new("0.4.0", "0.3.1", Channel::ShellInstaller).unwrap();
        assert_eq!(
            n.header(),
            "gic 0.4.0 is out; quit to see the update command"
        );
        assert_eq!(
            n.after_quit(),
            "gic 0.4.0 is out (you have 0.3.1). Update with the installer:\n\
             curl --proto '=https' --tlsv1.2 -LsSf \
             https://github.com/git-console/git-console/releases/download/v0.4.0/git-console-installer.sh | sh\n\
             Release notes: https://github.com/git-console/git-console/releases/tag/v0.4.0"
        );
        let n = Notice::new("0.4.0", "0.3.1", Channel::PowerShellInstaller).unwrap();
        assert_eq!(
            n.header(),
            "gic 0.4.0 is out; quit to see the update command"
        );
        assert_eq!(
            n.after_quit(),
            "gic 0.4.0 is out (you have 0.3.1). Update with the installer:\n\
             powershell -ExecutionPolicy Bypass -c \"irm \
             https://github.com/git-console/git-console/releases/download/v0.4.0/git-console-installer.ps1 | iex\"\n\
             Release notes: https://github.com/git-console/git-console/releases/tag/v0.4.0"
        );
    }

    /// NEX-432: the receipt that dist 0.33's installers write (taken from
    /// a generated `git-console-installer.sh`), for `prefix` at `version`.
    fn receipt(prefix: &Path, version: &str) -> serde_json::Value {
        let (owner, name) = RELEASES_REPO.split_once('/').unwrap();
        serde_json::json!({
            "binaries": [COMMAND], "binary_aliases": {}, "cdylibs": [], "cstaticlibs": [],
            "install_layout": "cargo-home", "install_prefix": prefix, "modify_path": true,
            "provider": {"source": "cargo-dist", "version": "0.33.0"},
            "source": {"app_name": PACKAGE, "name": name, "owner": owner, "release_type": "github"},
            "version": version,
        })
    }

    /// NEX-432: an installer is known only from a receipt that names the
    /// running binary's place, app, repo and version, in the folder the
    /// installer would install to now. Anything else is "cannot tell":
    /// the release link, never a `curl | sh`.
    #[test]
    fn an_installer_is_known_only_from_its_receipt() {
        let root = std::env::temp_dir().join(format!("gic-update-receipt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let home = root.join("home");
        // The installer's default folder: `$HOME/.cargo`.
        let cargo = home.join(".cargo");
        let installed = |prefix: &Path| {
            std::fs::create_dir_all(prefix.join("bin")).unwrap();
            std::fs::write(prefix.join("bin").join(COMMAND), "").unwrap();
            std::fs::canonicalize(prefix.join("bin").join(COMMAND)).unwrap()
        };
        let exe = installed(&cargo);
        let config = home.join(".config").join(PACKAGE);
        std::fs::create_dir_all(&config).unwrap();
        let file = config.join(format!("{PACKAGE}-receipt.json"));
        let write = |v: &serde_json::Value| std::fs::write(&file, v.to_string()).unwrap();
        let home_os = home.clone().into_os_string();
        let unix = |k: &str| (k == "HOME").then(|| home_os.clone());
        let find = |exe: &Path| Channel::find(exe, unix, false, "0.3.1");
        // HOME and one more variable.
        let with = |key: &'static str, value: &Path| {
            let value = value.as_os_str().to_owned();
            let home = home_os.clone();
            move |k: &str| match k {
                "HOME" => Some(home.clone()),
                _ if k == key => Some(value.clone()),
                _ => None,
            }
        };

        // Missing.
        assert_eq!(find(&exe), Channel::Release);
        // A match.
        write(&receipt(&cargo, "0.3.1"));
        assert_eq!(find(&exe), Channel::ShellInstaller);
        // Windows: the same receipt below LOCALAPPDATA, or XDG_CONFIG_HOME;
        // PowerShell's `$HOME` is USERPROFILE.
        for key in ["LOCALAPPDATA", "XDG_CONFIG_HOME"] {
            let windows = |k: &str| match k {
                "USERPROFILE" => Some(home_os.clone()),
                _ if k == key => Some(home.join(".config").into_os_string()),
                _ => None,
            };
            assert_eq!(
                Channel::find(&exe, windows, true, "0.3.1"),
                Channel::PowerShellInstaller,
                "{key}"
            );
        }
        // XDG_CONFIG_HOME comes before HOME, as in the installer.
        let elsewhere = with("XDG_CONFIG_HOME", &root.join("xdg"));
        assert_eq!(
            Channel::find(&exe, elsewhere, false, "0.3.1"),
            Channel::Release
        );
        // Homebrew's path wins over a receipt.
        let brew = root.join("Cellar").join(PACKAGE);
        assert_eq!(find(&brew), Channel::Homebrew);
        // Another binary in a place the receipt does not name.
        assert_eq!(find(&installed(&root.join("other"))), Channel::Release);
        // Another prefix.
        write(&receipt(&root.join("other-prefix"), "0.3.1"));
        assert_eq!(find(&exe), Channel::Release);
        // A relative prefix.
        write(&receipt(Path::new("cargo"), "0.3.1"));
        assert_eq!(find(&exe), Channel::Release);

        // The receipt names the running binary, but the installer would
        // now install elsewhere: its command would not update this one.
        let custom = root.join("opt");
        let custom_exe = installed(&custom);
        write(&receipt(&custom, "0.3.1"));
        assert_eq!(find(&custom_exe), Channel::Release, "not the default");
        for key in [
            "GIT_CONSOLE_INSTALL_DIR",
            "CARGO_DIST_FORCE_INSTALL_DIR",
            "CARGO_HOME",
        ] {
            assert_eq!(
                Channel::find(&custom_exe, with(key, &custom), false, "0.3.1"),
                Channel::ShellInstaller,
                "{key}"
            );
        }
        write(&receipt(&cargo, "0.3.1"));
        for (key, value) in [
            ("GIT_CONSOLE_INSTALL_DIR", custom.as_path()),
            ("CARGO_HOME", custom.as_path()),
            ("CARGO_HOME", Path::new("cargo")),
            ("GIT_CONSOLE_UNMANAGED_INSTALL", custom.as_path()),
        ] {
            assert_eq!(
                Channel::find(&exe, with(key, value), false, "0.3.1"),
                Channel::Release,
                "{key}={}",
                value.display()
            );
        }
        // An empty CARGO_HOME is unset, as in the installer.
        assert_eq!(
            Channel::find(&exe, with("CARGO_HOME", Path::new("")), false, "0.3.1"),
            Channel::ShellInstaller
        );

        // Another version: something else replaced the installed binary.
        write(&receipt(&cargo, "0.3.0"));
        assert_eq!(find(&exe), Channel::Release);
        // Another app, repo, host, provider, binary or layout.
        for (key, field, value) in [
            ("source", "app_name", "other"),
            ("source", "owner", "someone-else"),
            ("source", "name", "fork"),
            ("source", "release_type", "gitlab"),
            ("provider", "source", "other-installer"),
        ] {
            let mut r = receipt(&cargo, "0.3.1");
            r[key][field] = value.into();
            write(&r);
            assert_eq!(find(&exe), Channel::Release, "{key}.{field}");
        }
        let mut r = receipt(&cargo, "0.3.1");
        r["binaries"] = serde_json::json!(["other"]);
        write(&r);
        assert_eq!(find(&exe), Channel::Release, "binaries");
        let mut r = receipt(&cargo, "0.3.1");
        r["install_layout"] = "flat".into();
        write(&r);
        assert_eq!(find(&exe), Channel::Release, "flat");
        // Malformed, and too large.
        std::fs::write(&file, "{\"install_prefix\":").unwrap();
        assert_eq!(find(&exe), Channel::Release);
        let mut large = receipt(&cargo, "0.3.1");
        large["padding"] = "x".repeat(RECEIPT_CAP as usize).into();
        write(&large);
        assert_eq!(find(&exe), Channel::Release);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_check_is_stored_and_read_back() {
        let dir = std::env::temp_dir().join(format!("gic-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), None);
        let c = Checked {
            checked_at_ms: 5,
            latest: Some("0.4.0".into()),
            moved_to: Some("o/r".into()),
        };
        save(&dir, &c).unwrap();
        assert_eq!(load(&dir), Some(c));
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(load(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
