//! Terminal alerts (NEX-132): tell a user who is away that something
//! needs them. On by default (founder, 2026-10-01): a new review request,
//! CI failing on one of my PRs, a default branch of my world turning red.
//!
//! An alert is a change between two complete reads of the same cache by
//! this process: the first read after start, or after an account switch,
//! is only the baseline. A snoozed PR never alerts. Unknown CI is not
//! failing. The text holds only ngt's words and refs, never titles: lock
//! screens and notification centres show it.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

/// What can alert.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    ReviewRequested,
    CiFailedOnMine,
    MainRed,
}

impl Kind {
    pub const ALL: [Kind; 3] = [Kind::ReviewRequested, Kind::CiFailedOnMine, Kind::MainRed];

    /// Its name in `[alerts] on`, as `ngt next` names the reason.
    pub fn name(self) -> &'static str {
        match self {
            Kind::ReviewRequested => "review_requested",
            Kind::CiFailedOnMine => "ci_failed_on_mine",
            Kind::MainRed => "main_red",
        }
    }

    pub fn parse(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    fn words(self) -> &'static str {
        match self {
            Kind::ReviewRequested => "review requested on",
            Kind::CiFailedOnMine => "CI failed on",
            Kind::MainRed => "default branch turned red in",
        }
    }

    /// Whether this kind needs `:next`'s searches.
    pub fn reads_next(self) -> bool {
        matches!(self, Kind::ReviewRequested | Kind::CiFailedOnMine)
    }
}

/// Alerts keep the syncs they need going while the user is away, up to
/// this long without a key; then ngt waits for the user (the founder's
/// cap, 2026-10-01).
pub const STOP: Duration = Duration::from_secs(8 * 60 * 60);

/// `:next`'s searches sync this often for alerts: the away cadence.
pub const EVERY: Duration = crate::session::schedule::AWAY;

/// What one read of `:next` holds for alerts: per reason and stable PR
/// ID (never the ref: a renamed repo is no news), the ref to name.
pub type Prs = BTreeMap<(Kind, String), String>;

/// The PRs that wait on me for an alert's reason, from one read of
/// `:next`. Snoozed PRs count too: they never alert while snoozed, and
/// one that wakes is not new (NEX-139).
pub fn of_queue(shown: &crate::next::Shown, on: &[Kind]) -> Prs {
    use crate::next::Reason;
    shown
        .queue
        .rows
        .iter()
        .chain(&shown.snoozed)
        .flat_map(|row| {
            row.reasons.iter().filter_map(move |r| {
                let kind = match r {
                    Reason::ReviewRequested => Kind::ReviewRequested,
                    Reason::CiFailedOnMine => Kind::CiFailedOnMine,
                    _ => return None,
                };
                on.contains(&kind)
                    .then(|| ((kind, row.pr.id.to_string()), row.pr.pr_ref.to_string()))
            })
        })
        .collect()
}

/// The kinds whose search this read of `:next` got whole: complete, or
/// missing only PRs an organization hides from the token (NEX-140). For
/// those, a PR that is not in the read left the search.
pub fn complete_kinds(shown: &crate::next::Shown, on: &[Kind]) -> Vec<Kind> {
    use crate::next::Source;
    let whole = |src: Source| {
        shown.queue.sources.iter().any(|(s, st)| {
            *s == src
                && st
                    .as_ref()
                    .is_some_and(crate::cache::SyncStatus::complete_for_token)
        })
    };
    on.iter()
        .copied()
        .filter(|k| match k {
            Kind::ReviewRequested => whole(Source::ReviewRequested),
            Kind::CiFailedOnMine => whole(Source::Mine),
            Kind::MainRed => false,
        })
        .collect()
}

/// Per repo, whether its newest landed commit's CI is red, from one read
/// of `:landed` (rows newest first). Only settled CI counts: running or
/// unknown CI says nothing.
pub fn of_landed(rows: &[crate::landed::LandedRow], now_ms: i64) -> BTreeMap<String, bool> {
    use crate::landed::Ci;
    let mut out = BTreeMap::new();
    for row in rows {
        if out.contains_key(&row.repo) {
            continue;
        }
        match row.ci_at(now_ms) {
            Ci::Pass => {
                out.insert(row.repo.clone(), false);
            }
            Ci::Fail => {
                out.insert(row.repo.clone(), true);
            }
            // The newest is not settled: the one before may be.
            _ => {}
        }
    }
    out
}

/// The repo an alert item names: a branch's repo, or a PR ref's.
pub fn repo_of(name: &str) -> &str {
    name.split_once('#').map_or(name, |(repo, _)| repo)
}

/// What the last complete reads showed, per account: PRs by reason and
/// stable ID. `None`: no read yet, so the next one is the baseline.
#[derive(Debug, Default)]
pub struct Seen {
    prs: Option<BTreeSet<(Kind, String)>>,
    red: Option<BTreeMap<String, bool>>,
}

