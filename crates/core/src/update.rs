//! Update notice (NEX-191, founder decisions in NEX-165).
//!
//! The TUI asks once a day whether a newer ngt was released: one GET of
//! the latest release, with no token and no identifiers. A newer version
//! shows as a message in the header, and as a line on stderr after the
//! TUI quits. Never in the CLI, JSON, agent mode or CI. ngt never updates
//! itself.
//!
//! The words come from the parsed version numbers and a fixed URL, never
//! from the release's own text: that is host text.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The repository whose releases are ngt's. Renamed with the name (NEX-7).
pub const RELEASES_REPO: &str = "torbenlabs97/next-gen-tui";

/// At most one check a day.
pub const CHECK_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

const FILE: &str = "update-check.json";

/// Whether the check may run: not with `NGT_NO_UPDATE_NOTIFIER` or
/// `DO_NOT_TRACK` set (any value but empty or `0`), and not in CI.
pub fn enabled(env: impl Fn(&str) -> Option<String>) -> bool {
    let set = |k: &str| env(k).is_some_and(|v| !v.trim().is_empty() && v.trim() != "0");
    ![
        "NGT_NO_UPDATE_NOTIFIER",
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
    /// Release archives or the installers: get the new release.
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
}

/// A newer release than the one running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub latest: Version,
    pub current: String,
    pub channel: Channel,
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
        })
    }

    /// The release page, built from fixed parts and the parsed version.
    pub fn url(&self) -> String {
        format!(
            "https://github.com/{RELEASES_REPO}/releases/tag/v{}",
            self.latest
        )
    }

    /// One line for the header. Short, so it fits 80 columns: the link
    /// comes in the line after quit.
    pub fn header(&self) -> String {
        match self.channel {
            Channel::Homebrew => format!("ngt {} is out: brew upgrade ngt", self.latest),
            Channel::Release => format!("ngt {} is out; quit to see the link", self.latest),
        }
    }

    /// The lines for stderr after the TUI quits.
    pub fn after_quit(&self) -> String {
        match self.channel {
            Channel::Homebrew => format!(
                "ngt {} is out (you have {}). Update: brew upgrade ngt\nRelease notes: {}",
                self.latest,
                self.current,
                self.url()
            ),
            Channel::Release => format!(
                "ngt {} is out (you have {}). Get it from {}",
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
            &[("NGT_NO_UPDATE_NOTIFIER", "1")][..],
            &[("NGT_NO_UPDATE_NOTIFIER", "yes")],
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
        let brew = Path::new("/opt/homebrew/Cellar/ngt/0.3.1/bin/ngt");
        assert_eq!(Channel::of(brew), Channel::Homebrew);
        let linuxbrew = Path::new("/home/linuxbrew/.linuxbrew/Cellar/ngt/0.3.1/bin/ngt");
        assert_eq!(Channel::of(linuxbrew), Channel::Homebrew);
        assert_eq!(
            Channel::of(Path::new("/home/a/.cargo/bin/ngt")),
            Channel::Release
        );

        let n = Notice::new("0.4.0", "0.3.1", Channel::Homebrew).unwrap();
        assert_eq!(n.header(), "ngt 0.4.0 is out: brew upgrade ngt");
        assert_eq!(
            n.after_quit(),
            "ngt 0.4.0 is out (you have 0.3.1). Update: brew upgrade ngt\n\
             Release notes: https://github.com/torbenlabs97/next-gen-tui/releases/tag/v0.4.0"
        );
        let n = Notice::new("v0.4.0", "0.4.0-rc.2", Channel::Release).unwrap();
        assert_eq!(n.header(), "ngt 0.4.0 is out; quit to see the link");
        assert_eq!(
            n.after_quit(),
            "ngt 0.4.0 is out (you have 0.4.0 pre-release). Get it from \
             https://github.com/torbenlabs97/next-gen-tui/releases/tag/v0.4.0"
        );
    }

    #[test]
    fn the_check_is_stored_and_read_back() {
        let dir = std::env::temp_dir().join(format!("ngt-update-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), None);
        let c = Checked {
            checked_at_ms: 5,
            latest: Some("0.4.0".into()),
        };
        save(&dir, &c).unwrap();
        assert_eq!(load(&dir), Some(c));
        std::fs::write(dir.join(FILE), "not json").unwrap();
        assert_eq!(load(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