impl Seen {
    /// The PRs new since the last read. `complete`: the kinds whose
    /// search this read got whole. For those, this read becomes the last;
    /// for the others it only adds to it, so a PR an incomplete read left
    /// out does not alert again when it is back (NEX-134). A search that
    /// is never complete (SSO hides some PRs) still alerts on new ones.
    pub fn new_prs(&mut self, now: Prs, complete: &[Kind]) -> Vec<(Kind, String)> {
        let Some(before) = &mut self.prs else {
            self.prs = Some(now.into_keys().collect());
            return Vec::new();
        };
        let new = now
            .iter()
            .filter(|(key, _)| !before.contains(*key))
            .map(|((kind, _), pr_ref)| (*kind, pr_ref.clone()))
            .collect();
        before.retain(|(k, _)| !complete.contains(k));
        before.extend(now.into_keys());
        new
    }

    /// The repos whose default branch went from green to red. A repo this
    /// read does not settle keeps its last state.
    pub fn new_red(&mut self, now: BTreeMap<String, bool>) -> Vec<(Kind, String)> {
        let Some(before) = &mut self.red else {
            self.red = Some(now);
            return Vec::new();
        };
        let mut new = Vec::new();
        for (repo, red) in now {
            if red && before.get(&repo) == Some(&false) {
                new.push((Kind::MainRed, repo.clone()));
            }
            before.insert(repo, red);
        }
        new
    }
}

/// How the terminal is told: OSC 9 shows a desktop notification in the
/// terminals that read it; elsewhere BEL rings or marks the tab. tmux
/// drops OSC 9 unless `allow-passthrough on`, but passes BEL on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Osc9,
    Bel,
}

impl Method {
    /// From the environment, as Codex chooses (`env` reads a variable).
    pub fn from_env(env: impl Fn(&str) -> Option<String>) -> Method {
        let set = |k: &str| env(k).is_some_and(|v| !v.is_empty());
        if set("TMUX") {
            return Method::Bel;
        }
        let program = env("TERM_PROGRAM").unwrap_or_default();
        let kitty = set("KITTY_WINDOW_ID") || env("TERM").is_some_and(|t| t == "xterm-kitty");
        if kitty || matches!(program.as_str(), "ghostty" | "iTerm.app" | "WezTerm") {
            Method::Osc9
        } else {
            Method::Bel
        }
    }

    /// What goes to the terminal for `text` (from `text`: plain ASCII).
    pub fn bytes(self, text: &str) -> String {
        match self {
            Method::Osc9 => format!("\x1b]9;{text}\x07"),
            Method::Bel => "\x07".into(),
        }
    }
}

/// One alert for a read: the first item and how many more. `None`: none.
pub fn text(items: &[(Kind, String)]) -> Option<String> {
    let mut items = items.to_vec();
    items.sort();
    let (kind, name) = items.first()?;
    let more = match items.len() - 1 {
        0 => String::new(),
        n => format!(", and {n} more"),
    };
    let text = format!("ngt: {} {}{more}", kind.words(), crate::text::clean(name));
    // Plain ASCII only: the terminal gets it inside an escape sequence.
    Some(
        text.chars()
            .map(|c| {
                if c.is_ascii_graphic() || c == ' ' {
                    c
                } else {
                    '?'
                }
            })
            .take(200)
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-321: the scope judges an alert by its repo.
    #[test]
    fn an_alert_names_its_repo() {
        assert_eq!(repo_of("org/app#7"), "org/app");
        assert_eq!(repo_of("org/app"), "org/app");
    }

    /// A read whose stable IDs are the refs.
    fn set(items: &[(Kind, &str)]) -> Prs {
        items
            .iter()
            .map(|(k, s)| ((*k, (*s).to_owned()), (*s).to_owned()))
            .collect()
    }

    /// The first read is the baseline; later reads alert on what is new.
    #[test]
    fn only_new_prs_alert_after_the_first_read() {
        let mut seen = Seen::default();
        let all = Kind::ALL;
        let a = (Kind::ReviewRequested, "o/r#1");
        let b = (Kind::CiFailedOnMine, "o/r#2");
        assert!(seen.new_prs(set(&[a]), &all).is_empty(), "the baseline");
        assert!(seen.new_prs(set(&[a]), &all).is_empty(), "no change");
        assert_eq!(seen.new_prs(set(&[a, b]), &all), [(b.0, b.1.to_owned())]);
        assert!(seen.new_prs(set(&[b]), &all).is_empty(), "one gone");
        // Back again after a complete read without it: a new request.
        assert_eq!(seen.new_prs(set(&[a, b]), &all), [(a.0, a.1.to_owned())]);
    }

    /// NEX-134: an incomplete read alerts on what is new, and forgets
    /// nothing: a PR it left out does not alert when it is back.
    #[test]
    fn an_incomplete_read_adds_and_never_forgets() {
        let mut seen = Seen::default();
        let a = (Kind::ReviewRequested, "o/r#1");
        let b = (Kind::ReviewRequested, "o/r#2");
        let none: [Kind; 0] = [];
        assert!(seen.new_prs(set(&[a]), &none).is_empty(), "the baseline");
        assert!(seen.new_prs(set(&[]), &none).is_empty(), "a left out");
        assert_eq!(seen.new_prs(set(&[b]), &none), [(b.0, b.1.to_owned())]);
        assert!(
            seen.new_prs(set(&[a, b]), &none).is_empty(),
            "a is back: not new"
        );
    }

    /// Green to red alerts; red to red, unknown to red, or a repo the read
    /// does not settle, do not.
    #[test]
    fn only_green_to_red_alerts() {
        let mut seen = Seen::default();
        let red = |pairs: &[(&str, bool)]| -> BTreeMap<String, bool> {
            pairs.iter().map(|(r, v)| ((*r).to_owned(), *v)).collect()
        };
        assert!(
            seen.new_red(red(&[("o/a", false), ("o/b", true)]))
                .is_empty()
        );
        assert_eq!(
            seen.new_red(red(&[("o/a", true), ("o/b", true), ("o/c", true)])),
            [(Kind::MainRed, "o/a".to_owned())]
        );
        assert!(seen.new_red(red(&[])).is_empty(), "nothing settled");
        assert!(seen.new_red(red(&[("o/a", true)])).is_empty(), "still red");
    }

    /// Per repo, the newest landed commit with settled CI decides.
    #[test]
    fn the_newest_settled_landing_decides() {
        use crate::landed::{Ci, LandedRow, PrLink, Release, RevertLink};
        let row = |repo: &str, ci| LandedRow {
            closes: Vec::new(),
            repo_db_id: 1,
            mapped_seq: 1,
            new: false,
            seq: None,
            released_after_ms: None,
            fetched_at_ms: 0,
            repo: repo.into(),
            oid: "a".repeat(40),
            headline: String::new(),
            author_login: None,
            landed_at_ms: 0,
            kind: "push".into(),
            actor_login: None,
            position: 0,
            pr: PrLink::None,
            ci,
            failed: vec![],
            release: Release::Unknown,
            red: vec![],
            reverts: RevertLink::None,
            reverted_by: RevertLink::None,
            retention: crate::ci::Retention::default(),
            pr_facts: None,
            size: None,
            ci_on: None,
            cancelled: vec![],
            checks: Vec::new(),
            passed_on_retry: vec![],
            timing: Default::default(),
            failed_checks: Vec::new(),
        };
        // Newest first: o/a runs, then failed; o/b passed, then failed.
        let rows = [
            row("o/a", Ci::Running),
            row("o/a", Ci::Fail),
            row("o/b", Ci::Pass),
            row("o/b", Ci::Fail),
            row("o/c", Ci::Unknown),
        ];
        let got = of_landed(&rows, 0);
        let want: BTreeMap<String, bool> =
            [("o/a".to_owned(), true), ("o/b".to_owned(), false)].into();
        assert_eq!(got, want);
    }

    #[test]
    fn the_method_follows_the_terminal() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                pairs
                    .iter()
                    .find(|(n, _)| *n == k)
                    .map(|(_, v)| (*v).to_owned())
            }
        };
        assert_eq!(
            Method::from_env(env(&[("TERM_PROGRAM", "ghostty")])),
            Method::Osc9
        );
        assert_eq!(
            Method::from_env(env(&[("TERM", "xterm-kitty")])),
            Method::Osc9
        );
        assert_eq!(
            Method::from_env(env(&[("TERM_PROGRAM", "Apple_Terminal")])),
            Method::Bel
        );
        assert_eq!(
            Method::from_env(env(&[
                ("TERM_PROGRAM", "iTerm.app"),
                ("TMUX", "/tmp/x,1,0")
            ])),
            Method::Bel,
            "tmux drops OSC 9"
        );
        assert_eq!(Method::Osc9.bytes("ngt: x"), "\x1b]9;ngt: x\x07");
        assert_eq!(Method::Bel.bytes("ngt: x"), "\x07");
    }

    #[test]
    fn the_text_names_the_first_and_counts_the_rest() {
        assert_eq!(text(&[]), None);
        let one = [(Kind::CiFailedOnMine, "cli/cli#7".to_owned())];
        assert_eq!(text(&one).unwrap(), "ngt: CI failed on cli/cli#7");
        let three = [
            (Kind::MainRed, "cli/cli".to_owned()),
            (Kind::ReviewRequested, "o/r#\u{7}1".to_owned()),
            (Kind::CiFailedOnMine, "o/r#2".to_owned()),
        ];
        let t = text(&three).unwrap();
        assert!(t.starts_with("ngt: review requested on o/r#"), "{t}");
        assert!(t.ends_with(", and 2 more"), "{t}");
        assert!(t.bytes().all(|b| (0x20..0x7f).contains(&b)), "{t:?}");
    }
}
