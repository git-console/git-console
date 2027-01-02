//! What landed on the default branch (NEX-50): the commits each push or
//! merge put there, with their PR and the CI that ran on them.
//!
//! Research: `docs/research/engineering/20-flow-market-and-inbox.md`.
//! - The landing time is the activity event's time (NEX-48), never the
//!   commit date. The commits of one landing are the first-parent chain
//!   from the event's `after` back to its `before`.
//! - CI comes from the Actions runs list, `push` and `merge_group` only:
//!   check suites also carry issue and comment workflows (a tip commit on
//!   cli/cli had 160). Whether a landing passed is GitHub's rollup of all
//!   checks and statuses (NEX-333): other CI apps such as Buildkite and
//!   CodSpeed are only there. The runs keep retries, run links and the
//!   red line; `ci_with` joins the two.
//! - What is not known reads unknown: a PR list that stopped early, a
//!   runs list that does not reach back to the landing.
//! - The first release that holds a commit (NEX-65): published releases,
//!   or tags in a repo without releases. The store keeps the branch's
//!   first-parent chain with a number per commit, older is lower. A tag
//!   holds a commit when the commit's number is at or below the number of
//!   the newest chain commit the tag holds. A tag that moves is never
//!   "the" release; backports go by ancestry only.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Duration;

use crate::events::EventRecord;

pub mod health;

/// Landings are mapped this far back (and `:landed` shows at most this).
pub const REACH: Duration = Duration::from_secs(30 * 24 * 3600);

/// A quiet repo's default branch and tip are read again after this
/// (#908): the branch can be renamed, and the tip moves. One small read
/// per quiet repo per day.
pub const TIP_REFRESH: Duration = Duration::from_secs(24 * 3600);

/// A stored tip read older than this is not shown (#908): the refresh
/// period and a day of margin for an app that was not running.
pub const TIP_SHOWN: Duration = Duration::from_secs(2 * 24 * 3600);

/// History pages (100 commits each) read in one sync of one repo: from
/// the tip first, then below the stored frontier (NEX-175).
pub const MAX_HISTORY_PAGES: usize = 10;

/// A walk below the frontier stops when every first parent of its last
/// page was committed this long before the oldest unreached landing
/// (NEX-175). A commit is committed before it lands; the margin covers
/// clocks that are off.
pub const DEEP_SLACK: Duration = Duration::from_secs(24 * 3600);

/// The event kinds that move a default branch.
pub const LANDING_KINDS: [&str; 4] = ["push", "pr_merge", "merge_queue_merge", "force_push"];

/// A commit of the default branch's history, as the host reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainCommit {
    pub oid: String,
    /// The first parent; `None` for a root commit.
    pub parent: Option<String>,
    pub headline: String,
    pub author_login: Option<String>,
    /// The commit it reverts, from its message or, for a merge, from its
    /// merged branch tip's (NEX-69). See `revert_names`.
    pub reverts: RevertRead,
    /// Its committer time, as the host reported it (NEX-175). `None`: the
    /// host gave none.
    pub committed_at_ms: Option<i64>,
}

/// What a commit's message says the commit reverts (NEX-69, #726).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RevertRead {
    /// It names no revert.
    #[default]
    None,
    /// It reverts this commit: one whole object ID, lowercase.
    Commit(String),
    /// It reverts each of these commits (#831): two or more distinct whole
    /// object IDs, lowercase, in the order the message names them. A
    /// squash of several reverts writes this.
    Commits(Vec<String>),
    /// It names a revert that gic cannot read for sure: an abbreviated
    /// ID, a PR whose commit on the branch is not certain, or only a
    /// title. Not known, never "reverts nothing".
    NotKnown,
    /// It names a PR or a title, and the host did not answer which commit
    /// that is. Not known either, and asked again.
    NotRead,
}

impl RevertRead {
    /// The one commit it reverts, when it names only one.
    pub fn oid(&self) -> Option<&str> {
        match self {
            Self::Commit(oid) => Some(oid),
            Self::None | Self::Commits(_) | Self::NotKnown | Self::NotRead => None,
        }
    }

    /// The commits it reverts, when it names two or more (#831). Empty
    /// for each other read.
    pub fn several(&self) -> &[String] {
        match self {
            Self::Commits(oids) => oids,
            Self::None | Self::Commit(_) | Self::NotKnown | Self::NotRead => &[],
        }
    }

    /// Whether gic knows what the commit reverts, if anything.
    pub fn is_known(&self) -> bool {
        !matches!(self, Self::NotKnown | Self::NotRead)
    }

    /// The reverts of these whole object IDs, lowercase. One named twice
    /// counts once.
    pub fn of(oids: impl IntoIterator<Item = String>) -> Self {
        let mut all: Vec<String> = Vec::new();
        for oid in oids {
            if !all.contains(&oid) {
                all.push(oid);
            }
        }
        match <[String; 1]>::try_from(all) {
            Ok([oid]) => Self::Commit(oid),
            Err(all) if all.is_empty() => Self::None,
            Err(all) => Self::Commits(all),
        }
    }
}

/// A PR that a message says it reverts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedPr {
    /// `owner/repo` as written. `None`: the commit's own repo.
    pub repo: Option<String>,
    pub number: u64,
}

/// What a commit's messages name as reverted, before the host is asked
/// which commit a PR is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RevertNames {
    /// Whole object IDs, lowercase.
    pub commits: Vec<String>,
    pub prs: Vec<NamedPr>,
    /// It names one more that cannot be read: an abbreviated ID, or a
    /// part of a PR.
    pub unclear: bool,
}

impl RevertNames {
    pub fn is_empty(&self) -> bool {
        self.commits.is_empty() && self.prs.is_empty() && !self.unclear
    }
}

/// What the messages of one commit say it reverts: its own, and for a
/// merge its merged branch tip's (cli/cli#14462). The messages are host
/// text. A line is read only where git and GitHub write a revert: at
/// indent 0, after the squash body's `* ` bullet, or at the bullet's
/// indent of 2 spaces. There a line that starts with "This reverts
/// commit " (git's words, also GitHub's revert button's) and one whole
/// 40- or 64-hex ID names that commit, and "Reverts owner/repo#12" (the
/// revert button's PR body, when a squash or a merge takes it) names that
/// PR. Two or more such lines (a squash of several reverts) name each
/// (#831). An ID that is not whole is unclear (#726), and so is a part of
/// a PR. A line elsewhere (quoted, in a list, deeper, or the words inside
/// a sentence) names no revert.
pub fn revert_names(messages: &[&str]) -> RevertNames {
    const MARK: &str = "This reverts commit ";
    let mut names = RevertNames::default();
    for line in messages.iter().flat_map(|m| m.lines()) {
        let Some(line) = read_place(line) else {
            continue;
        };
        if let Some(pr) = reverted_pr(line) {
            if line.to_ascii_lowercase().contains("partial") {
                names.unclear = true;
            } else if !names.prs.contains(&pr) {
                names.prs.push(pr);
            }
            continue;
        }
        let Some(rest) = line.strip_prefix(MARK) else {
            continue;
        };
        let hex: String = rest.chars().take_while(char::is_ascii_hexdigit).collect();
        let whole = matches!(hex.len(), 40 | 64)
            && !rest[hex.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_');
        if !whole {
            names.unclear = true;
            continue;
        }
        let oid = hex.to_ascii_lowercase();
        if !names.commits.contains(&oid) {
            names.commits.push(oid);
        }
    }
    names
}

/// What a title says it reverts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevertTitle<'a> {
    /// `Revert "X"`, as git and GitHub write it: this title. It is a
    /// revert, also when nothing says of what.
    Of(&'a str),
    /// Any other title that starts with the word: "revert(ui): x",
    /// "Revert the pin of y". A person's words: it can undo by hand.
    Free,
}

/// Whether a commit's title says that it reverts something. A squash
/// can keep the title alone: GitHub then writes `Revert "X" (#12)` and no
/// body, which names no commit (microsoft/playwright 2026-12).
pub fn revert_title(title: &str) -> Option<RevertTitle<'_>> {
    let (word, rest) = title.split_at_checked("revert".len())?;
    if !word.eq_ignore_ascii_case("revert")
        || rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '-')
    {
        return None;
    }
    let named = without_pr(title).0;
    Some(
        match (named.strip_prefix("Revert \"")).and_then(|t| t.strip_suffix('"')) {
            Some(of) if !of.is_empty() => RevertTitle::Of(of),
            _ => RevertTitle::Free,
        },
    )
}

/// A squash's title without the ` (#12)` GitHub adds, and that number.
pub fn without_pr(title: &str) -> (&str, Option<u64>) {
    let found = title.strip_suffix(')').and_then(|t| {
        let (rest, number) = t.rsplit_once(" (#")?;
        Some((rest, Some(pr_number(number)?)))
    });
    found.unwrap_or((title, None))
}

fn pr_number(s: &str) -> Option<u64> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
        .filter(|n| *n > 0)
}

/// A line's text where `revert_names` reads one: at indent 0, after `* `,
/// or at an indent of 2 spaces. `None`: another place.
fn read_place(line: &str) -> Option<&str> {
    let text = line
        .strip_prefix("* ")
        .or_else(|| line.strip_prefix("  "))
        .unwrap_or(line);
    (!text.starts_with(char::is_whitespace)).then_some(text)
}

/// The PR of a line "Reverts owner/repo#12" or "Reverts #12", as GitHub's
/// revert button writes a PR body.
fn reverted_pr(line: &str) -> Option<NamedPr> {
    let word = line.strip_prefix("Reverts ")?.split_whitespace().next()?;
    let word = word.trim_end_matches(['.', ',', ';', ':', ')']);
    let (repo, number) = word.split_once('#')?;
    let name = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    let named = repo
        .split_once('/')
        .is_some_and(|(o, r)| name(o) && name(r));
    (repo.is_empty() || named).then_some(())?;
    Some(NamedPr {
        repo: named.then(|| repo.to_owned()),
        number: pr_number(number)?,
    })
}

/// A revert link between two commits of one branch (NEX-69).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RevertLink {
    /// Not known: stored before gic read commit messages.
    Unknown,
    None,
    /// That commit, on the branch, with its PR as stored.
    Commit {
        oid: String,
        pr: PrLink,
    },
}

/// Whether a landed commit's change is still in, by the stored chain and
/// landings (NEX-69, #662): what reverts it, and whether a commit that
/// could do so was not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevertState {
    /// No stored commit reverts it, and none that could is unread.
    None,
    /// Its release holds it, and a commit above the release's place
    /// reverts it: the release has the change, a later one may not.
    AfterRelease,
    /// A stored commit reverts it, and every commit after that revert was
    /// read: none undid it. No release holds the change.
    Reverted,
    /// A stored commit reverts it, and another reverts that revert:
    /// whether the change is in now is not known.
    RevertReverted,
    /// A stored commit reverts it, and whether a later one undid that, or
    /// whether its release came before, is not known: the message of a
    /// commit after it on the chain was not read, or the revert is off
    /// the stored chain.
    UndoneNotKnown,
    /// A stored commit reverts it, and nothing undid that. Its release is
    /// not known: one may have held it before the revert.
    ReleaseNotKnown,
    /// The message of a commit that could revert it was not read: one of
    /// the chain between it and its release (or the tip).
    NotKnown,
}

/// The stored commits that revert one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reverts {
    /// Another stored commit reverts one of them.
    pub undone: bool,
    /// The chain number of the lowest of them.
    pub first: Option<i64>,
    /// When the first of them landed. `None`: not known of one.
    pub landed_ms: Option<i64>,
    /// One of them is off the stored chain: its place is not known.
    pub off: bool,
    /// The newest of them and its PR, as stored.
    pub by: (String, PrLink),
}

/// One repo's reverts, for the rule below: one read answers every commit
/// of the repo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoReverts {
    /// By the commit they revert.
    pub of: HashMap<String, Reverts>,
    /// The numbers of the chain commits whose message was not read, lowest
    /// first.
    pub gaps: Vec<i64>,
    /// When the newest landing whose revert link was not read landed,
    /// on the host's clock (NEX-69). `None`: it holds none. A revert
    /// lands after the change it reverts, so such a landing makes only
    /// the changes that landed before it, or with it, not known (#898).
    /// `i64::MAX`: one whose time is not stored, which could be any.
    pub landing_unread_ms: Option<i64>,
    /// The commits of its releases that are on the stored chain. Another
    /// release is cut from a branch, which can hold a backported revert.
    pub chain_tags: HashSet<String>,
}

/// Each repo's reverts, by its ID.
#[derive(Debug, Default)]
pub struct AllReverts {
    pub repos: HashMap<i64, RepoReverts>,
    none: RepoReverts,
}

impl AllReverts {
    pub fn of(&self, repo: i64) -> &RepoReverts {
        self.repos.get(&repo).unwrap_or(&self.none)
    }
}

impl RepoReverts {
    /// Whether the message of a chain commit above `after`, up to `upto`,
    /// was not read.
    fn gap(&self, after: i64, upto: i64) -> bool {
        let next = self.gaps.partition_point(|g| *g <= after);
        self.gaps.get(next).is_some_and(|g| *g <= upto)
    }

    /// Whether release `name` can hold a backport of one of `r`: its commit
    /// is on a release branch, and it was published after the first landed.
    fn may_backport(&self, r: &Reverts, name: &str, tags: &[StoredTag]) -> bool {
        tag_of(name, tags).is_some_and(|t| {
            !self.chain_tags.contains(&t.tag.commit_oid)
                && r.landed_ms.is_none_or(|at| t.tag.at_ms >= at)
        })
    }

    /// Whether a commit above `seq` could revert it, unread.
    pub fn unread_above(&self, seq: Option<i64>) -> bool {
        seq.is_some_and(|s| self.gap(s, i64::MAX))
    }

    /// Where the change of commit `oid` stands: the one rule (#662) of
    /// Landed, its release heads, the PR's journey, `pr status`, x-ray and
    /// the issue path. `seq`: its number on the stored chain; `landed_ms`
    /// and `fetched_ms`: as for `first_release`.
    ///
    /// Only commits up to the claim's end matter: "in v1" ends at v1's
    /// place, and a revert above it leaves the change in v1. "Not
    /// released" and "reverted" end at the tip. The release of a reverted
    /// change is the first published whose place is below the lowest
    /// revert: one published before it can hold the revert too (a nightly,
    /// while the release is cut from an older commit).
    pub fn place(
        &self,
        oid: &str,
        seq: Option<i64>,
        landed_ms: i64,
        fetched_ms: i64,
        tags: &[StoredTag],
        state: &TagState,
    ) -> Placed {
        let first = |below: Option<i64>| release_in(seq, below, landed_ms, fetched_ms, tags, state);
        let Some(r) = self.of.get(oid) else {
            let release = first(None);
            let end = match &release {
                Release::Tag { name, .. } => place_of(name, tags),
                Release::NotYet => Some(i64::MAX),
                Release::NoReleases | Release::Unknown => None,
            };
            let revert = match (seq, end) {
                (Some(seq), Some(end)) if self.gap(seq, end) => RevertState::NotKnown,
                _ => RevertState::None,
            };
            // A commit not read yet could name it: unknown, not "none".
            // A landing not read that landed before it cannot (#898).
            let unread_after = self.landing_unread_ms.is_some_and(|at| at >= landed_ms);
            let by = match unread_after || self.unread_above(seq) {
                true => RevertLink::Unknown,
                false => RevertLink::None,
            };
            return Placed {
                release,
                revert,
                by,
            };
        };
        let by = RevertLink::Commit {
            oid: r.by.0.clone(),
            pr: r.by.1,
        };
        // In a release that came before every revert: `Placed::of` that
        // release, with the revert beside it.
        let before = r.first.map_or(Release::Unknown, |f| first(Some(f)));
        let base = match (&before, seq) {
            (Release::Tag { name, .. }, Some(seq)) => {
                place_of(name, tags).map(|b| (name.as_str(), seq, b))
            }
            _ => None,
        };
        if let Some((name, seq, base)) = base {
            let (revert, by) = if r.off {
                // The one off the chain may be in the release too.
                (RevertState::UndoneNotKnown, by)
            } else if self.gap(seq, base) || self.may_backport(r, name, tags) {
                (RevertState::ReleaseNotKnown, by)
            } else if r.undone {
                // One may stand all the same: undone once, reverted again.
                (RevertState::AfterRelease, RevertLink::Unknown)
            } else {
                (RevertState::AfterRelease, by)
            };
            return Placed {
                release: before,
                revert,
                by,
            };
        }
        let revert = match r.first {
            _ if r.undone => RevertState::RevertReverted,
            // A revert off the stored chain has no "after" to check.
            None => RevertState::UndoneNotKnown,
            // From the lowest: one between two reverts may have undone the
            // first, and a release there then holds the change.
            Some(first) if self.gap(first, i64::MAX) => RevertState::UndoneNotKnown,
            Some(_) if before == Release::Unknown => RevertState::ReleaseNotKnown,
            Some(_) => RevertState::Reverted,
        };
        Placed {
            release: first(None),
            revert,
            by,
        }
    }
}

/// The place of release `name` on the chain.
fn place_of(name: &str, tags: &[StoredTag]) -> Option<i64> {
    tag_of(name, tags).and_then(|t| t.base_seq)
}

fn tag_of<'a>(name: &str, tags: &'a [StoredTag]) -> Option<&'a StoredTag> {
    tags.iter().find(|t| !t.moving && t.tag.name == name)
}

/// What `RepoReverts::place` says of one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The release that ships it (`AfterRelease`), else the first that
    /// holds the commit.
    pub release: Release,
    pub revert: RevertState,
    /// The commit that reverts it. `None`: none does. `Unknown`: a commit
    /// that could do so was not read, or a release holds the change and a
    /// later revert of it was reverted: whether one stands is not known.
    pub by: RevertLink,
}

impl Placed {
    pub fn placement(&self) -> Placement {
        Placement::of(self.revert, &self.release)
    }
}

/// A release that held a landed commit when gic last placed it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptRelease {
    pub name: String,
    /// The commit it named then: at another one it is another release.
    pub commit_oid: String,
    pub at_ms: i64,
    pub prerelease: bool,
    /// `at_ms` is a GitHub Release's publish time, not a tag's commit
    /// time.
    pub published: bool,
}

/// What stays of a landed commit's placement once it leaves the reach: the
/// stored chain and the list of releases go back about 30 days, the landing
/// stays for 90.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    /// The first release that held it.
    pub first: KeptRelease,
    /// The first stable one, beside a `first` that is a prerelease.
    pub stable: Option<KeptRelease>,
    /// The commit that reverts it after that release, as `Placed::by`,
    /// with no PR: a chain commit with no landing goes with the chain.
    pub reverted_by: RevertLink,
}

impl Kept {
    /// What to keep of a commit placed in `any`, and among the stable
    /// releases in `stable`. `None`: no release ships it.
    pub fn of(
        any: &Placed,
        stable: Option<&Placed>,
        tags: &[StoredTag],
        state: &TagState,
    ) -> Option<Self> {
        let kept = |p: &Placed| match p.placement() {
            Placement::Release(Release::Tag { name, .. }) => {
                tag_of(&name, tags).map(|t| KeptRelease {
                    name,
                    commit_oid: t.tag.commit_oid.clone(),
                    at_ms: t.tag.at_ms,
                    prerelease: t.tag.prerelease,
                    published: state.source == Some(TagSource::Releases),
                })
            }
            _ => None,
        };
        let first = kept(any)?;
        let stable = stable.filter(|_| first.prerelease).and_then(kept);
        Some(Self {
            first,
            stable,
            reverted_by: match &any.by {
                RevertLink::Commit { oid, .. } => RevertLink::Commit {
                    oid: oid.clone(),
                    pr: PrLink::Unknown,
                },
                by => by.clone(),
            },
        })
    }

    /// What a new read of releases leaves of it. A listed release counts
    /// only at the commit it had, and with the mark it has now (a
    /// prerelease can become the release). One that a list this long must
    /// hold, and does not, was deleted.
    pub fn after_read(self, tags: &[StoredTag], state: &TagState) -> Option<Self> {
        let still = |k: KeptRelease| match tags.iter().find(|t| t.tag.name == k.name) {
            Some(t) => (!t.moving && t.tag.commit_oid == k.commit_oid).then_some(KeptRelease {
                prerelease: t.tag.prerelease,
                ..k
            }),
            None => (state.complete_from_ms.is_none_or(|from| k.at_ms < from)).then_some(k),
        };
        let stable = self.stable.and_then(still);
        let reverted_by = self.reverted_by;
        match still(self.first) {
            Some(first) => Some(Self {
                stable: stable.filter(|_| first.prerelease),
                first,
                reverted_by,
            }),
            // A nightly goes; the stable release after it still holds the
            // change.
            None => stable.map(|first| Self {
                first,
                stable: None,
                reverted_by,
            }),
        }
    }

    /// The first stable release it knows.
    pub fn first_stable(&self) -> Option<&KeptRelease> {
        match self.first.prerelease {
            true => self.stable.as_ref(),
            false => Some(&self.first),
        }
    }
}

impl RepoReverts {
    /// Where commit `oid` stands by `kept`, its first release or its first
    /// stable one (`release`), when `place` says that its release is not
    /// known (`live`). A release published later is never its first one,
    /// and an older one was known not to hold it. `None`: the kept release
    /// proves nothing. A revert that landed after the release was
    /// published is not in it; of an earlier one the release can hold both.
    pub fn place_kept(
        &self,
        oid: &str,
        seq: Option<i64>,
        live: &Placed,
        kept: &Kept,
        release: &KeptRelease,
    ) -> Option<Placed> {
        if live.release != Release::Unknown {
            return None;
        }
        let (revert, by) = match (self.of.get(oid), &kept.reverted_by) {
            (Some(r), _) => {
                let after = release.published && r.landed_ms.is_some_and(|at| at >= release.at_ms);
                if !after {
                    return None;
                }
                let by = match r.undone {
                    true => RevertLink::Unknown,
                    false => live.by.clone(),
                };
                (RevertState::AfterRelease, by)
            }
            (None, by @ RevertLink::Commit { .. }) => (RevertState::AfterRelease, by.clone()),
            (None, RevertLink::Unknown) => (RevertState::None, RevertLink::Unknown),
            // Every commit of the chain is above one that left it: one not
            // read could revert it.
            (None, RevertLink::None) if seq.is_none() && !self.gaps.is_empty() => {
                (RevertState::None, RevertLink::Unknown)
            }
            (None, RevertLink::None) => (RevertState::None, live.by.clone()),
        };
        Some(Placed {
            release: Release::Tag {
                name: release.name.clone(),
                prerelease: release.prerelease,
            },
            revert,
            by,
        })
    }

    /// What reverts commit `oid`, for the release kept of it: a revert of
    /// a chain commit goes with the chain. `None`: no stored commit does.
    pub fn kept_link(&self, oid: &str) -> Option<RevertLink> {
        self.of.get(oid).map(|r| match r.undone {
            true => RevertLink::Unknown,
            false => RevertLink::Commit {
                oid: r.by.0.clone(),
                pr: PrLink::Unknown,
            },
        })
    }
}

/// Whether a change's placement among all releases (`any`) says where it
/// ships, and not its placement among the stable ones (`stable`, of the
/// first stable release `stable_release`). The one rule of an issue's
/// ship (`issues::ship_placement`, #927) and a PR's journey
/// (`LandedRow::ship_placement`, #945). A prerelease is a stop on the way
/// (#904): when no stable release holds the change yet, the first
/// prerelease that does is its place, and a commit above it that was not
/// read cannot release it. A revert before any stable release: `any` says
/// whether a prerelease held the change first, or that this is not
/// known; never "reverted" when that is not known. A repo that publishes
/// prereleases makes releases.
pub fn any_ships(any: &Placement, stable: &Placement, stable_release: &Release) -> bool {
    let on_the_way = matches!(
        any,
        Placement::Release(Release::Tag {
            prerelease: true,
            ..
        })
    );
    let no_stable = matches!(stable_release, Release::NotYet | Release::NoReleases);
    match stable {
        Placement::Reverted | Placement::Release(Release::NoReleases) => true,
        Placement::Release(Release::NotYet) => on_the_way,
        Placement::RevertNotKnown => on_the_way && no_stable,
        _ => false,
    }
}

/// Where a landed change stands among the stable releases only (#904):
/// `RepoReverts::place` of its repo's list without the prereleases, by
/// the same rules (placement, reverts, a revert of a revert).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stable {
    pub release: Release,
    pub revert: RevertState,
    /// As `LandedRow::released_after_ms`, of this release.
    pub released_after_ms: Option<i64>,
    /// `TagState::only_prereleases`: no stable release will come to end
    /// its path.
    pub only_prereleases: bool,
}

/// Where a landed change stands (#662): its first release, or that it
/// was reverted, or that this is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Placement {
    /// A stored commit of the branch reverts it, and nothing undid that: no
    /// release holds it.
    Reverted,
    /// It was reverted, and the revert was reverted: whether the change
    /// is in now is not known (second review of NEX-422).
    RevertReverted,
    /// It was reverted; whether a later commit undid that is not known
    /// (NEX-422 follow-up).
    RevertUndoneNotKnown,
    /// It was reverted; whether a release held it before is not known
    /// (review of #707).
    RevertReleaseNotKnown,
    /// Whether a later commit reverts it is not known.
    RevertNotKnown,
    /// Its first release. A commit above a release's place may revert the
    /// change (`reverted_by`): that release holds it all the same.
    Release(Release),
}

impl Placement {
    pub fn of(revert: RevertState, release: &Release) -> Self {
        match (revert, release) {
            (RevertState::Reverted, _) => Self::Reverted,
            (RevertState::RevertReverted, _) => Self::RevertReverted,
            (RevertState::UndoneNotKnown, _) => Self::RevertUndoneNotKnown,
            (RevertState::ReleaseNotKnown, _) => Self::RevertReleaseNotKnown,
            // Only a claim needs to know of a revert: "no releases" and
            // "not known" claim nothing.
            (RevertState::NotKnown, Release::Tag { .. } | Release::NotYet) => Self::RevertNotKnown,
            (_, release) => Self::Release(release.clone()),
        }
    }

    /// Why it is not known whether the change shipped. `None`: known.
    pub fn unknown(&self) -> Option<crate::issues::ShipUnknown> {
        use crate::issues::ShipUnknown;
        match self {
            Self::RevertReverted => Some(ShipUnknown::RevertReverted),
            Self::RevertUndoneNotKnown => Some(ShipUnknown::RevertUndoneNotKnown),
            Self::RevertReleaseNotKnown => Some(ShipUnknown::RevertReleaseNotKnown),
            Self::RevertNotKnown => Some(ShipUnknown::RevertNotKnown),
            Self::Release(Release::Unknown) => Some(ShipUnknown::NotPlaced),
            Self::Reverted | Self::Release(_) => None,
        }
    }

    /// Its word in JSON's `ship`, as an issue's (NEX-425).
    pub fn key(&self) -> &'static str {
        match self {
            Self::Reverted => "reverted",
            Self::Release(Release::Tag { .. }) => "released",
            Self::Release(Release::NotYet) => "unreleased",
            Self::Release(Release::NoReleases) => "no_releases",
            Self::RevertReverted
            | Self::RevertUndoneNotKnown
            | Self::RevertReleaseNotKnown
            | Self::RevertNotKnown
            | Self::Release(Release::Unknown) => "unknown",
        }
    }
}

/// A repo's name and visibility, as the host says them now. gic reads a
/// repo by its ID, so a rename fails no read: nothing else says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoNow {
    pub full_name: String,
    pub is_private: bool,
}

/// One page of the default branch's history, newest first. It holds
/// every ancestor, not only first parents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MainHistory {
    /// The repo's name and visibility now. `None`: the host did not say.
    pub repo: Option<RepoNow>,
    /// The branch name, for example `main`.
    pub branch: String,
    pub tip: String,
    pub commits: Vec<MainCommit>,
    /// The cursor of the next, older page.
    pub next: Option<String>,
}

/// One page of the history below a commit, newest first (NEX-175).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    pub commits: Vec<MainCommit>,
    /// The cursor of the next, older page.
    pub next: Option<String>,
}

/// What the host says about a landed commit's PR, read with its link at
/// no extra cost (NEX-162). Host text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrFacts {
    pub title: String,
    /// `None`: GitHub gave no account. A deleted account is GitHub's
    /// `ghost` user (NEX-237).
    pub author_login: Option<String>,
    /// As GitHub types the account (NEX-237, NEX-262): a bot, a person,
    /// or not known (stored before gic read it).
    pub author_kind: gic_proto::AuthorKind,
    /// The author's tie to the repo (GitHub's `authorAssociation`),
    /// verbatim; `None`: not known.
    pub author_association: Option<String>,
    /// A person reviewed the PR (#676): a review by a person's account
    /// that is not the PR's author, in any state (approved, changes
    /// asked, commented, dismissed). `Some(false)`: the host listed every
    /// review, and each is a bot's or the author's own. `None`: not known
    /// (stored before gic read it, not read with these facts, or more
    /// reviews than one read holds).
    pub person_reviewed: Option<bool>,
}

/// A merged PR and the commit its merge put on the base branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPr {
    pub number: u64,
    pub merge_oid: String,
    pub facts: PrFacts,
    /// When it merged and who merged it. `None`: this read does not ask.
    pub merge: Option<Merge>,
}

/// The merge that put a commit on the branch, as the host says it of the
/// PR: for a merge with no event (rule 119).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Merge {
    /// The host's timestamp, verbatim.
    pub at: String,
    pub at_ms: i64,
    /// Who merged it, as the events name an account (an app's login ends
    /// in `[bot]`). `None`: the host named nobody.
    pub by_login: Option<String>,
    pub by_db_id: Option<u64>,
    pub by_kind: gic_proto::AuthorKind,
}

/// A commit's PR as the host associates it, with what it says about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPr {
    pub oid: String,
    pub link: PrLink,
    /// Only with a PR link.
    pub facts: Option<PrFacts>,
    /// Only when the commit is the PR's own merge commit.
    pub merge: Option<Merge>,
}

/// A merged PR's size, as the host counts it. A merged PR's size does
/// not change, so it is read once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrSize {
    pub number: u64,
    /// `None`: the host gave no size, or the PR is not merged.
    pub size: Option<crate::cache::Size>,
    /// The author's tie to the repo, verbatim: for landings stored before
    /// schema step 114, which a later sync does not read again. `None`:
    /// not known.
    pub author_association: Option<String>,
}

/// The issues a merged PR closes, as one read gave them (#613): for
/// Landed's release heads and its `closes #n`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrCloses {
    pub number: u64,
    /// The PR's `updatedAt` the read saw (host time): the links hold for
    /// that update.
    pub updated_ms: i64,
    /// Each issue as `owner/name` (host text) and number, in the host's
    /// order.
    pub issues: Vec<(String, u64)>,
    /// The PR closes more issues than were read, or an issue was not
    /// readable (an organization kept it from the token).
    pub more: bool,
}

/// What one read of merged PRs' closing links gave (#613). A PR in no
/// list was not reached (a network or server failure): it is read again
/// at the next sync.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClosesRead {
    /// Merged PRs read.
    pub reads: Vec<PrCloses>,
    /// PRs with no links to read: not merged, with the `updatedAt` read
    /// (`Some`), or gone (`None`: GitHub found no PR of that number).
    /// Their links stay not known, and they are not read again.
    pub unreadable: Vec<(u64, Option<i64>)>,
    /// PRs whose read failed for a reason the same query meets again (a
    /// malformed answer): a strike each (`events::FAILED_AGAIN`).
    pub failed: Vec<u64>,
}

/// Merged PRs into the default branch, newest updated first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergedPrs {
    pub prs: Vec<MergedPr>,
    /// The list holds every PR merged since the time asked for.
    pub complete: bool,
}

/// What the host says about one commit's PR.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrLink {
    Pr(u64),
    /// No PR is associated: a direct push.
    None,
    Unknown,
}

/// One GitHub Actions run, as the host reported it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRun {
    pub run_id: u64,
    pub workflow_id: u64,
    pub name: String,
    /// `push` or `merge_group`.
    pub event: String,
    pub head_sha: String,
    /// `queued`, `in_progress`, `completed`, … verbatim.
    pub status: String,
    pub conclusion: Option<String>,
    pub attempt: u32,
    /// GitHub's answer gave the attempt (`run_attempt`, NEX-440). `false`:
    /// a host that does not give it (#406 met a server without it), or a
    /// run read from the cache. `attempt` is then 1 by default and says
    /// nothing about attempt 1: its times are not attempt 1's.
    pub attempt_given: bool,
    pub created_at_ms: i64,
    /// When its newest attempt started, and its last change: for a
    /// finished run, when it ended (NEX-162). `None`: the host did not say.
    pub started_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
}

/// How one attempt of a run ended, as the host says it (NEX-335).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunAttempt {
    /// `queued`, `in_progress`, `completed`, … verbatim.
    pub status: String,
    pub conclusion: Option<String>,
}

impl RunAttempt {
    /// It failed, by the rule of `ci_of`.
    pub fn failed(&self) -> bool {
        matches!(
            self.conclusion.as_deref(),
            Some("failure" | "timed_out" | "startup_failure")
        )
    }
}

/// The attempt before a stored re-run's attempt, read once (NEX-335): the
/// runs list gives only a run's newest attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EarlierAttempt {
    pub run_id: u64,
    /// The stored attempt: the one read is `attempt - 1`.
    pub attempt: u32,
    /// The earlier attempt failed. `false` also when GitHub no longer
    /// has it: then nothing says that it failed.
    pub failed: bool,
}

/// How many jobs the stored attempt of a cancelled run ran (NEX-335).
/// GitHub's rollup counts jobs: a run cancelled before any job started
/// (a newer push cancelled a helper workflow) does not count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptJobs {
    pub run_id: u64,
    pub attempt: u32,
    pub jobs: u64,
}

/// How each stored run stands, by its ID.
pub type RunStates = HashMap<u64, RunState>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunState {
    pub status: String,
    pub conclusion: Option<String>,
    pub attempt: u32,
    /// A merge queue's.
    pub queue: bool,
}

impl RunState {
    fn of(r: &WorkflowRun) -> Self {
        Self {
            status: r.status.clone(),
            conclusion: r.conclusion.clone(),
            attempt: r.attempt,
            queue: r.event == "merge_group",
        }
    }

    /// It failed, was cancelled or goes on: both lists are then read whole
    /// every `RERUN_EVERY` (`LandedWork::runs_unsettled`, in SQL).
    fn unsettled(&self) -> bool {
        self.status != "completed"
            || !matches!(
                self.conclusion.as_deref(),
                Some("success" | "neutral" | "skipped")
            )
    }
}

/// What a landed sync read about stored runs (NEX-335), beyond the runs
/// list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunFacts {
    pub earlier: Vec<EarlierAttempt>,
    pub jobs: Vec<AttemptJobs>,
    /// Cancelled runs (ID, attempt) GitHub no longer has: asked once.
    pub jobs_gone: Vec<(u64, u32)>,
    /// Which runs list answered: with pages, or that it did not change
    /// (304). A list that did not change is the list as of this read.
    pub push_answered: bool,
    pub queue_answered: bool,
}

/// One page of the runs list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunsPage {
    NotModified,
    Page {
        runs: Vec<WorkflowRun>,
        /// Fewer runs than a full page: this was the last one.
        last: bool,
        etag: Option<String>,
    },
}

/// The CI state of one landed commit, over its `push` and `merge_group`
/// workflows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ci {
    Pass,
    Fail,
    /// The newest run of a workflow is `in_progress` (#870): its checks
    /// run now, as `ci:running` says on the `:ci` board.
    Running,
    /// No newest run is in progress, and one is `queued`, `waiting` (for
    /// an approval), `requested` or `pending` (#870).
    Waiting,
    /// Not finished, and gic does not know whether it runs or waits
    /// (#870): a run status gic does not know, or GitHub's rollup says
    /// pending where no stored run says why. Never `Running` or
    /// `Waiting` on a guess.
    Pending,
    Cancelled,
    /// The runs list reaches back to the landing and holds no run.
    NoRuns,
    Unknown,
}

impl Ci {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pass => "pass",
            Self::Fail => "fail",
            Self::Running => "running",
            Self::Waiting => "waiting",
            Self::Pending => "pending",
            Self::Cancelled => "cancelled",
            Self::NoRuns => "no runs",
            Self::Unknown => "unknown",
        }
    }

    /// Its CI has not finished: it runs, waits, or one of the two
    /// (`ci:pending`, #870).
    pub fn not_finished(self) -> bool {
        matches!(self, Self::Running | Self::Waiting | Self::Pending)
    }
}

/// A run status that says the run waits to start (#870): GitHub's
/// `queued`, `waiting` (for an approval or a deployment rule),
/// `requested` and `pending`.
const WAITS: &[&str] = &["queued", "waiting", "requested", "pending"];

/// The state of a commit from its runs. Each workflow counts once, by its
/// newest run; `complete`: the runs list reaches back to the landing.
pub fn ci_of<R: Ran>(runs: &[&R], complete: bool) -> Ci {
    let newest = newest_of(runs.iter().copied());
    if newest.is_empty() {
        return if complete { Ci::NoRuns } else { Ci::Unknown };
    }
    let ended = |r: &&R, words: &[&str]| r.conclusion().is_some_and(|c| words.contains(&c));
    if (newest.iter()).any(|r| ended(r, &["failure", "timed_out", "startup_failure"])) {
        Ci::Fail
    } else if newest.iter().any(|r| r.status() == "in_progress") {
        Ci::Running
    } else if newest.iter().any(|r| r.status() != "completed") {
        // Waiting only when every run that has not finished says that it
        // waits: a status gic does not know can be a run that runs.
        let waits = |r: &&R| r.status() == "completed" || WAITS.contains(&r.status());
        if newest.iter().all(waits) {
            Ci::Waiting
        } else {
            Ci::Pending
        }
    } else if newest.iter().any(|r| ended(r, &["cancelled"])) {
        Ci::Cancelled
    } else if (newest.iter()).all(|r| ended(r, &["success", "neutral", "skipped"])) {
        Ci::Pass
    } else {
        Ci::Unknown
    }
}

/// Whether a commit's CI failed, by the rows' rule (`ci_of`, `ci_with`), from
/// the runs that count and its rollup. `others`: whether checks beyond its
/// runs failed, read only for a failed rollup.
pub fn failed<R: Ran, E>(
    runs: &[&R],
    rollup: Rollup,
    checks: impl FnOnce(bool) -> std::result::Result<Checks, E>,
) -> std::result::Result<bool, E> {
    let cancelled = newest_of(runs.iter().copied())
        .iter()
        .any(|r| r.conclusion() == Some("cancelled"));
    let checks = match rollup {
        Rollup::Failure => checks(!runs.is_empty())?,
        _ => Checks::NotKnown,
    };
    Ok(ci_with(ci_of(runs, false), cancelled, rollup, checks) == Ci::Fail)
}

/// GitHub's rollup of all checks on a commit, as stored (NEX-333): check
/// runs of every app and commit statuses. `statusCheckRollup { state }`
/// asked alone counts the newest run of each check, as the merge box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Rollup {
    #[default]
    NotRead,
    /// Read: the commit has no check and no status.
    NoChecks,
    Success,
    /// `PENDING` or `EXPECTED`.
    Pending,
    /// `FAILURE` or `ERROR`. A cancelled check run counts as a failure
    /// here, but it is no failure of the commit (founder, 2026-11-30
    /// (#900)): `ci_with` asks the stored checks.
    Failure,
    /// A state gic does not know.
    Other,
}

impl Rollup {
    /// From the stored read: `read` is false when never read; `state`
    /// `None` is a read with no checks.
    pub fn of(read: bool, state: Option<&str>) -> Self {
        match (read, state) {
            (false, _) => Self::NotRead,
            (true, None) => Self::NoChecks,
            (true, Some("SUCCESS")) => Self::Success,
            (true, Some("PENDING" | "EXPECTED")) => Self::Pending,
            (true, Some("FAILURE" | "ERROR")) => Self::Failure,
            (true, Some(_)) => Self::Other,
        }
    }

    /// The commit has a check or a status of its own.
    pub fn has_checks(self) -> bool {
        !matches!(self, Self::NotRead | Self::NoChecks)
    }
}

/// One commit's rollup state, as the host gave it (NEX-333). `state`
/// `None`: the commit has no check and no status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupRead {
    pub oid: String,
    pub state: Option<String>,
    /// `false`: the host answered that it has no such commit (NEX-356);
    /// `state` is then `None` and says nothing.
    pub found: bool,
}

impl RollupRead {
    /// The host's rollup of a commit it found.
    pub fn found(oid: String, state: Option<String>) -> Self {
        Self {
            oid,
            state,
            found: true,
        }
    }

    /// The host has no such commit (NEX-356).
    pub fn missing(oid: String) -> Self {
        Self {
            oid,
            state: None,
            found: false,
        }
    }
}

/// What the host's counts say of a failed rollup whose checks are not read
/// by name (rule 120).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counted {
    /// A check failed, and none was cancelled.
    Failed,
    /// Checks were cancelled, and none failed.
    Cancelled,
    /// Both, or neither. The host counts an older run of a check too, so
    /// only the names tell which one is the newest.
    Unclear,
}

impl Counted {
    /// `failed` counts what `failing_checks` takes as failed.
    pub fn of(failed: u64, cancelled: u64) -> Self {
        match (failed > 0, cancelled > 0) {
            (true, false) => Self::Failed,
            (false, true) => Self::Cancelled,
            _ => Self::Unclear,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Unclear => "unclear",
        }
    }

    /// From the stored word.
    pub fn from_stored(word: Option<&str>) -> Option<Self> {
        [Self::Failed, Self::Cancelled, Self::Unclear]
            .into_iter()
            .find(|c| Some(c.as_str()) == word)
    }
}

/// One context of a commit's rollup: a check run or a commit status
/// (NEX-333), verbatim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RollupContext {
    Run {
        id: u64,
        name: String,
        conclusion: Option<String>,
        /// The app that made it, such as "CodSpeed" or "GitHub Actions".
        app: Option<String>,
        /// The app's database ID: the app's key across commits, as a
        /// rename keeps it (NEX-396). `None`: GitHub gave none.
        app_id: Option<u64>,
        /// Its Actions workflow and the event that started it; `None`
        /// for another app.
        workflow: Option<String>,
        event: Option<String>,
    },
    Status {
        context: String,
        state: String,
    },
}

/// The contexts of each commit's rollup, by commit (NEX-333).
pub type CommitContexts = Vec<(String, Vec<RollupContext>)>;

/// Commits with what the host counts of their checks (rule 120).
pub type CommitCounts = Vec<(String, Counted)>;

/// Checks of one app, workflow or status that failed on a landing,
/// beyond its push and merge-queue workflows (NEX-333); or one of those
/// workflows where no run of the landing is stored (NEX-356).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct FailedCheck {
    /// A status's context ("buildkite/bun"), an app's name ("CodSpeed"),
    /// or an Actions workflow of another event. Host text.
    pub name: String,
    pub failed: u32,
}

/// Checks of one app, workflow or status that failed or were cancelled
/// on a landing, as stored in its rollup's lists (#900). A cancelled check
/// is no failure (founder, 2026-11-30 (#900)): a newer run often
/// supersedes it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RollupCheck {
    /// As `FailedCheck::name`. Host text.
    pub name: String,
    /// Its checks whose newest run failed. Stored before #900, this
    /// counts its cancelled checks too: `cancelled` is then `None`.
    pub failed: u32,
    /// Its checks whose newest run was cancelled. `None`: stored before
    /// #900, so how many of `failed` were cancelled is not known. A
    /// sync reads such a list again once (`checks_due`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancelled: Option<u32>,
    /// Its checks whose newest run failed, by name; a status's is its
    /// context (#905). A later rollup clears its red only where each of
    /// them ran and passed. `None`: stored before #905. Host text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checks: Option<Vec<String>>,
}

impl RollupCheck {
    /// Read since #900: it tells a cancelled check from a failed one.
    pub fn known(&self) -> bool {
        self.cancelled.is_some()
    }
}

/// The checks of one commit, as read from its rollup's contexts
/// (NEX-333, #905).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollupChecks {
    pub oid: String,
    /// Checks the runs do not name that failed or were cancelled.
    pub failed: Vec<RollupCheck>,
    /// Its push and merge-queue workflows that failed or were cancelled,
    /// by workflow (NEX-356). They name a failure the runs list does not
    /// reach.
    pub push: Vec<RollupCheck>,
    /// The checks outside the push runs that passed (#905), by the names
    /// `failed` uses.
    pub passed: Vec<PassedCheck>,
}

/// One app, workflow or status outside the push runs that passed on a
/// landing (#905), as stored in its rollup's `rollup_passed`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PassedCheck {
    /// As `RollupCheck::name`. Host text.
    pub name: String,
    /// Its checks whose newest run passed, by name; a status's is its
    /// context. A check that was skipped is not here: it did not run.
    /// Host text.
    pub checks: Vec<String>,
}

/// One check outside the push runs that failed on a landing, and what a
/// later rollup must name as passed to clear it (#905).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedGroup {
    /// As `RollupCheck::name`. Host text.
    pub name: String,
    /// Its checks that failed. `None`: not known, so no later rollup
    /// clears it: a list stored before #905, or a push or merge-queue
    /// workflow, whose later runs `passing_checks` leaves out.
    pub checks: Option<Vec<String>>,
}

impl FailedGroup {
    /// The checks known to have failed in a failing rollup's lists (#900):
    /// `others` (`rollup_failed`), then `push` (`rollup_failed_push`).
    pub fn of(others: &[RollupCheck], push: &[RollupCheck]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for (c, push) in (others.iter().map(|c| (c, false))).chain(push.iter().map(|c| (c, true))) {
            if c.failed == 0 {
                continue;
            }
            let checks = if push { None } else { c.checks.clone() };
            match out.iter_mut().find(|g| g.name == c.name) {
                Some(g) => g.checks = None,
                None => out.push(Self {
                    name: c.name.clone(),
                    checks,
                }),
            }
        }
        out
    }

    /// A rollup's passed checks clear this red (#905): its group passed
    /// there, and each of its checks that failed ran there and passed. A
    /// group of several checks can pass with the failed one skipped or
    /// gone; a workflow of the same name can run on another event.
    pub fn passed_in(&self, passed: &[PassedCheck]) -> bool {
        let Some(failed) = self.checks.as_deref().filter(|f| !f.is_empty()) else {
            return false;
        };
        passed
            .iter()
            .any(|p| p.name == self.name && failed.iter().all(|f| p.checks.contains(f)))
    }
}

impl RollupChecks {
    /// The checks of `oid`, from its rollup's contexts.
    pub fn of(oid: String, contexts: &[RollupContext]) -> Self {
        Self {
            oid,
            failed: failing_checks(contexts),
            push: failing_push_checks(contexts),
            passed: passing_checks(contexts),
        }
    }
}

/// The checks outside the push runs that passed on a commit (#905),
/// named as `failing_checks` names them: by app, workflow or status
/// context. Runs of push and merge-queue workflows are left out, as
/// `failing_checks` leaves them out: a workflow of one name can run on
/// two events, and its push run passing says nothing of the other. A
/// check passed when the newest run of each of its checks ended in
/// success or neutral, or was skipped, and one ran: success or neutral.
/// A status passed with `SUCCESS`. One that runs, waits, failed or was
/// cancelled did not pass, and neither did its group.
pub fn passing_checks(contexts: &[RollupContext]) -> Vec<PassedCheck> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Ended {
        Passed,
        Skipped,
        Not,
    }
    let mut newest: HashMap<(&str, &str), (u64, Ended)> = HashMap::new();
    // (all passed or skipped, the checks that passed) by group.
    let mut groups: BTreeMap<&str, (bool, BTreeSet<&str>)> = BTreeMap::new();
    for c in contexts {
        match c {
            RollupContext::Run {
                id,
                name,
                conclusion,
                app,
                workflow,
                event,
                ..
            } => {
                if matches!(event.as_deref(), Some("push" | "merge_group")) {
                    continue;
                }
                let group = workflow.as_deref().or(app.as_deref()).unwrap_or(name);
                let ended = match conclusion.as_deref() {
                    Some("SUCCESS" | "NEUTRAL") => Ended::Passed,
                    Some("SKIPPED") => Ended::Skipped,
                    _ => Ended::Not,
                };
                let e = newest.entry((group, name.as_str())).or_insert((*id, ended));
                if *id >= e.0 {
                    *e = (*id, ended);
                }
            }
            RollupContext::Status { context, state } => {
                let g = groups.entry(context).or_insert((true, BTreeSet::new()));
                match state.as_str() {
                    "SUCCESS" => {
                        g.1.insert(context);
                    }
                    _ => g.0 = false,
                }
            }
        }
    }
    for ((group, name), (_, ended)) in newest {
        let g = groups.entry(group).or_insert((true, BTreeSet::new()));
        match ended {
            Ended::Passed => {
                g.1.insert(name);
            }
            Ended::Skipped => {}
            Ended::Not => g.0 = false,
        }
    }
    groups
        .into_iter()
        .filter(|(_, (all, ran))| *all && !ran.is_empty())
        .map(|(name, (_, ran))| PassedCheck {
            name: name.to_owned(),
            checks: ran.into_iter().map(str::to_owned).collect(),
        })
        .collect()
}

/// The checks that make a rollup fail and that the runs list does not
/// name (NEX-333): runs of other apps, Actions runs of events other than
/// `push` and `merge_group`, and commit statuses. The contexts hold every
/// attempt: only the newest run of each check counts, as in the rollup's
/// state, so a re-run supersedes a cancelled run. A cancelled run fails
/// the rollup; it is counted apart, as no failure (founder, 2026-11-30
/// (#900)).
pub fn failing_checks(contexts: &[RollupContext]) -> Vec<RollupCheck> {
    failing(contexts, false)
}

/// The push and merge-queue workflows that make a rollup fail, by
/// workflow, counted as `failing_checks` counts (NEX-356). The runs list
/// names them only for the commits it reaches.
pub fn failing_push_checks(contexts: &[RollupContext]) -> Vec<RollupCheck> {
    failing(contexts, true)
}

/// How the newest run of one check ended, for `failing`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ended {
    Failed,
    Cancelled,
    Other,
}

/// The failing and cancelled checks of push and merge-queue workflows
/// (`push`), or of all others.
fn failing(contexts: &[RollupContext], push: bool) -> Vec<RollupCheck> {
    let mut newest: HashMap<(&str, &str), (u64, Ended)> = HashMap::new();
    let mut statuses: BTreeMap<&str, bool> = BTreeMap::new();
    for c in contexts {
        match c {
            RollupContext::Run {
                id,
                name,
                conclusion,
                app,
                workflow,
                event,
                ..
            } => {
                if matches!(event.as_deref(), Some("push" | "merge_group")) != push {
                    continue;
                }
                let group = workflow.as_deref().or(app.as_deref()).unwrap_or(name);
                let ended = match conclusion.as_deref() {
                    Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE" | "ACTION_REQUIRED") => {
                        Ended::Failed
                    }
                    Some("CANCELLED") => Ended::Cancelled,
                    _ => Ended::Other,
                };
                let e = newest.entry((group, name.as_str())).or_insert((*id, ended));
                if *id >= e.0 {
                    *e = (*id, ended);
                }
            }
            RollupContext::Status { .. } if push => {}
            RollupContext::Status { context, state } => {
                statuses.insert(context, matches!(state.as_str(), "FAILURE" | "ERROR"));
            }
        }
    }
    // (failed, cancelled, the checks that failed) by group.
    let mut groups: BTreeMap<&str, (u32, u32, BTreeSet<&str>)> = BTreeMap::new();
    for ((group, name), (_, ended)) in newest {
        match ended {
            Ended::Failed => {
                let g = groups.entry(group).or_default();
                g.0 += 1;
                g.2.insert(name);
            }
            Ended::Cancelled => groups.entry(group).or_default().1 += 1,
            Ended::Other => {}
        }
    }
    for (context, failed) in statuses {
        if failed {
            let g = groups.entry(context).or_default();
            g.0 += 1;
            g.2.insert(context);
        }
    }
    groups
        .into_iter()
        .map(|(name, (failed, cancelled, checks))| RollupCheck {
            name: name.to_owned(),
            failed,
            cancelled: Some(cancelled),
            checks: Some(checks.into_iter().map(str::to_owned).collect()),
        })
        .collect()
}

/// What a landing's stored check lists say about a failing rollup
/// (#900): whether a check failed, or only checks were cancelled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checks {
    /// Not read, or stored before #900, when a cancelled check counted
    /// as failed: whether a check failed is not known.
    NotKnown,
    Read {
        /// A check's newest run failed.
        failed: bool,
        /// A check's newest run was cancelled.
        cancelled: bool,
    },
    /// Not read by name; the host counts a failed check and no cancelled
    /// one (rule 120).
    CountedFailed,
}

impl Checks {
    /// From the stored lists: `others` (`rollup_failed`), and `push`
    /// (`rollup_failed_push`), which counts only when no run of the
    /// commit is stored (`runs_stored`), as `shown_checks` shows it.
    /// `None`: a list not read; the host's counts then decide, if they can.
    pub fn of(
        others: Option<&[RollupCheck]>,
        push: Option<&[RollupCheck]>,
        runs_stored: bool,
        counted: Option<Counted>,
    ) -> Self {
        let lists = match (others, push, runs_stored) {
            (Some(o), _, true) => [o, &[][..]],
            (Some(o), Some(p), false) => [o, p],
            _ => {
                return match counted {
                    Some(Counted::Failed) => Self::CountedFailed,
                    Some(Counted::Cancelled) => Self::Read {
                        failed: false,
                        cancelled: true,
                    },
                    Some(Counted::Unclear) | None => Self::NotKnown,
                };
            }
        };
        let all = || lists.iter().flat_map(|l| l.iter());
        // A failure read since #900 is a failure, whatever else is stored.
        let failed = all().any(|c| c.known() && c.failed > 0);
        if !failed && all().any(|c| !c.known()) {
            return Self::NotKnown;
        }
        Self::Read {
            failed,
            cancelled: all().any(|c| c.cancelled.unwrap_or(0) > 0),
        }
    }
}

/// A landing's CI over all its checks (NEX-333, founder 2026-11-10):
/// `actions` is `ci_of` over its push and merge-queue runs, which keep
/// retries, run links and the red line. GitHub's rollup decides whether
/// it passed. `cancelled`: the newest run of an Actions workflow on it was
/// cancelled; `checks`: what its stored check lists say (`Checks::of`).
///
/// A cancelled check, of any workflow or app, is no failure (founder,
/// 2026-11-30 (#900), extending NEX-335 to the whole rollup): a newer run
/// often supersedes it. GitHub's rollup counts it as `FAILURE`, so a
/// failing rollup fails the landing only when a failure explains it: a
/// failed Actions run, or a failed check in the stored lists. Cancelled
/// checks alone leave it `Cancelled`, or as the runs say while they run.
/// Lists not read, or stored before #900, cannot tell; GitHub's counts then
/// say which it is (rule 120), or it is `Unknown`, as when nothing stored
/// explains the failure. A pass needs a rollup read; not
/// read yet, it is unknown. The window's count asks it too (`failed`);
/// `failed_ci` in the cache is the same rule in SQL, for a feed read
/// without the window's facts.
pub fn ci_with(actions: Ci, cancelled: bool, rollup: Rollup, checks: Checks) -> Ci {
    match rollup {
        Rollup::Failure => match checks {
            _ if actions == Ci::Fail => Ci::Fail,
            Checks::Read { failed: true, .. } => Ci::Fail,
            // The check that failed can be one that runs again now.
            Checks::CountedFailed => match actions {
                Ci::Running | Ci::Waiting | Ci::Pending => Ci::Unknown,
                _ => Ci::Fail,
            },
            Checks::NotKnown => Ci::Unknown,
            Checks::Read { cancelled: c, .. } if c || cancelled => match actions {
                Ci::Running | Ci::Waiting | Ci::Pending => actions,
                _ => Ci::Cancelled,
            },
            Checks::Read { .. } => Ci::Unknown,
        },
        _ if actions == Ci::Fail => Ci::Fail,
        // A run in progress says CI runs (#870). Runs that wait do not
        // say that the rollup waits (#876): it also holds other apps'
        // checks and commit statuses, and gic stores no run status for
        // those. One of them can run. Elsewhere the rollup says only that
        // CI has not finished.
        Rollup::Pending => match actions {
            Ci::Running => Ci::Running,
            _ => Ci::Pending,
        },
        Rollup::Success => match actions {
            Ci::Running | Ci::Waiting | Ci::Pending | Ci::Cancelled => actions,
            _ => Ci::Pass,
        },
        Rollup::NoChecks => actions,
        Rollup::NotRead => match actions {
            Ci::Pass => Ci::Unknown,
            ci => ci,
        },
        Rollup::Other => Ci::Unknown,
    }
}

/// A commit inside a push or rebase merge takes its tip's CI (NEX-335):
/// GitHub runs push workflows, and other CI apps, only on a push's tip.
/// So when it has no run and no check of its own, and the tip has one.
/// `landed_rows`, `landing_runs` and `window_counts` decide by it;
/// `failed_ci` in the cache is the same rule in SQL.
pub fn takes_tip(own_runs: bool, own: Rollup, tip_runs: bool, tip: Rollup) -> bool {
    !own_runs && !own.has_checks() && (tip_runs || tip.has_checks())
}

/// The failed checks a landing shows (NEX-333, NEX-356): those the runs
/// never name, and, when no run of it is stored, its push and
/// merge-queue workflows that failed. `others` decides the CI
/// (`ci_with`); the push workflows only name what the runs list did not
/// reach, as the runs would.
///
/// Only checks known to have failed show (#900): a cancelled check is no
/// failure (founder, 2026-11-30 (#900)), and a list stored before #900
/// does not tell the two apart.
pub fn shown_checks(
    others: Vec<RollupCheck>,
    push: Vec<RollupCheck>,
    runs_stored: bool,
) -> Vec<FailedCheck> {
    let push = if runs_stored { Vec::new() } else { push };
    let mut all: Vec<FailedCheck> = Vec::new();
    for c in others.into_iter().chain(push) {
        if !c.known() || c.failed == 0 {
            continue;
        }
        match all.iter_mut().find(|a| a.name == c.name) {
            Some(a) => a.failed += c.failed,
            None => all.push(FailedCheck {
                name: c.name,
                failed: c.failed,
            }),
        }
    }
    all
}

/// The checks of a landing whose newest run was cancelled, by name, from
/// its stored lists as `shown_checks` reads them (#900). Each name once.
pub fn cancelled_checks(
    others: &[RollupCheck],
    push: &[RollupCheck],
    runs_stored: bool,
) -> Vec<String> {
    let push = if runs_stored { &[][..] } else { push };
    let mut names: Vec<String> = (others.iter().chain(push))
        .filter(|c| c.cancelled.unwrap_or(0) > 0)
        .map(|c| c.name.clone())
        .collect();
    names.sort();
    names.dedup();
    names
}

/// One commit an event put on the default branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    pub oid: String,
    pub event_key: String,
    pub landed_at_ms: i64,
    /// Its place in the event's chain: 0 is the event's `after`.
    pub position: u32,
}

/// What `landings` found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Mapped {
    pub landings: Vec<Landing>,
    /// Events whose commits are all mapped.
    pub done: Vec<String>,
    /// Events whose chain ran past the history read: read more.
    pub cut: Vec<String>,
    /// Events whose `after` is not on the branch (a later force push
    /// removed it) or that carry no commit.
    pub gone: Vec<String>,
}

/// What each commit of `chain` reverts, as its message says (#662). One
/// the host did not answer for is left out: its row stays not read, and
/// a later sync asks again.
fn reverts_in(chain: &[MainCommit]) -> impl Iterator<Item = (String, RevertRead)> {
    (chain.iter())
        .filter(|c| c.reverts != RevertRead::NotRead)
        .map(|c| (c.oid.clone(), c.reverts.clone()))
}

/// The first-parent chain from `tip`, within `history`. Each commit comes
/// once: git makes no commit that is its own ancestor, but a broken host
/// or proxy can send one.
pub fn first_parents(tip: &str, history: &[MainCommit]) -> Vec<MainCommit> {
    let mut by: HashMap<&str, &MainCommit> = history.iter().map(|c| (c.oid.as_str(), c)).collect();
    let mut chain = Vec::new();
    let mut at = Some(tip);
    while let Some(oid) = at {
        let Some(c) = by.remove(oid) else { break };
        chain.push(c.clone());
        at = c.parent.as_deref();
    }
    chain
}

/// Assign the commits of `chain` (first parents from the tip) to the
/// events that landed them. `events` are default-branch events, newest
/// first. A force push lands only its `after`: which of its commits were
/// new is not known. `chain_complete`: the chain reaches the branch's
/// root, so a chain that ends is not cut.
pub fn landings(chain: &[MainCommit], events: &[EventRecord], chain_complete: bool) -> Mapped {
    let index: HashMap<&str, usize> = chain
        .iter()
        .enumerate()
        .map(|(i, c)| (c.oid.as_str(), i))
        .collect();
    let mut taken: HashSet<usize> = HashSet::new();
    // The oldest event that put each commit there (NEX-175): a walk whose
    // `before` is off the first-parent chain (a merge pushed with the old
    // tip as its second parent) stops at an older landing instead of
    // taking its commits. A branch creation (no `before`) still lands its
    // chain.
    let mut landed_by: HashMap<&str, usize> = HashMap::new();
    for (k, e) in events.iter().enumerate() {
        if let Some(a) = e.after_oid.as_deref().filter(|a| !is_zero(a)) {
            landed_by.insert(a, k);
        }
    }
    let mut out = Mapped::default();
    for (k, e) in events.iter().enumerate() {
        let after = e.after_oid.as_deref().filter(|a| !is_zero(a));
        let Some(&start) = after.and_then(|a| index.get(a)) else {
            if after.is_none() || chain_complete {
                out.gone.push(e.key.clone());
            } else {
                out.cut.push(e.key.clone());
            }
            continue;
        };
        let before = e.before_oid.as_deref().filter(|b| !is_zero(b));
        let mut i = start;
        let mut position = 0;
        let finished = loop {
            if i >= chain.len() {
                break chain_complete;
            }
            if Some(chain[i].oid.as_str()) == before
                || taken.contains(&i)
                || (before.is_some()
                    && position > 0
                    && landed_by.get(chain[i].oid.as_str()).is_some_and(|o| *o > k))
            {
                break true;
            }
            taken.insert(i);
            out.landings.push(Landing {
                oid: chain[i].oid.clone(),
                event_key: e.key.clone(),
                landed_at_ms: e.occurred_at_ms,
                position,
            });
            position += 1;
            if e.kind == "force_push" {
                break true;
            }
            i += 1;
        };
        if finished {
            out.done.push(e.key.clone());
        } else {
            out.cut.push(e.key.clone());
        }
    }
    out
}

/// Rows `:landed` reads at first. The CLI keeps this snapshot budget.
pub const FEED_LIMIT: usize = 500;

/// Rows held after explicit older reads, at most.
pub const MAX_FEED_LIMIT: usize = 2_000;

/// The default window of `:landed`.
pub const DEFAULT_SINCE: Duration = Duration::from_secs(24 * 3600);

/// What `:landed` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Filter {
    pub repo: Option<String>,
    /// At most `REACH`; or since I last looked (NEX-380): by when each
    /// landing was mapped, within `REACH`.
    pub since: crate::events::Since,
    /// Requested row budget, bounded by `MAX_FEED_LIMIT` at the cache.
    pub limit: usize,
}

/// What `L` opens: every repo of my world, the default window.
impl Default for Filter {
    fn default() -> Self {
        Self {
            repo: None,
            since: crate::events::Since::Ago(DEFAULT_SINCE),
            limit: FEED_LIMIT,
        }
    }
}

impl Filter {
    /// From the grammar's arguments.
    pub fn from_args(a: &crate::grammar::LandedArgs) -> Result<Self, String> {
        use crate::events::Since;
        let since = match &a.since {
            None => Since::Ago(DEFAULT_SINCE),
            Some(s) => match Since::parse(s)? {
                Since::Ago(d) if d > REACH => {
                    return Err(format!(
                        "`{s}` is too far back; :landed reaches {} days",
                        REACH.as_secs() / 86_400
                    ));
                }
                since => since,
            },
        };
        Ok(Self {
            repo: a.repo.clone(),
            since,
            limit: FEED_LIMIT,
        })
    }

    /// More stored commits, then a wider window within `REACH`. "Since
    /// I last looked" only reads more of its rows, as in activity.
    pub fn older(&self, total: u64) -> Option<Self> {
        use crate::events::Since;
        let since = match self.since {
            Since::Ago(d) => Some(d),
            Since::LastLooked => None,
        };
        let (since, limit) =
            crate::events::older_window(since, self.limit, total, MAX_FEED_LIMIT, REACH)?;
        Some(Self {
            since: since.map_or(Since::LastLooked, Since::Ago),
            limit,
            ..self.clone()
        })
    }
}

/// One landed commit, as `:landed` shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedRow {
    pub repo: String,
    pub oid: String,
    pub headline: String,
    pub author_login: Option<String>,
    /// The landing event: its time, kind and who did it.
    pub landed_at_ms: i64,
    pub kind: String,
    pub actor_login: Option<String>,
    /// Its place in its landing: 0 is the tip the event put there.
    pub position: u32,
    pub pr: PrLink,
    pub ci: Ci,
    /// The workflows whose newest run failed, by name.
    pub failed: Vec<String>,
    /// The first release that holds it, by ancestry (NEX-65): also after
    /// a revert. `placement` says whether the change is in it.
    pub release: Release,
    /// Whether its change is still in (#662).
    pub revert: RevertState,
    /// Its number on the stored first-parent chain (NEX-65); `None`: not
    /// on it. Release heads go between rows by it (NEX-313).
    pub seq: Option<i64>,
    /// The default branch no longer holds it (#902): a later force push
    /// dropped it (the cache's `REWRITES_SQL`). Its CI and release are of
    /// a commit the branch lost: where its change stands is not known.
    pub rewritten: bool,
    /// How long after it landed its first release was published: only a
    /// GitHub Release has a publish time (NEX-313). `None` for a tag, an
    /// unreleased or unknown commit, one reverted before its release, or
    /// one that may be (#662), and a release published before it landed
    /// (cut on another line).
    pub released_after_ms: Option<i64>,
    /// Where it stands among the stable releases only (#904), when the
    /// repo's list holds a prerelease. `None`: it holds none, so
    /// `release`, `revert` and `released_after_ms` are the stable ones.
    pub stable: Option<Box<Stable>>,
    /// When gic fetched its landing's event, on gic's clock: the tip's is
    /// compared with the last good read of releases (NEX-313).
    pub fetched_at_ms: i64,
    /// Its red workflows and what changed since each was green (NEX-68).
    pub red: Vec<RedWorkflow>,
    /// The landed commit it reverts, and the one that reverts it (NEX-69).
    /// A commit that reverts several (#831) names the newest of them on
    /// the branch here, and the others in `reverts_also`.
    pub reverts: RevertLink,
    /// The other commits on the branch it reverts, newest first, with
    /// their PRs as stored (#831). Empty unless `reverts` names a commit.
    pub reverts_also: Vec<(String, PrLink)>,
    pub reverted_by: RevertLink,
    /// When the first commit that reverts it landed, the host's time.
    /// `None`: none does, its time is not stored, or one was reverted too.
    pub reverted_at_ms: Option<i64>,
    /// How long its repo keeps CI history (NEX-75).
    pub retention: crate::ci::Retention,
    /// Its PR's title and author: from the landed sync, or from the PR
    /// when the cache holds it (NEX-162). `None`: no PR, or not read.
    pub pr_facts: Option<PrFacts>,
    /// Its merged PR's size, as the landed sync read it, or as
    /// the cache holds it for the PR's head (NEX-160).
    pub size: Option<crate::cache::Size>,
    /// The tip of the push it came inside, when its CI is the tip's
    /// (NEX-335): GitHub runs push workflows only on a push's newest
    /// commit, so a commit inside it has no run of its own. `ci` and
    /// `failed` are then the tip's.
    pub ci_on: Option<String>,
    /// The workflows whose newest run was cancelled, by name, when `ci`
    /// is `Cancelled` (NEX-335): why it did not pass.
    pub cancelled: Vec<String>,
    /// Workflows whose newest run passed after gic saw an earlier attempt
    /// of the same run fail: "passed on retry" (NEX-162). The only
    /// evidence is that failed attempt; gic never says "flaky".
    pub passed_on_retry: Vec<String>,
    /// A workflow's newest run passed at an attempt above 1, and gic has
    /// not read how the attempt before it ended (#870): whether it passed
    /// on retry is not known yet. `ci:retried` is then on neither side.
    pub retry_not_known: bool,
    /// The checks its CI names (NEX-316), as `ci` counts them: each
    /// workflow with a run on it, and each other check that failed. A
    /// check outside Actions is named only where it failed: gic reads
    /// those names only then.
    pub checks: Vec<String>,
    /// How long its CI took and waited to start (NEX-162).
    pub timing: CiTiming,
    /// Checks that failed beyond its push and merge-queue workflows, by
    /// app, workflow or status (NEX-333): other CI apps, commit statuses.
    /// Empty also while not read; `ci` then says failing without them.
    pub failed_checks: Vec<FailedCheck>,
    /// Its repo's ID: marks of "since you looked" are per repo (NEX-380).
    pub repo_db_id: u64,
    /// When gic mapped it (NEX-380): the store's mapping order, which
    /// only grows. A commit mapped again keeps its number.
    pub mapped_seq: i64,
    /// Mapped after my last look at its repo (NEX-380): by mapping, not
    /// by when it landed, so a landing mapped late still counts as new.
    pub new: bool,
    /// The issues its PR closes, as GitHub links them (NEX-422), each as
    /// `owner/name` and number: from the closing PRs the issue tabs read
    /// and the PR's stored closing links. Empty also when none is
    /// stored: not "it closes none".
    pub closes: Vec<(String, u64)>,
    /// I follow its PR (NEX-438), by `followed::Refs`: `is:followed`.
    /// `None`: not known. The cache leaves it `None`; who has both the
    /// feed and what is followed marks it (`Feed::mark_followed`).
    pub followed: Option<bool>,
}

/// What the Actions runs of a landed commit say of their time (#663).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Actions {
    /// No run is stored.
    #[default]
    None,
    /// Each workflow's first attempt ended, none failed or was cancelled
    /// (also before a job started), and one passed: a time for the medians.
    Green,
    Failed,
    /// A run was cancelled, before a job started or after: its CI did not
    /// run whole, whatever else ended. No time.
    Cancelled,
    /// Every run was skipped: nothing ran.
    Skipped,
    /// A workflow was run again: its end can be days after the merge.
    ReRun,
    Running,
    /// Only the merge queue ran it, before the merge.
    Queue,
    /// The runs list does not reach back to its landing (`Covered`).
    NotReached,
    /// The list was not read when its runs had appeared (`Covered`).
    NotSettled,
    /// The host can have deleted some of its runs (`CiTiming::kept`).
    Expired,
    /// The host gave no time, or a conclusion gic does not know.
    NoTime,
}

/// Why a landed commit has no Actions time (#663).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoTime {
    /// In JSON (`Actions::key`).
    pub key: &'static str,
    /// `None`: the CI state beside it says the same.
    pub words: Option<&'static str>,
}

impl NoTime {
    /// As the commit preview and the journeys say it.
    pub fn text(self) -> Option<String> {
        self.words
            .map(|why| format!("Actions time not known: {why}"))
    }
}

/// How long after a landing its runs can still appear in the host's list.
/// Measured 2026-11-25 on 9 public repos (review of #711): 2 to 25 s after
/// the push event, and once 252 s (cli/cli). Twice that, and room for the
/// two clocks: the landing's time is the host's, the read's is gic's.
pub const RUNS_APPEAR_MS: i64 = 10 * 60 * 1000;

/// A repo's stored runs list of one event (`landed_sync`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RunList {
    /// Where it starts. `None`: never read.
    pub start_ms: Option<i64>,
    /// When it last answered, also that it did not change.
    pub read_ms: Option<i64>,
}

impl RunList {
    /// The commit landed above the start. A run is created after the
    /// landing; a commit at the start can have runs below it.
    fn reaches(&self, landed_ms: i64) -> bool {
        self.start_ms.is_some_and(|s| landed_ms > s)
    }

    /// It was read when every run of the commit had appeared. An old copy
    /// is no read, so it says nothing of a later landing. A 304 is one: the
    /// list then is the one stored, with no run newer than it holds.
    fn settled(&self, landed_ms: i64) -> bool {
        self.read_ms
            .is_some_and(|r| r - landed_ms >= RUNS_APPEAR_MS)
    }
}

/// Whether a repo's stored runs hold all of one commit's: the one rule of
/// its CI's "no runs" and its Actions time (#663).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Covered {
    /// The push list reaches back to its landing.
    pub push: bool,
    /// And was read when its runs had appeared.
    pub settled: bool,
    /// The same of the merge queue's list.
    pub queue: bool,
    pub queue_settled: bool,
}

impl Covered {
    pub fn at(landed_ms: i64, push: RunList, queue: RunList) -> Self {
        Self {
            push: push.reaches(landed_ms),
            settled: push.settled(landed_ms),
            queue: queue.reaches(landed_ms),
            queue_settled: queue.settled(landed_ms),
        }
    }

    /// Both lists reach back to it.
    pub fn reached(self) -> bool {
        self.push && self.queue
    }

    /// Both were read when its runs had appeared.
    pub fn read_after(self) -> bool {
        self.settled && self.queue_settled
    }

    /// No stored run then means that none exists, while the host keeps its
    /// CI history (`Retention::may_have_expired`).
    pub fn whole(self) -> bool {
        self.reached() && self.read_after()
    }
}

impl Actions {
    /// Its key in JSON's `ci_took_unknown` and `ci_took[].excluded`.
    pub fn key(self) -> &'static str {
        match self {
            Self::None => "no_runs",
            Self::Green => "green",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::ReRun => "rerun",
            Self::Running => "running",
            Self::Queue => "queue",
            Self::NotReached => "not_reached",
            Self::NotSettled => "not_settled",
            Self::Expired => "expired",
            Self::NoTime => "not_known",
        }
    }

    /// Why there is no time, in words, as of `now_ms`. `None`: there is one.
    pub fn why(self, landed_ms: i64, now_ms: i64) -> Option<&'static str> {
        Some(match self {
            Self::Green | Self::Failed => return None,
            Self::None => "no Actions run",
            Self::Cancelled => "cancelled",
            Self::Skipped => "skipped",
            Self::ReRun => "re-run",
            Self::Running => "running",
            Self::Queue => "ran in the merge queue only",
            Self::NotReached => "not read that far back",
            Self::NotSettled if now_ms - landed_ms < RUNS_APPEAR_MS => "runs may still start",
            Self::NotSettled => "not read since it landed",
            Self::Expired => "runs may be deleted",
            Self::NoTime => "not given by the host",
        })
    }

    /// Whether the commit's own row has a time: with its outcome beside.
    fn timed(self) -> bool {
        matches!(self, Self::Green | Self::Failed)
    }
}

/// How long a landed commit's GitHub Actions push runs took, over the
/// newest run of each workflow (NEX-162). Never "all CI" (#663): other
/// apps' checks and commit statuses are not in it, and a merge queue's
/// runs are from before the merge.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CiTiming {
    /// From the first run's creation, never before the landing, to the
    /// last run's end. `None`: `actions` says why (`timed`).
    pub took_ms: Option<i64>,
    /// The longest a first attempt waited from its creation to its start.
    /// A re-run's start is its new attempt's: it is not counted.
    pub queued_ms: Option<i64>,
    /// When the last run ended, as `took_ms` counts it (NEX-384): the
    /// journey's Actions time. `None` when `took_ms` is.
    pub ended_at_ms: Option<i64>,
    /// When the first run that failed ended, only with
    /// `Actions::Failed`: each run ended at its first attempt.
    pub failed_at_ms: Option<i64>,
    pub actions: Actions,
}

impl CiTiming {
    /// From the runs on one commit that landed at `landed_ms`, and whether
    /// they are all of its runs. `cut`: its runs cancelled before a job
    /// started. They are no result (NEX-335) and have no time, but its CI
    /// did not run whole: such a commit is never green.
    pub fn of<R: Ran>(runs: &[&R], cut: &[&R], landed_ms: i64, covered: Covered) -> Self {
        if !covered.push {
            return Self {
                actions: Actions::NotReached,
                ..Self::default()
            };
        }
        let newest = newest_of(runs.iter().copied().filter(|r| !r.queue()));
        let cut_push = || cut.iter().filter(|r| !r.queue());
        let queued_ms = newest
            .iter()
            .filter(|r| r.attempt() == 1)
            .filter_map(|r| {
                let waited = r.started_at_ms()? - r.created_at_ms();
                (waited >= 0).then_some(waited)
            })
            .max();
        let ended = |words: &[&str]| {
            newest
                .iter()
                .any(|r| r.conclusion().is_some_and(|c| words.contains(&c)))
        };
        const FAILED: [&str; 3] = ["failure", "timed_out", "startup_failure"];
        let known = newest.iter().all(|r| {
            matches!(
                r.conclusion(),
                Some(
                    "success"
                        | "neutral"
                        | "skipped"
                        | "cancelled"
                        | "failure"
                        | "timed_out"
                        | "startup_failure"
                )
            )
        });
        let span = || {
            let start = newest
                .iter()
                .map(|r| r.created_at_ms())
                .min()?
                .max(landed_ms);
            let mut end = i64::MIN;
            for r in &newest {
                end = end.max(r.updated_at_ms()?);
            }
            (end >= start).then_some((start, end))
        };
        let actions = if newest.is_empty() && cut_push().next().is_none() {
            match runs.is_empty() && cut.is_empty() {
                // Its runs can still appear, or it ran in the queue alone.
                _ if !covered.settled => Actions::NotSettled,
                true if !covered.queue => Actions::NotReached,
                true if !covered.queue_settled => Actions::NotSettled,
                true => Actions::None,
                false => Actions::Queue,
            }
        } else if newest.iter().any(|r| r.status() != "completed") {
            Actions::Running
        } else if (newest.iter().copied().chain(cut_push().copied())).any(|r| r.attempt() > 1) {
            Actions::ReRun
        } else if ended(&["cancelled"]) || cut_push().next().is_some() {
            Actions::Cancelled
        } else if !covered.settled {
            // Another of its runs can still appear.
            Actions::NotSettled
        } else if !known || span().is_none() {
            Actions::NoTime
        } else if ended(&FAILED) {
            Actions::Failed
        } else if ended(&["success", "neutral"]) {
            Actions::Green
        } else {
            Actions::Skipped
        };
        let span = span().filter(|_| actions.timed());
        Self {
            took_ms: span.map(|(start, end)| end - start),
            queued_ms,
            ended_at_ms: span.map(|(_, end)| end),
            failed_at_ms: (newest.iter())
                .filter(|r| r.conclusion().is_some_and(|c| FAILED.contains(&c)))
                .filter_map(|r| r.updated_at_ms())
                .min()
                .filter(|_| actions == Actions::Failed),
            actions,
        }
    }

    /// As of `now_ms`, with what the host keeps: the one rule of a commit's
    /// row, its window and its journey (#663). Past the host's own retention
    /// there is no time, also from the runs that are stored: a list read
    /// after some of the commit's runs were deleted holds only the rest, and
    /// nothing stored tells such a read apart. Past an unread one (a day at
    /// the least) a time stands, but "no runs" does not.
    pub fn kept(self, landed_ms: i64, retention: crate::ci::Retention, now_ms: i64) -> Self {
        let gone = retention.may_have_expired(Some(landed_ms), now_ms);
        match self.actions {
            _ if gone && retention.days.is_some() => Self {
                actions: Actions::Expired,
                ..Self::default()
            },
            Actions::None if gone => Self {
                actions: Actions::Expired,
                ..self
            },
            _ => self,
        }
    }
}

/// A stored run, as the rules of a commit's Actions time read it: the rows'
/// `WorkflowRun` and the lean one a feed reads of a whole chain (#704), by
/// one rule.
pub trait Ran {
    fn workflow_id(&self) -> u64;
    /// Newer is greater: creation, run, attempt.
    fn order(&self) -> (i64, u64, u32);
    /// A merge queue's, before the merge.
    fn queue(&self) -> bool;
    fn status(&self) -> &str;
    fn conclusion(&self) -> Option<&str>;
    fn started_at_ms(&self) -> Option<i64>;
    fn updated_at_ms(&self) -> Option<i64>;

    fn created_at_ms(&self) -> i64 {
        self.order().0
    }

    fn attempt(&self) -> u32 {
        self.order().2
    }
}

impl Ran for WorkflowRun {
    fn workflow_id(&self) -> u64 {
        self.workflow_id
    }
    fn order(&self) -> (i64, u64, u32) {
        (self.created_at_ms, self.run_id, self.attempt)
    }
    fn queue(&self) -> bool {
        self.event == "merge_group"
    }
    fn status(&self) -> &str {
        &self.status
    }
    fn conclusion(&self) -> Option<&str> {
        self.conclusion.as_deref()
    }
    fn started_at_ms(&self) -> Option<i64> {
        self.started_at_ms
    }
    fn updated_at_ms(&self) -> Option<i64> {
        self.updated_at_ms
    }
}

/// The newest run of each workflow of one commit, in the order of each
/// workflow's first. A commit has few workflows: no map.
fn newest_of<'a, R: Ran>(runs: impl Iterator<Item = &'a R>) -> Vec<&'a R> {
    let mut newest: Vec<&R> = Vec::new();
    for r in runs {
        match (newest.iter_mut()).find(|n| n.workflow_id() == r.workflow_id()) {
            Some(n) if r.order() > n.order() => *n = r,
            Some(_) => {}
            None => newest.push(r),
        }
    }
    newest
}

/// The newest run of each workflow, by name.
pub fn newest_runs<'a>(runs: &[&'a WorkflowRun]) -> Vec<&'a WorkflowRun> {
    let mut out = newest_of(runs.iter().copied());
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.workflow_id.cmp(&b.workflow_id)));
    out
}

impl WorkflowRun {
    /// How this run stands, by the rule of `ci_of`, so a run's row agrees
    /// with its landing's CI: a conclusion gic does not know (such as
    /// `action_required`) is `Unknown`, never a pass (NEX-290).
    pub fn outcome(&self) -> crate::checks::Outcome {
        use crate::checks::Outcome;
        match (self.status.as_str(), self.conclusion.as_deref()) {
            (_, Some("failure" | "timed_out" | "startup_failure")) => Outcome::Failed,
            // As `ci_of` (#870, #876): only the run's own status says
            // whether it runs or waits; a status gic does not know says
            // neither.
            ("in_progress", _) => Outcome::Running,
            (status, _) if WAITS.contains(&status) => Outcome::Waiting,
            (status, _) if status != "completed" => Outcome::Pending,
            (_, Some("cancelled")) => Outcome::Cancelled,
            (_, Some("success")) => Outcome::Passed,
            (_, Some("neutral" | "skipped")) => Outcome::Skipped,
            _ => Outcome::Unknown,
        }
    }

    /// How long it took, or had run at `as_of_ms` when it has not ended.
    /// `None` when the host gave no times, or they are out of order.
    pub fn took_ms(&self, as_of_ms: Option<i64>) -> Option<i64> {
        let end = if self.status == "completed" {
            self.updated_at_ms
        } else {
            as_of_ms
        };
        end?.checked_sub(self.started_at_ms?).filter(|ms| *ms >= 0)
    }
}

/// The stored runs of one landing (NEX-290): the answer to
/// `Command::LandingRuns`, named by its repo and commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingRuns {
    pub repo: String,
    pub oid: String,
    /// The newest run of each workflow, as `ci_of` counts them: worst
    /// first, then by name.
    pub runs: Vec<WorkflowRun>,
    /// Older runs of the same workflows on this commit, not counted.
    pub replaced: usize,
    /// The commit's CI over all its checks, as its row says (NEX-333).
    /// Show `ci_at`.
    pub ci: Ci,
    /// `None`: the cache holds no such landing.
    pub landed_at_ms: Option<i64>,
    /// The jobs stored of these runs (NEX-304). A run with none here: its
    /// jobs are not read, which is not "no job".
    pub jobs: Vec<RunJobs>,
    /// The commit's first line, from a stored landing or PR commit. Host text.
    /// `None`: no headline is stored.
    pub headline: Option<String>,
    pub retention: crate::ci::Retention,
    /// The repo's last landed sync that ended well: how old the runs are.
    pub synced_at_ms: Option<i64>,
    /// The runs lists reach back to the landing: `runs` holds all of
    /// them. Else a count is only what was read.
    pub complete: bool,
    /// Both lists were read when the commit's runs had appeared (#663):
    /// with `complete`, they are all of them.
    pub settled: bool,
    /// The repo's last landed sync failed: the rows may be old.
    pub sync_failed: bool,
    /// Checks beyond these runs that failed (NEX-333), as on its row.
    pub failed_checks: Vec<FailedCheck>,
    /// The push's tip whose runs these are (NEX-356), as on its row: a
    /// commit inside a push with no run or check of its own.
    pub ci_on: Option<String>,
}

/// The stored jobs of a run's attempt (NEX-304): how many it has, and the
/// failed ones in the host's order. Only of an attempt that ended, so they
/// do not change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunJobs {
    pub run_id: u64,
    pub total: u64,
    pub failed: Vec<crate::rerun::JobInfo>,
}

impl LandingRuns {
    /// The jobs stored of a run. `None`: not read.
    pub fn jobs_of(&self, run_id: u64) -> Option<&RunJobs> {
        self.jobs.iter().find(|j| j.run_id == run_id)
    }

    /// A sync newer than the landing did not reach it: the runs walk
    /// stops at `MAX_RUN_PAGES`, so the next sync will not either.
    pub fn beyond_list(&self) -> bool {
        !self.complete
            && self.runs.is_empty()
            && matches!((self.synced_at_ms, self.landed_at_ms), (Some(s), Some(at)) if s > at)
    }

    /// As `LandedRow::names_not_read`.
    pub fn names_not_read(&self) -> bool {
        self.ci == Ci::Fail
            && self.failed_checks.is_empty()
            && !(self.runs.iter()).any(|r| r.outcome() == crate::checks::Outcome::Failed)
    }

    /// As `LandedRow::ci_at`: "no runs" on a commit older than its repo
    /// keeps CI history is not known (NEX-75).
    pub fn ci_at(&self, now_ms: i64) -> Ci {
        match self.ci {
            Ci::NoRuns if self.retention.may_have_expired(self.landed_at_ms, now_ms) => Ci::Unknown,
            ci => ci,
        }
    }
}

impl LandedRow {
    /// Main is red since this commit landed, and the stored runs prove
    /// both sides (#670): a workflow turned red here on a main that was
    /// green (`RedWorkflow::green_before`), no newer run of it passed, also
    /// not on a re-run, and no other red of this commit is older or has no
    /// green run before it. Also while its run is the newest: then
    /// `still_red` is false, as no newer run says it again.
    pub fn turned_main_red(&self, now_ms: i64) -> bool {
        let here =
            |w: &RedWorkflow| w.red_since.is_none() && w.green_before && w.green_on_retry.is_none();
        let older = |w: &RedWorkflow| w.red_since.is_some() || w.last_green.is_none();
        let mut still = self.red.iter().filter(|w| w.red_still(now_ms));
        still.clone().any(here) && !still.any(older)
    }

    /// Where its change stands: the answer every view and record gives
    /// (#662).
    pub fn placement(&self) -> Placement {
        Placement::of(self.revert, &self.release)
    }

    /// Its first stable release (#904): `release` when the repo's list
    /// holds no prerelease. A prerelease there with no stable placement
    /// read is not known.
    pub fn stable_release(&self) -> Release {
        match (&self.stable, &self.release) {
            (Some(s), _) => s.release.clone(),
            (
                None,
                Release::Tag {
                    prerelease: true, ..
                },
            ) => Release::Unknown,
            (None, r) => r.clone(),
        }
    }

    /// `placement`, among the stable releases only (#904).
    pub fn stable_placement(&self) -> Placement {
        match &self.stable {
            Some(s) => Placement::of(s.revert, &s.release),
            None => Placement::of(self.revert, &self.stable_release()),
        }
    }

    /// `released_after_ms`, of its first stable release (#904).
    pub fn stable_after_ms(&self) -> Option<i64> {
        match &self.stable {
            Some(s) => s.released_after_ms,
            None => self.released_after_ms,
        }
    }

    /// Its repo has only ever published prereleases (#904).
    pub fn only_prereleases(&self) -> bool {
        self.stable.as_ref().is_some_and(|s| s.only_prereleases)
    }

    /// Where its change ships (#945), by the rule of an issue's ship
    /// (`any_ships`, #927): its first stable release, or, with none yet,
    /// the first prerelease that holds it. With the time from the landing
    /// to that release (`released_after_ms` or `stable_after_ms`).
    pub fn ship_placement(&self) -> (Placement, Option<i64>) {
        let any = self.placement();
        let stable = self.stable_placement();
        match any_ships(&any, &stable, &self.stable_release()) {
            true => (any, self.released_after_ms),
            false => (stable, self.stable_after_ms()),
        }
    }

    /// Whether only a prerelease ships its change (#946): `placement` is
    /// `released`, and its ship (`ship_placement`) is a prerelease. No
    /// stable release holds it yet, or the repo has only ever published
    /// prereleases (released, marked (pre), #949). `Some(false)`: a stable
    /// release ships it. `None`: `placement` is not `released`, or whether
    /// a stable release holds it is not known. Landed's records and the
    /// history file read this one rule.
    pub fn ship_prerelease(&self) -> Option<bool> {
        if !matches!(self.placement(), Placement::Release(Release::Tag { .. })) {
            return None;
        }
        match self.ship_placement().0 {
            Placement::Release(Release::Tag { prerelease, .. }) => Some(prerelease),
            _ => None,
        }
    }

    /// The first prerelease that holds it, before any stable one (#904):
    /// a stop on the way. Its tag, and its publish time when it is a
    /// GitHub Release. `None`: its first release is stable, or none is
    /// known. The standing and the PR's journey read this one rule (#945).
    pub fn first_prerelease(&self) -> Option<(&str, Option<i64>)> {
        match (self.placement(), &self.release) {
            (
                Placement::Release(Release::Tag { .. }) | Placement::RevertNotKnown,
                Release::Tag {
                    name,
                    prerelease: true,
                },
            ) => Some((
                name.as_str(),
                (self.released_after_ms).map(|after| self.landed_at_ms + after),
            )),
            _ => None,
        }
    }

    /// It reached the branch without a PR (NEX-162): a direct push the
    /// host links to no PR, or a force push. Such a change skipped review;
    /// a supply-chain attack was once found only so (community #197873).
    pub fn no_pr(&self) -> bool {
        self.pr == PrLink::None || self.kind == "force_push"
    }

    /// Its newest attempt passed after a failed attempt on the same
    /// commit, as the `:ci` board's `ci:retried` (#870): it passes, and
    /// a workflow passed on retry. `None`: its CI is not known, or it
    /// passes and a re-run that passed has an earlier attempt gic has not
    /// read.
    pub fn retried(&self, now_ms: i64) -> Option<bool> {
        match self.ci_at(now_ms) {
            Ci::Unknown => None,
            Ci::Pass if !self.passed_on_retry.is_empty() => Some(true),
            Ci::Pass if self.retry_not_known => None,
            _ => Some(false),
        }
    }

    /// No person reviewed it (#676): a change with no PR had no review,
    /// and a PR whose reviews are each a bot's or its author's own.
    /// `None`: not known (a PR link not known, or its reviews not read).
    pub fn unreviewed(&self) -> Option<bool> {
        match self.pr {
            _ if self.no_pr() => Some(true),
            PrLink::Pr(_) => self
                .pr_facts
                .as_ref()
                .and_then(|f| f.person_reviewed)
                .map(|reviewed| !reviewed),
            _ => None,
        }
    }

    /// GitHub counts a failed check on it, and gic has not read which one
    /// (rule 120).
    pub fn names_not_read(&self) -> bool {
        self.ci == Ci::Fail && self.failed.is_empty() && self.failed_checks.is_empty()
    }

    /// Its CI as of `now_ms`: "no runs" on a commit older than its repo
    /// keeps CI history is unknown (NEX-75). Show this, not `ci`.
    pub fn ci_at(&self, now_ms: i64) -> Ci {
        match self.ci {
            Ci::NoRuns if self.may_have_expired(now_ms) => Ci::Unknown,
            ci => ci,
        }
    }

    /// Its Actions time as of `now_ms`, as `ci_at` (#663). Show this, not
    /// `timing`.
    pub fn timing_at(&self, now_ms: i64) -> CiTiming {
        self.timing.kept(self.landed_at_ms, self.retention, now_ms)
    }

    /// Why it has no Actions time. `None`: it has one.
    pub fn no_time(&self, now_ms: i64) -> Option<NoTime> {
        let timing = self.timing_at(now_ms);
        if timing.took_ms.is_some() {
            return None;
        }
        let said = matches!(
            (self.ci_at(now_ms), timing.actions),
            (Ci::Running | Ci::Waiting | Ci::Pending, Actions::Running)
                | (Ci::NoRuns, Actions::None)
                | (Ci::Cancelled, Actions::Cancelled)
        );
        Some(NoTime {
            key: timing.actions.key(),
            words: timing
                .actions
                .why(self.landed_at_ms, now_ms)
                .filter(|_| !said),
        })
    }

    fn may_have_expired(&self, now_ms: i64) -> bool {
        let at = Some(self.landed_at_ms);
        self.retention.may_have_expired(at, now_ms)
    }
}

/// Changes listed per red workflow at most; the rest are counted.
pub const CHANGES_SHOWN: usize = 5;

/// The newest finished run of one workflow on one commit of the chain
/// (NEX-68). Cancelled, skipped and unfinished runs are not results: the
/// commit joins the range, as in LUCI's blamelist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finished {
    pub green: bool,
    /// Green, but an earlier attempt of the same run failed (NEX-335):
    /// a re-run of the same code, not a fix.
    pub retried: bool,
    pub created_at_ms: i64,
}

/// Where a red workflow on one commit stands along the chain, as chain
/// numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Streak {
    /// The first red commit after the last green run: this one, or older.
    pub first_red: i64,
    /// The last green run before it; `None` when the complete stored runs
    /// reach no green one.
    pub last_green: Option<i64>,
    /// The first green run after this commit that passed at its first
    /// attempt, or after a failed attempt gic does not know of.
    pub green_again: Option<i64>,
    /// The first run after this commit, before `green_again`, that passed
    /// only on a re-run (NEX-335): not "green again".
    pub green_on_retry: Option<i64>,
    /// Newer finished runs exist, and all are red.
    pub still_red: bool,
    /// The newest result at or after this commit: this commit, or the
    /// newest of the runs after it.
    pub newest: i64,
}

/// The streak around the red run at `at`. `runs`: one workflow's results
/// by chain number. Runs created before `complete_ms` may miss others, so
/// the walk back stops there.
pub fn streak(
    runs: &std::collections::BTreeMap<i64, Finished>,
    at: i64,
    complete_ms: i64,
) -> Streak {
    let mut first_red = at;
    let mut last_green = None;
    for (seq, r) in runs.range(..at).rev() {
        if r.created_at_ms < complete_ms {
            break;
        }
        if r.green {
            last_green = Some(*seq);
            break;
        }
        first_red = *seq;
    }
    let mut green_again = None;
    let mut green_on_retry = None;
    let mut red_after = false;
    let mut newest = at;
    for (seq, r) in runs.range(at + 1..) {
        newest = *seq;
        if r.green && !r.retried {
            green_again = Some(*seq);
            break;
        }
        if r.green {
            green_on_retry = green_on_retry.or(Some(*seq));
        } else {
            red_after = true;
        }
    }
    Streak {
        first_red,
        last_green,
        green_again,
        green_on_retry,
        still_red: green_again.is_none() && green_on_retry.is_none() && red_after,
        newest,
    }
}

/// A red workflow with no run for this long is stale (#907, review of
/// the #905/#907 plan): its red no longer counts. Measured 2026-11-30 on
/// three repos: a workflow that runs on every push never went more than
/// 0.9 days without a run while other workflows ran; path-filtered ones
/// went 1 to 15 days; gic's `CI` and `Audit`, moved to a schedule, 19
/// days. A week is about 8 times the longest gap of a workflow that runs
/// on every push.
pub const STALE_AFTER_MS: i64 = 7 * 24 * HOUR_MS;

/// One commit in a red range: its ID and its PR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub oid: String,
    pub pr: PrLink,
}

/// A workflow that is red on a landed commit, and what changed since it
/// was last green (NEX-68). It says where CI changed, never who.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedWorkflow {
    pub name: String,
    /// The first red commit of the streak, when older than this one;
    /// `None`: this commit is where it turned red.
    pub red_since: Option<String>,
    /// The last green commit before the streak; `None` when the stored
    /// runs reach no green one.
    pub last_green: Option<String>,
    /// The stored runs prove that main was green when this landing came
    /// (#670): each commit between the last green one and this one is of
    /// this landing (its push, or its group of the merge queue), and no
    /// other workflow or check of the branch was red then. `false`: not
    /// so, or not known: a landing between them has no finished run (it
    /// runs, was cancelled, or a path filter left it out), or the rollup
    /// of another app's check does not name it as passed.
    pub green_before: bool,
    /// From when the stored runs are complete, for "no green run since".
    pub runs_from_ms: Option<i64>,
    /// The commits after the last green run up to the first red one,
    /// newest first, at most `CHANGES_SHOWN`; `changes_total` counts all.
    pub changes: Vec<Change>,
    pub changes_total: u64,
    pub green_again: Option<String>,
    /// The first commit after it where the workflow passed only on a
    /// re-run, before `green_again` (NEX-335).
    pub green_on_retry: Option<String>,
    pub still_red: bool,
    /// When the first red commit of the streak landed (NEX-162): this
    /// commit's landing when it turned red here. `None` when the stored
    /// runs reach no green one, or its landing is not stored.
    pub first_red_at_ms: Option<i64>,
    /// When the commit of its newest run landed, at or after this commit
    /// (#907): a run of any end, also one that runs or was cancelled
    /// after a job started. For another check, its newest result. `None`:
    /// its landing is not stored.
    pub last_run_ms: Option<i64>,
    /// An Actions workflow whose newest result is red: the first newer
    /// landing than its newest run that both runs lists cover. It has no
    /// run of the workflow (#907). `None`: none, or another check.
    pub no_run_after: Option<String>,
    /// Another check (NEX-356): the first newer landing, after its newest
    /// red result, whose rollup was read and does not name it (#905): it
    /// passed there or did not run, which is not known. `None`: none, or
    /// a newer result names it.
    pub not_named_after: Option<String>,
}

impl RedWorkflow {
    /// Its red is stale (#907, review of the #905/#907 plan): its newest
    /// result is red, its newest run landed more than `STALE_AFTER_MS`
    /// ago, and a newer landing has no run of it. It stopped running on push: it is not
    /// known now, never green.
    pub fn stale(&self, now_ms: i64) -> bool {
        self.green_again.is_none()
            && self.green_on_retry.is_none()
            && self.no_run_after.is_some()
            && self
                .last_run_ms
                .is_some_and(|at| now_ms - at > STALE_AFTER_MS)
    }

    /// Its red is no longer current: stale (#907), or a newer rollup does
    /// not name it (#905). Where it stands now is not known.
    pub fn lapsed(&self, now_ms: i64) -> bool {
        self.not_named_after.is_some() || self.stale(now_ms)
    }

    /// Red at its newest result, and that red is current.
    pub fn red_now(&self, now_ms: i64) -> bool {
        self.still_red && !self.lapsed(now_ms)
    }

    /// Its newest result is red, as far as gic knows, and that red is
    /// current.
    fn red_still(&self, now_ms: i64) -> bool {
        self.green_again.is_none() && !self.lapsed(now_ms)
    }
}

/// Where a merged PR went on its repo's default branch (NEX-51).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrLanding {
    /// Its landed commits, newest first: a rebase merge lands several.
    /// Matched on the PR number and on the host's merge commit.
    pub commits: Vec<LandedRow>,
    /// The repo's default branch, once a landed sync learned it.
    pub branch: Option<String>,
    /// A landed sync of the repo succeeded at least once.
    pub synced: bool,
    /// When the last landed sync of the repo that ended well started: how
    /// old the landing, its CI and its release are. `None`: never.
    pub read_ms: Option<i64>,
    /// From when to when the stored events of the repo are whole and each
    /// landing event is mapped to its commits (#1016): only there does no
    /// landed commit mean that the PR did not land on the default branch.
    /// gic maps the landings of `REACH`, so it starts after the newest
    /// one that is not mapped. `None`: never read whole.
    pub whole: Option<(i64, i64)>,
    /// When the last read of the repo's releases that ended well started
    /// (`landed_sync.tags_success_ms`, #900): how old "not released" and
    /// "this repo makes no releases" are. A landed sync can end well
    /// while its releases read fails. `None`: never.
    pub releases_read_ms: Option<i64>,
    /// GitHub's rollup of its newest commit (NEX-333): "no checks" is read
    /// only here, as the runs list alone cannot say it.
    pub rollup: Rollup,
    /// How often the repo releases (#669), from its stored releases.
    /// `None`: not read with this landing (only the PR view's read gives
    /// it).
    pub rhythm: Option<crate::release_rhythm::Rhythm>,
    /// What waits to ship on its branch (NEX-407), read only with the PR
    /// view and only while the change itself waits (`waits_for_release`).
    /// `None`: not read.
    pub unreleased: Option<BranchUnreleased>,
    /// The first release of its merge commit, as the host said when gic
    /// asked for this PR (#42). Only with no landed commit: Landed's own
    /// answer comes first. `None`: not asked.
    pub first_release: Option<crate::first_release::FirstRelease>,
}

impl PrLanding {
    /// Landed holds every landing on the default branch around a merge at
    /// `merged_ms` (#1016). GitHub lists an event some seconds after it,
    /// and its clock is not gic's: a merge in the last minute before the
    /// read is not covered yet.
    pub fn covers(&self, merged_ms: i64) -> bool {
        (self.whole).is_some_and(|(from, to)| from <= merged_ms && merged_ms + 60_000 <= to)
    }

    /// No release holds the change yet, by its stored placement (NEX-407):
    /// the journey's release stage has not happened. Not for a reverted
    /// change, one that a prerelease holds, a repo that makes no releases,
    /// a commit a rewrite of the branch dropped, or a placement that is
    /// not known.
    pub fn waits_for_release(&self) -> bool {
        self.commits.first().is_some_and(|tip| {
            !tip.rewritten && matches!(tip.ship_placement().0, Placement::Release(Release::NotYet))
        })
    }
}

/// What waits to ship on one default branch, beside one PR that waits
/// (NEX-407): what Landed holds in `RepoReleases`, by the same rule
/// (`unreleased`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchUnreleased {
    pub unreleased: Unreleased,
    /// As `RepoReleases::read_failed`.
    pub read_failed: bool,
}

/// What the view's summary says of a whole window (NEX-262).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WindowFacts {
    /// Landings a stored landed commit reverts.
    pub reverted: u64,
    /// How long Actions took on them, by repo name (#663).
    pub took: BTreeMap<String, Took>,
    /// Each default branch in scope now, by the `:ci` board's rule
    /// (`ci::branches`), from its newest landings in `REACH`.
    pub main: MainState,
    /// Landed commits per hour of the window (NEX-262).
    pub hours: Hours,
    /// Each repo in scope with releases read, by name (NEX-313).
    pub releases: Vec<RepoReleases>,
    /// Each check in the window, with its red streaks (NEX-316). Shared:
    /// a view clones the feed when it arrives, on the UI loop.
    pub health: std::sync::Arc<health::Health>,
    /// Of the newest landings in the window, whoever wrote them, those
    /// whose CI is not settled (running, not known, cancelled): they end
    /// no streak in `health`. `unsettled_cut`: the window holds more
    /// landings than were looked at, so it is a floor.
    pub unsettled: u64,
    pub unsettled_cut: bool,
}

/// One hour of the window: its landed commits, whether one of them
/// failed CI, and whether the hour was read whole (NEX-262). An hour
/// not read has no count: never 0.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Hour {
    pub landed: u32,
    pub red: bool,
    pub read: bool,
}

/// The window by hour, oldest first: hour `i` starts at
/// `first_ms + i` hours (UTC hours; the first may start before the
/// window).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hours {
    pub first_ms: i64,
    pub hours: Vec<Hour>,
}

pub const HOUR_MS: i64 = 3_600_000;

impl Hours {
    /// Groups of `by` hours, newest group last and whole. A shorter
    /// oldest rest joins the group after it, so no slot looks quieter
    /// for being short (review of #318). A group is read when each of
    /// its hours is, red when one is; a group not read has no count.
    pub fn merged(&self, by: usize) -> Vec<Hour> {
        let by = by.max(1);
        let mut chunks: Vec<&[Hour]> = self.hours.rchunks(by).collect();
        chunks.reverse();
        let mut groups: Vec<Vec<Hour>> = chunks.iter().map(|c| c.to_vec()).collect();
        if groups.len() > 1 && groups[0].len() < by {
            let rest = groups.remove(0);
            groups[0].splice(0..0, rest);
        }
        groups
            .iter()
            .map(|g| {
                let read = g.iter().all(|h| h.read);
                Hour {
                    landed: if read {
                        g.iter().map(|h| h.landed).sum()
                    } else {
                        0
                    },
                    red: read && g.iter().any(|h| h.red),
                    read,
                }
            })
            .collect()
    }
}

/// How long Actions took on one repo's landings of a window (NEX-262,
/// #663): `took_ms` (`CiTiming`) of the commits that are `Green`, by
/// nearest rank. Too few of them give no figure rather than a noisy one.
/// Every other commit with runs is counted by its reason: a failed or
/// cancelled run ends early, and a re-run late.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Took {
    /// Green first attempts.
    pub n: u64,
    /// From `TOOK_MEDIAN_FROM` commits.
    pub median_ms: Option<i64>,
    /// From `TOOK_P90_FROM` commits.
    pub p90_ms: Option<i64>,
    /// The commits with runs that are no time, by reason.
    pub excluded: BTreeMap<&'static str, u64>,
    /// From when the commits are covered: the window's start, or later,
    /// where the runs list as read starts. Below it they are `not_reached`,
    /// or `expired`.
    /// `None`: no list was read.
    pub from_ms: Option<i64>,
}

/// Commits a median needs, and a 90th percentile (founder, NEX-262).
pub const TOOK_MEDIAN_FROM: u64 = 3;
pub const TOOK_P90_FROM: u64 = 10;

/// The rule of `Took` (NEX-440): one repo's green first attempts, the
/// median from `TOOK_MEDIAN_FROM`, the 90th percentile from
/// `TOOK_P90_FROM`, by nearest rank (`stats::Measure`).
pub const TOOK_RULE: crate::stats::Rule = crate::stats::Rule {
    name: "ci_took",
    value_from: TOOK_MEDIAN_FROM,
    spread_from: TOOK_MEDIAN_FROM,
    p90_from: TOOK_P90_FROM,
};

impl Took {
    /// From each commit's timing of one repo, in any order.
    pub fn of(repo_db_id: u64, timings: &[CiTiming]) -> Self {
        let mut took = Vec::new();
        let mut excluded = BTreeMap::new();
        for t in timings {
            match (t.actions, t.took_ms) {
                (Actions::Green, Some(ms)) => took.push(ms),
                (Actions::None, _) => {}
                (reason, _) => *excluded.entry(reason.key()).or_default() += 1,
            }
        }
        let m = crate::stats::Measure::of_repo(TOOK_RULE, "landed_ci", repo_db_id, took)
            .with_excluded(excluded);
        Self {
            n: m.n,
            median_ms: m.value,
            p90_ms: m.p90,
            excluded: m.excluded,
            from_ms: None,
        }
    }
}

/// The default branches in scope now (NEX-262).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MainState {
    /// Red now, red the longest first.
    pub red: Vec<crate::ci::BranchRow>,
    /// Branches read: synced repos in scope.
    pub repos: u64,
    /// Of those, the ones with no settled CI in reach: not known.
    pub unknown: u64,
}

impl MainState {
    /// Branches green now.
    pub fn green(&self) -> u64 {
        self.repos
            .saturating_sub(self.red.len() as u64)
            .saturating_sub(self.unknown)
    }
}

/// What `:landed` shows, and how far to trust it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Feed {
    /// The request this answers: a view takes only its own (NEX-149).
    pub filter: Filter,
    /// Newest landing first, then by place in the landing.
    pub rows: Vec<LandedRow>,
    /// Landed commits that match, which can exceed `rows.len()`.
    pub total: u64,
    /// Of those, the ones whose CI failed (`ci_of`): over the whole
    /// window, not only `rows` (NEX-266).
    pub failed: u64,
    /// Facts over the whole window for the view and the CLI (NEX-262).
    /// `None`: not asked for (the alerts' read).
    pub facts: Option<WindowFacts>,
    /// The window's start.
    pub since_ms: i64,
    /// Repos with a landed sync, and those whose last try failed.
    pub repos: u64,
    pub failing: u64,
    /// Repos whose last read of releases failed (NEX-65).
    pub releases_failing: u64,
    /// Repos of my world with no landed sync yet.
    pub unsynced: u64,
    /// The stalest repo's last successful landed sync.
    pub synced_at_ms: Option<i64>,
    /// The event store is complete from here on, over the same repos.
    pub complete_since_ms: Option<i64>,
    /// Each repo's event history against the window's start (NEX-162).
    pub history: crate::events::History,
    /// Landing events in the window not mapped yet, too deep to map, or
    /// whose commits left the branch.
    pub pending: u64,
    pub unreached: u64,
    pub gone: u64,
    /// Why the last sync of my world stopped or left repos out, if it did
    /// (NEX-52). Filled in by the session, not the cache.
    pub problem: Option<String>,
    /// When this process's last world sync ended well (NEX-338). STALE
    /// counts from it: a healthy sync of many repos takes longer than the
    /// poll, so the stalest repo's read is older than two polls when it
    /// ends. Filled in by the session, not the cache.
    pub sync_ended_ms: Option<i64>,
    /// Repos of my world the TUI's scope hides (NEX-321): 0 without a
    /// scope, for a repo asked by name, and in the CLI. Set by the session.
    pub outside: u64,
    /// Landings in the window that the people terms of the TUI's scope
    /// hide (NEX-320): in no other number here.
    pub commits_outside: u64,
    /// Per repo, the first landing mapped after its mark that they hid:
    /// leaving the feed moves the mark only up to the one before it, as
    /// activity's.
    pub hid: std::collections::BTreeMap<u64, i64>,
    /// They hide a landing mapped after its repo's mark, whenever it
    /// landed (NEX-320, as activity's `held`): the mark can be older than
    /// the last look.
    pub held: bool,
    /// Why the repo asked for by name is not read, if it is not
    /// (NEX-337). Set by the session.
    pub asked: crate::events::RepoAsked,
    /// When the window holds no landing: the newest landing stored for
    /// its repos, before the window (NEX-340). `None`: the window holds
    /// some, or the cache holds none.
    pub last_landed_ms: Option<i64>,
    /// When the window holds no landing and the cache none before it, for
    /// a feed of one repo: the commit time of its default branch's tip, as
    /// a quiet landed sync read it (#908). `None`: not read, or not asked.
    pub last_commit_ms: Option<i64>,
    /// My looks at Landed before this one (NEX-380): a view keeps them
    /// for its refreshes, as activity does.
    pub last_looked: Option<crate::events::Looks>,
    /// The oldest mark among the repos the feed covers, for "since you
    /// looked": `None` when none of them has one.
    pub looked_at_ms: Option<i64>,
    /// Landings in the window mapped after their repo's mark.
    pub new_count: u64,
    /// The store's mapping cursor at this read, and the cache it belongs
    /// to (NEX-380, as activity's NEX-66).
    pub cursor: i64,
    pub cache_id: String,
    /// My last look was for another cache (rebuilt, or new): nothing can
    /// be marked new.
    pub look_lost: bool,
}

impl Feed {
    /// Each row says whether I follow its PR (NEX-438). `refs`: `None`
    /// while the whole set is not known, so no row says it. Returns
    /// whether a row changed.
    pub fn mark_followed(&mut self, refs: Option<&crate::followed::Refs>) -> bool {
        let mut changed = false;
        for row in &mut self.rows {
            let now = match row.pr {
                PrLink::Pr(n) => refs.and_then(|r| r.follows(&row.repo, n)),
                PrLink::None => refs.map(|_| false),
                PrLink::Unknown => None,
            };
            changed |= std::mem::replace(&mut row.followed, now) != now;
        }
        changed
    }

    /// How long Actions took, when the window is of one repo (#663): one
    /// repo's time says nothing of another's.
    pub fn took(&self) -> Option<&Took> {
        let one = self.filter.repo.is_some() || self.repos + self.unsynced == 1;
        let facts = self.facts.as_ref().filter(|_| one)?;
        facts.took.values().next()
    }

    /// The marks that leaving this feed moves (NEX-380), by activity's
    /// rule (`events::Feed::looked`): each repo it showed, up to the
    /// store's mapping cursor at the read, never past a new landing the
    /// scope (`hid`) or the view hid (`shown` is false for its row).
    pub fn looked(&self, shown: impl Fn(&LandedRow) -> bool) -> Vec<(u64, i64)> {
        crate::events::moved_marks(
            self.cursor,
            &self.hid,
            self.rows
                .iter()
                .map(|r| (r.repo_db_id, r.mapped_seq, r.new, shown(r))),
        )
    }
}

/// Landings that are all older than this get their PRs from a search for
/// the time they landed in, not from the list of the newest updated PRs.
/// The search can lag for a PR merged just now.
pub const SEARCHED_AFTER: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Commits that no event landed asked for in one sync: one query.
pub const MISSED_PER_SYNC: usize = 24;

/// How long a landing's PR is asked for again while it is not known (rule
/// 121): the host closes a PR seconds after the push that lands it.
pub const LINKS_AGAIN_FOR: Duration = Duration::from_secs(3600);

/// Landings asked for again in one sync (rule 121): one request.
pub const LINKS_PER_SYNC: usize = 24;

/// Their PRs are asked for only after this time from the event above: an
/// event can come late. And once more a day later: GitHub can link a PR to
/// its merge commit hours after the merge (#506).
pub const MISSED_AFTER: Duration = Duration::from_secs(10 * 60);
pub const MISSED_AGAIN: Duration = Duration::from_secs(24 * 3600);

/// Runs-list pages read per event kind in one sync.
pub const MAX_RUN_PAGES: u32 = 5;

/// A landed commit, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedCommit {
    pub oid: String,
    pub event_key: String,
    pub position: u32,
    pub headline: String,
    pub author_login: Option<String>,
    pub pr: PrLink,
    /// What the host said about its PR with the link (NEX-162).
    pub pr_facts: Option<PrFacts>,
    /// The commit it reverts, if its message names one (NEX-69).
    pub reverts: RevertRead,
}

/// What an event's mapping ended in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventState {
    Done,
    /// Its commit is not on the branch any more.
    Gone,
    /// Its commits lie deeper than the history read.
    Unreached,
}

impl EventState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::Gone => "gone",
            Self::Unreached => "unreached",
        }
    }
}

/// Where one repo's landed data stands, and what it still needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandedWork {
    pub node_id: String,
    /// `owner/name`, for the host's search.
    pub full_name: String,
    /// The default branch, once known.
    pub branch: Option<String>,
    /// When a quiet sync last read the default branch's tip (#908).
    /// `None`: not read since the last walk.
    pub tip_read_ms: Option<i64>,
    pub push_etag: Option<String>,
    pub queue_etag: Option<String>,
    pub push_since_ms: Option<i64>,
    pub queue_since_ms: Option<i64>,
    /// Landing events in reach not mapped yet, newest first: on the
    /// default branch once it is known, on any ref before.
    pub unmapped: Vec<EventRecord>,
    /// Landing events in reach on the default branch that a walk did not
    /// reach yet, newest first (NEX-175).
    pub unreached: Vec<EventRecord>,
    /// The stored chain commit a later walk reads on from (NEX-175).
    pub frontier: Option<String>,
    /// Its landed read was stored whole before (#1009).
    pub synced_before: bool,
    /// Commits landed in reach: their CI may still change.
    pub active: bool,
    /// Landed commits in reach, newest first (NEX-65).
    pub landed_oids: Vec<String>,
    /// Those of `landed_oids` that the stored chain does not hold, with
    /// when each landed (#987): a walk that stopped at the page cap may
    /// have left them below the chain, or a force push dropped them.
    pub off_chain: Vec<(String, i64)>,
    /// The stored first-parent chain: oid to number, and the top number.
    pub chain: HashMap<String, i64>,
    pub chain_top: Option<i64>,
    /// The highest chain commit whose message was not read (#662): stored
    /// before step 90, and no event landed it. Not one the host's repo
    /// does not have any more.
    pub chain_unread: Option<String>,
    /// The newest commits on the branch that no event landed and whose PR
    /// is not asked for yet (rule 119).
    pub missed: Option<Missed>,
    pub tags: Vec<StoredTag>,
    /// The last read of the tag list, successful or not.
    pub tags_attempt_ms: Option<i64>,
    /// From where the stored list is whole (#879): a stored branch point
    /// says whether its line is known only as of this start.
    pub tags_complete_from_ms: Option<i64>,
    /// When the default branch was last rewritten (#902): the newest force
    /// push to it that dropped commits, as the cache's `REWRITES_SQL` finds
    /// it. `None`: none stored.
    pub rewritten_ms: Option<i64>,
    /// A stored run in reach failed or has not finished: a re-run of it
    /// may be hidden behind a 304 (NEX-91).
    pub runs_unsettled: bool,
    /// Stored runs in reach by run ID: status, conclusion, attempt
    /// (NEX-333). A run read with another state changes its commit's
    /// rollup.
    pub run_states: RunStates,
    /// A stored run in reach is a merge queue's (#725).
    pub queue_runs: bool,
    /// When the merge queue's list is due again for a landing in reach: its
    /// runs have appeared then (#663). `None`: read after each of them.
    pub queue_after_ms: Option<i64>,
    /// When both runs lists were last read to the end.
    pub runs_full_ms: Option<i64>,
    /// PRs of landed commits in reach whose size was not read yet, or whose
    /// author's tie to the repo is not known (stored before schema step
    /// 114), newest landing first, at most `SIZES_PER_SYNC`.
    pub no_size: Vec<u64>,
    /// PRs of landed commits in reach whose closing links are not stored
    /// for their last update (#613), each with whether a placed release
    /// holds its landing: those first (a release head names their
    /// issues), then the newest landing first; at most `CLOSES_PER_SYNC`.
    pub closes_due: Vec<(u64, bool)>,
    /// Stored re-runs that passed and whose earlier attempt is not known,
    /// as (run, attempt), newest first, at most `RUN_FACTS_PER_SYNC`
    /// (NEX-335).
    pub earlier_due: Vec<(u64, u32)>,
    /// Stored cancelled runs whose job count is not known, as (run,
    /// attempt), newest first, at most `RUN_FACTS_PER_SYNC` (NEX-335).
    pub jobs_due: Vec<(u64, u32)>,
    /// Landed commits in reach whose rollup is due (NEX-333), newest
    /// first, at most `ROLLUPS_PER_SYNC`.
    pub rollup_due: Vec<String>,
    /// Landed commits in reach whose rollup failed and whose failed
    /// checks are not read (NEX-333), newest first, at most
    /// `CHECKS_PER_SYNC`.
    pub checks_due: Vec<String>,
    /// Landings after a red of a check outside the push runs, up to its
    /// next red, that no rollup between clears (#905), whose passed
    /// checks are not read: at most `PASSED_PER_CHECK` per red, the oldest
    /// first (`passed_due`). They share `CHECKS_PER_SYNC`, after
    /// `checks_due`.
    pub passed_due: Vec<String>,
    /// Landed commits in reach whose rollup failed, with no check read by
    /// name and no count (rule 120), newest first, at most
    /// `ROLLUPS_PER_SYNC`.
    pub counts_due: Vec<String>,
    /// Landings of the last `LINKS_AGAIN_FOR` whose PR is not known (rule
    /// 121), newest first, at most `LINKS_PER_SYNC`.
    pub links_due: Vec<String>,
}

/// Chain commits between two landings that no stored event landed (rule
/// 119). The newest is the `before` of the event above, so a push that no
/// event tells of put it there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missed {
    /// Newest first, at most `MISSED_PER_SYNC`.
    pub oids: Vec<String>,
    /// When the landing below them landed.
    pub from_ms: i64,
    /// When the event above them happened: they were on the branch then.
    pub until: String,
    pub until_ms: i64,
}

/// What the host says of `Missed` (rule 119).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MissedRead {
    /// The commits asked for. They are asked for at most twice.
    pub asked: Vec<String>,
    /// An event for each merge found, to store before its landings.
    pub events: Vec<EventRecord>,
}

/// What a landed sync read of GitHub's rollups (NEX-333).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RollupsRead {
    pub states: Vec<RollupRead>,
    pub checks: Vec<RollupChecks>,
    /// Of failed rollups whose checks this sync did not read by name.
    pub counts: CommitCounts,
}

/// One repo's landed sync, to store in one transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoLanded {
    pub repo_db_id: u64,
    pub branch: Option<String>,
    pub commits: Vec<LandedCommit>,
    pub events: Vec<(String, EventState)>,
    /// The PRs of stored landings that had none known (rule 121).
    pub links: Vec<CommitPr>,
    /// What the host says of commits that no event landed (rule 119).
    pub missed: MissedRead,
    pub runs: Vec<WorkflowRun>,
    /// `None`: the list was not read, or answered 304; keep what is stored.
    pub push: Option<RunsRead>,
    pub queue: Option<RunsRead>,
    /// Both runs lists were read to the end in this sync (NEX-91).
    pub runs_full: bool,
    /// The first-parent chain read in this sync, if any (NEX-65).
    pub chain: Option<ChainUpdate>,
    /// The releases read in this sync, if any.
    pub releases: Option<ReleasesRead>,
    /// Where a later sync reads on below the chain (NEX-175).
    pub frontier: Frontier,
    /// The chain read below the stored chain, if any (NEX-175).
    pub chain_below: Option<ChainBelow>,
    /// What this sync read of the chain's messages (#662).
    pub reverts: ChainReverts,
    /// The merged PR sizes read in this sync.
    pub sizes: Vec<PrSize>,
    /// The closing links of merged PRs read in this sync (#613).
    pub closes: ClosesRead,
    /// Earlier attempts read in this sync (NEX-335).
    pub run_facts: RunFacts,
    /// Rollups and failed checks read in this sync (NEX-333).
    pub rollups: RollupsRead,
    /// What this sync read of the default branch's tip time (#908).
    pub tip: TipRead,
}

impl RepoLanded {
    /// A sync that read nothing: what is stored stays.
    fn nothing(repo_db_id: u64) -> Self {
        Self {
            repo_db_id,
            branch: None,
            commits: Vec::new(),
            events: Vec::new(),
            links: Vec::new(),
            missed: MissedRead::default(),
            runs: Vec::new(),
            push: None,
            queue: None,
            runs_full: false,
            chain: None,
            releases: None,
            frontier: Frontier::Keep,
            chain_below: None,
            reverts: ChainReverts::default(),
            sizes: Vec::new(),
            closes: ClosesRead::default(),
            run_facts: RunFacts::default(),
            rollups: RollupsRead::default(),
            tip: TipRead::Keep,
        }
    }
}

/// How much of a repo's landed read a store holds (#1009).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part {
    Whole,
    /// A new repo's landings, without their runs, releases and sizes.
    Landings,
}

/// A default branch and the commit time of its tip, as the host says it
/// now (#908).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultTip {
    /// The repo's name and visibility now. `None`: the host did not say.
    pub repo: Option<RepoNow>,
    /// The branch name, for example `main`.
    pub branch: String,
    /// The tip commit's commit time.
    pub committed_at_ms: i64,
}

/// What a landed sync did with the stored tip time of the default branch
/// (#908, `landed_sync.tip_at_ms` and `tip_read_ms`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TipRead {
    /// Not read: what is stored stays.
    #[default]
    Keep,
    /// Read by a sync that found no landing to map in reach: the tip's
    /// commit time. The read time is the sync's start.
    Quiet(i64),
    /// The sync read the history or maps landings, or the host says the
    /// repo has no default branch: a stored tip time is old.
    Clear,
}

/// The commit a later sync reads the history on from, below the commits
/// read so far (NEX-175). It is always a row of the stored chain: the
/// cache refuses any other, and drops it when its row goes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Frontier {
    #[default]
    Keep,
    /// Set it, if the stored chain holds this commit after the sync.
    Set(String),
    /// Nothing is left to read below.
    Clear,
}

/// First-parent commits under the stored chain's lowest row, newest
/// first (NEX-175).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainBelow {
    /// The lowest stored row when the walk began. The rows go under it
    /// only if it is still the lowest.
    pub bottom: String,
    pub rows: Vec<String>,
}

/// One read of a repo's releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleasesRead {
    /// Every tag listed, placed where it could be. When the list is
    /// complete it replaces the stored one.
    Read {
        source: TagSource,
        tags: Vec<StoredTag>,
        complete_from_ms: i64,
        /// `TagList::only_prereleases`, of the whole list read (#904).
        only_prereleases: bool,
        /// `TagList::bare` (#1016).
        bare: Option<Tag>,
    },
    /// The read failed; what is stored stays.
    Failed(String),
}

/// One runs list, read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunsRead {
    pub etag: Option<String>,
    /// The stored runs hold every run created from here on.
    pub since_ms: Option<i64>,
}

/// A re-run keeps its run ID and its place in the runs list, so page 1 and
/// its ETag stay the same while a re-run beyond page 1 changes (NEX-91).
/// While a stored run in reach failed or has not finished, the lists are
/// read to the end without their ETags after this long. Every sync would
/// give up the free 304s for every repo with an old failure.
pub const RERUN_EVERY: Duration = Duration::from_secs(15 * 60);

/// Tags and releases are read again this often while commits landed in
/// reach, and after every sync that lands new commits.
pub const TAGS_EVERY: Duration = Duration::from_secs(15 * 60);

/// The most releases one repo's sync places off the first-parent chain:
/// up to 3 reads of about 0.5 s each (founder report 2026-11-06). The
/// rest are placed over the next syncs, newest first.
pub const PLACES_PER_SYNC: usize = 20;

/// The most merged PR sizes one repo's sync reads: 2 queries
/// of 50, 1 point and about 1 s each (cli/cli, 2026-11-05). PRs stored
/// before get theirs over the next syncs.
pub const SIZES_PER_SYNC: usize = 100;

/// The most merged PRs whose closing links one repo's sync reads (#613):
/// 2 queries of 50, 1 point and about 0.8 s each (cli/cli, 2026-11-18).
/// The rest are read over the next syncs, released landings first.
pub const CLOSES_PER_SYNC: usize = 100;

/// The most earlier attempts, and the most job counts, one repo's sync
/// reads (NEX-335): one REST call each. The rest wait for the next syncs,
/// newest first.
pub const RUN_FACTS_PER_SYNC: usize = 20;

/// The most rollup states one repo's sync reads (NEX-333): 1 point and
/// 0.8 to 2.7 s per 100 commits (bun, ruff, uv, 2026-11-11).
pub const ROLLUPS_PER_SYNC: usize = 300;

/// The most commits whose failed checks one repo's sync reads (NEX-333):
/// 1 point and 0.6 to 1.6 s per 5 commits.
pub const CHECKS_PER_SYNC: usize = 20;

/// The most landings after a check's red whose passed checks one sync
/// reads for that red (#905): the oldest first, so the first that names
/// it as passed is where it passed again.
pub const PASSED_PER_CHECK: usize = 5;

/// One landing on the stored chain in reach, oldest first, for
/// `passed_due` (#905).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainRollup {
    pub oid: String,
    pub rollup: Rollup,
    /// The checks a failing rollup names as failed, read since #900;
    /// `None`: not read, or not a failure.
    pub failed: Option<Vec<FailedGroup>>,
    /// The checks outside the push runs it names as passed; `None`: not
    /// read.
    pub passed: Option<Vec<PassedCheck>>,
}

/// The landings whose passed checks are due (#905): for each red of a
/// check that a later rollup could clear, up to the check's next red,
/// when none of the landings between clears it, the oldest
/// `PASSED_PER_CHECK` of them with a settled rollup (passed or failed)
/// whose passed checks are not read. The newest red first. `chain` is
/// oldest first.
pub fn passed_due(chain: &[ChainRollup]) -> Vec<String> {
    // Each red that a pass can clear, with the next red of its check.
    let mut reds: Vec<(usize, usize, &FailedGroup)> = Vec::new();
    let mut open: HashMap<&str, usize> = HashMap::new();
    for (i, l) in chain.iter().enumerate() {
        for g in l.failed.iter().flatten() {
            if let Some(r) = open.remove(g.name.as_str()) {
                reds[r].1 = i;
            }
            if g.checks.is_some() {
                open.insert(&g.name, reds.len());
                reds.push((i, chain.len(), g));
            }
        }
    }
    reds.sort_by_key(|(at, _, g)| (std::cmp::Reverse(*at), g.name.as_str()));
    let mut seen = HashSet::new();
    let mut due = Vec::new();
    for (at, next, red) in reds {
        let between = &chain[at + 1..next];
        if (between.iter()).any(|l| l.passed.as_deref().is_some_and(|p| red.passed_in(p))) {
            continue;
        }
        let unread = (between.iter())
            .filter(|l| l.passed.is_none() && matches!(l.rollup, Rollup::Success | Rollup::Failure))
            .take(PASSED_PER_CHECK);
        for l in unread {
            if seen.insert(l.oid.as_str()) {
                due.push(l.oid.clone());
            }
        }
    }
    due
}

/// A rollup read this long after its landing is final when it passed or
/// has no checks (NEX-333): before, a check can still start. A rollup
/// that did not pass is read again after `RERUN_EVERY`, or a quarter of
/// its age at the last read if longer: a re-run can change it, mostly
/// soon after the landing (review of #497: 600 red landings cost 6
/// points every 15 minutes).
pub const ROLLUP_SETTLE: Duration = Duration::from_secs(3600);

/// Where a repo's releases come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSource {
    /// Published GitHub Releases; drafts are ignored.
    Releases,
    /// Git tags: the repo has no published release.
    Tags,
    /// The repo has no release and no tag.
    None,
}

impl TagSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Releases => "releases",
            Self::Tags => "tags",
            Self::None => "none",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "releases" => Some(Self::Releases),
            "tags" => Some(Self::Tags),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// One published release, or one tag of a repo without releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// The commit the tag points to, never `target_commitish`.
    pub commit_oid: String,
    /// A release's publish time; a tag's commit time.
    pub at_ms: i64,
    /// As the host read it: GitHub's flag (a tag has none). As the cache
    /// reads it: `is_prerelease`, the flag or the name (#904).
    pub prerelease: bool,
    /// GitHub marks it the repo's Latest release (a tag has none): stable,
    /// whatever its name (#904, founder 2026-12-05).
    pub latest: bool,
}

/// A prerelease (#904, founder 2026-12-05): GitHub flags it, or its name
/// says so (`pre_part`). The flag alone misses many: ratatui and tauri
/// name them so without the flag, and a repo of tags only has no flag.
/// The release GitHub marks Latest is stable, whatever its name.
pub fn is_prerelease(tag: &Tag) -> bool {
    !tag.latest && (tag.prerelease || pre_part(&tag.name).is_some())
}

/// The words that make a prerelease after a version (#904): with an
/// optional number (`-rc.1`, `-canary.4`, `-alpha`, `-beta2`).
const PRE_WORDS: [&str; 12] = [
    "alpha",
    "beta",
    "rc",
    "pre",
    "preview",
    "canary",
    "nightly",
    "next",
    "dev",
    "snapshot",
    "insiders",
    "experimental",
];

/// PEP 440's letters, a prerelease only with a number (`b3`, `a1`, `c2`):
/// tmux names stable releases `3.7a`.
const PEP_440_LETTERS: [&str; 3] = ["a", "b", "c"];

/// The pre-release part of a tag's name (#904, founder 2026-12-05): after
/// the first dotted number (`1.2`, `v4.2.0`), up to a `+`, the first part
/// that is a word of `PRE_WORDS` with an optional number, or a letter of
/// PEP 440 with a number. Parts are split at `-`, `.` and `_`, and the
/// first part can follow the number at once (`1.2.0b3`). It and what
/// follows it are returned (`rc.1` of `v4.2.0-rc.1`). `None`: a stable
/// version (`7.1.2-36`, `3.7a`, `v5.4.0-lts`, `v8.0.0-1`), or no version.
pub fn pre_part(name: &str) -> Option<&str> {
    let rest = &name[version_end(name)?..];
    let rest = rest.split('+').next().unwrap_or_default();
    let mut at = 0;
    for part in rest.split(['-', '.', '_']) {
        if pre_word(part) {
            return Some(&rest[at..]);
        }
        at += part.len() + 1;
    }
    None
}

/// Where the first dotted number of a name ends (`v4.2.0` of
/// `v4.2.0-rc.1`). `None`: the name has none.
fn version_end(name: &str) -> Option<usize> {
    let b = name.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // A run of numbers joined by dots.
        let mut j = i;
        let mut dots = 0;
        loop {
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                dots += 1;
                j += 1;
            } else {
                break;
            }
        }
        if dots > 0 {
            return Some(j);
        }
        i = j;
    }
    None
}

/// A part of a name that makes a prerelease: a word of `PRE_WORDS`, with
/// or without a number, or a letter of PEP 440 with one. Any case.
fn pre_word(part: &str) -> bool {
    let word = part.trim_end_matches(|c: char| c.is_ascii_digit());
    if word.is_empty() || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return false;
    }
    let numbered = word.len() < part.len();
    let word = word.to_ascii_lowercase();
    PRE_WORDS.contains(&word.as_str()) || (numbered && PEP_440_LETTERS.contains(&word.as_str()))
}

/// A repo's releases (or tags), newest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagList {
    pub source: TagSource,
    pub tags: Vec<Tag>,
    /// The list holds every release published from here on.
    pub complete_from_ms: i64,
    /// The list holds every release (or tag) the repo ever published: the
    /// read came to the end of the pages (#904).
    pub whole: bool,
    /// The newest tag that looks like a release and has none
    /// (`bare_tag`, #1016). Always `None` in a list of tags.
    pub bare: Option<Tag>,
}

impl TagList {
    /// The repo has only ever published prereleases (#904): the list is
    /// whole, holds a release with a version, and each such is a
    /// prerelease. A name with no digit moves (`moving_name`): it says
    /// nothing.
    pub fn only_prereleases(&self) -> bool {
        let mut versions = self.tags.iter().filter(|t| !moving_name(&t.name));
        self.whole && self.tags.iter().any(|t| !moving_name(&t.name)) && versions.all(is_prerelease)
    }
}

/// The text before a version in a tag's name, without a `v`: `v1.2` and
/// `1.2` name one line of releases, `core-v1.2` another.
fn version_line(name: &str) -> &str {
    let at = name.find(|c: char| c.is_ascii_digit());
    let line = &name[..at.unwrap_or(name.len())];
    line.strip_suffix(['v', 'V']).unwrap_or(line)
}

/// The newest of `tags` (by commit time, as GitHub gives them) that looks
/// like a release of the repo and has none (#1016): a repo that made
/// GitHub Releases once and ships by plain tags now (rust-random/rand
/// `0.10.5`). A stable version named like one of `releases`, on no commit
/// a release names, and from `from_ms` on: an older one can have a release
/// the list does not hold. It is never called a release: only "not
/// released" ends at it.
pub fn bare_tag(releases: &[Tag], tags: &[Tag], from_ms: i64) -> Option<Tag> {
    let named: Vec<&Tag> = releases.iter().filter(|t| !moving_name(&t.name)).collect();
    (tags.iter())
        .filter(|t| t.at_ms >= from_ms)
        .filter(|t| version_end(&t.name).is_some() && pre_part(&t.name).is_none())
        .filter(|t| {
            let line = version_line(&t.name);
            named.iter().any(|r| version_line(&r.name) == line)
                && !(releases.iter()).any(|r| r.name == t.name || r.commit_oid == t.commit_oid)
        })
        .max_by_key(|t| t.at_ms)
        .cloned()
}

/// `bare_tag`, as stored: its place on the chain when the chain holds its
/// commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BareTag {
    pub name: String,
    pub at_ms: i64,
    pub seq: Option<i64>,
}

impl BareTag {
    /// Whether it can hold the commit with chain number `seq` that landed
    /// at `landed_ms`: by its place, else by its commit's time. A commit is
    /// made a little before it lands.
    fn may_hold(&self, seq: i64, landed_ms: i64) -> bool {
        const LANDS_WITHIN_MS: i64 = 10 * 60_000;
        match self.seq {
            Some(at) => at >= seq,
            None => self.at_ms + LANDS_WITHIN_MS >= landed_ms,
        }
    }
}

/// A tag as stored, with the newest chain commit it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredTag {
    pub tag: Tag,
    /// It pointed at another commit before, or its name has no digit
    /// (nightly, stable, latest): never "the" release.
    pub moving: bool,
    /// The chain number of the newest chain commit it holds; 0 when it
    /// holds none. `None`: not known (not tried yet, held back by
    /// `PLACES_PER_SYNC`, or not proved). A release published before the
    /// reach (#879) keeps the place it has, and costs no compare for one.
    pub base_seq: Option<i64>,
    /// Only for a stable release in the part of the list read whole, of a
    /// repo whose lines go by branch point (#879,
    /// `release_rhythm::by_version`: a name there is not semver): where it
    /// left the default branch, in the reach and before it (final review
    /// of #979). `None`: not read, and every other release: a repo whose
    /// names are all semver needs none. `base_seq` is never used for the
    /// line: the chain prune removes rows while a release on them is still
    /// in the window.
    pub branch_point: Option<BranchPoint>,
}

/// Where a release left the default branch (#879), for the release
/// rhythm's lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BranchPoint {
    /// The commits of the default branch it holds: the count of the tip's
    /// history less GitHub's `aheadBy` of a compare with the tip. It stays
    /// the same when the tip moves, so a stored one is kept for the
    /// release at the same commit.
    pub commits: i64,
    /// More commits than the branch had at the start of the part of the
    /// list read whole (`history(until:)`): its line started in that part.
    /// `None`: not known, as of the read that stored it.
    pub known: Option<bool>,
}

/// Branch points as a host read them (#879): for each tag asked, in its
/// order, the commits of the default branch it holds (`None`: the tag is
/// gone), and how many of the tip's commits are dated up to the time
/// asked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BranchPoints {
    pub points: Vec<Option<i64>>,
    pub until_commits: i64,
}

/// A tag that has no digit in its name moves (founder, 2026-09-26):
/// version tags always carry one.
pub fn moving_name(name: &str) -> bool {
    !name.bytes().any(|b| b.is_ascii_digit())
}

/// The first release that holds a landed commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Release {
    Tag {
        name: String,
        prerelease: bool,
    },
    /// Checked against a complete list of releases: none holds it yet,
    /// and no plain tag named like one can (`TagState::bare`).
    NotYet,
    /// The repo has no release and no tag.
    NoReleases,
    Unknown,
}

/// What the store knows about a repo's releases.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagState {
    pub source: Option<TagSource>,
    /// The last successful read of the list.
    pub synced_ms: Option<i64>,
    pub complete_from_ms: Option<i64>,
    /// The last read found that the repo has only ever published
    /// prereleases (`TagList::only_prereleases`, #904).
    pub only_prereleases: bool,
    /// The newest tag that looks like a release and has none (#1016).
    pub bare: Option<BareTag>,
}

/// A repo's releases without its prereleases (#904), for the placement
/// among the stable ones. `None`: the list holds no prerelease that can
/// place a change (a moving tag never does: neovim's `nightly`), so the
/// placement is the list's own.
pub fn stable_tags(tags: &[StoredTag]) -> Option<Vec<StoredTag>> {
    (tags.iter().any(|t| t.tag.prerelease && !t.moving))
        .then(|| tags.iter().filter(|t| !t.tag.prerelease).cloned().collect())
}

/// The first release that holds a commit with chain number `seq`, landed
/// at `landed_ms` (GitHub's clock) and whose event gic fetched at
/// `fetched_ms` (gic's clock, as `TagState::synced_ms`). `tags` are the
/// repo's tags, earliest first.
pub fn first_release(
    seq: Option<i64>,
    landed_ms: i64,
    fetched_ms: i64,
    tags: &[StoredTag],
    state: &TagState,
) -> Release {
    release_in(seq, None, landed_ms, fetched_ms, tags, state)
}

/// `first_release`, of the releases placed below `below` only.
fn release_in(
    seq: Option<i64>,
    below: Option<i64>,
    landed_ms: i64,
    fetched_ms: i64,
    tags: &[StoredTag],
    state: &TagState,
) -> Release {
    let Some(synced) = state.synced_ms else {
        return Release::Unknown;
    };
    if state.source == Some(TagSource::None) {
        return Release::NoReleases;
    }
    let Some(seq) = seq else {
        return Release::Unknown;
    };
    // Tags missing from a cut list are older than every listed one: they
    // cannot hold a commit that landed after the cut.
    if state.complete_from_ms.is_none_or(|from| landed_ms < from) {
        return Release::Unknown;
    }
    for t in tags.iter().filter(|t| !t.moving) {
        match t.base_seq {
            Some(base) if base >= seq && below.is_none_or(|b| base < b) => {
                return Release::Tag {
                    name: t.tag.name.clone(),
                    prerelease: t.tag.prerelease,
                };
            }
            Some(_) => {}
            // A tag published before the commit landed cannot hold it.
            None if t.tag.at_ms < landed_ms => {}
            None => return Release::Unknown,
        }
    }
    // A release published after the last read may hold it. Both times
    // are gic's: GitHub's clock can run ahead of this one (review of #472).
    let bare = (state.bare.as_ref()).is_some_and(|t| t.may_hold(seq, landed_ms));
    if fetched_ms > synced || bare {
        Release::Unknown
    } else {
        Release::NotYet
    }
}

/// The time from which a read of releases at `now_ms` lists every
/// release: older ones cannot hold a commit that landed in reach. The
/// read goes on past it for the release rhythm (#879,
/// `release_rhythm::read_enough`).
pub fn tags_from(now_ms: i64) -> i64 {
    now_ms - REACH.as_millis() as i64 - 86_400_000
}

/// What waits to ship on one default branch (NEX-313): the commits on
/// the stored first-parent chain above the newest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unreleased {
    /// The repo has no release and no tag: nothing waits for one.
    NoReleases,
    Known(Waiting),
    Unknown(NotKnown),
}

/// The commits above the newest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Waiting {
    /// The release that holds the most of the chain (`newest_holding`).
    pub tag: String,
    pub prerelease: bool,
    /// Its publish time. `None` for a tag of a repo without releases: a
    /// tag's commit time is not a release time.
    pub released_at_ms: Option<i64>,
    /// First-parent commits above it, up to the tip: each merge counts
    /// once, as each landed row does. They can be older than the window.
    pub commits: u64,
    /// When the oldest of them landed. `None` with no commit, or when that
    /// commit is not stored as a landing.
    pub oldest_landed_ms: Option<i64>,
    /// The read of releases this count comes from.
    pub read_ms: i64,
}

/// Why the count is not known (NEX-313). Each case could give a false
/// number, so none gives one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotKnown {
    /// Releases were never read.
    NotRead,
    /// Nothing landed in reach: gic does not read this branch.
    Quiet,
    /// The newest landing is not on the stored chain: a read of releases
    /// failed after it landed, so the chain stops below the tip.
    Behind,
    /// This release is not placed on the chain yet and may hold more.
    Unplaced(String),
    /// The list of releases is cut: an older one may hold more.
    Cut,
    /// No release in reach holds a commit of the chain: the newest that
    /// does is older than gic reads.
    NoneInReach,
}

impl NotKnown {
    /// The word for agents (`unknown_reason`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::Quiet => "quiet",
            Self::Behind => "behind",
            Self::Unplaced(_) => "unplaced",
            Self::Cut => "cut",
            Self::NoneInReach => "none_in_reach",
        }
    }
}

/// The release that holds the most of the chain: the highest `base_seq`,
/// then the latest published, then the name. Never a moving tag; never by
/// name or date alone: a patch release cut from an older line is newer
/// by date but holds less of the branch.
pub fn newest_holding(tags: &[StoredTag]) -> Option<&StoredTag> {
    tags.iter()
        .filter(|t| !t.moving && t.base_seq.is_some_and(|b| b > 0))
        .max_by(|a, b| {
            (a.base_seq, a.tag.at_ms, &a.tag.name).cmp(&(b.base_seq, b.tag.at_ms, &b.tag.name))
        })
}

/// What waits to ship (NEX-313). `top`: the highest stored chain number;
/// `tip`: the newest landing in reach (`None`: none), as its chain number
/// if it is on the chain and when gic fetched its event (gic's clock, as
/// `TagState::synced_ms`); `oldest_landed_ms`: when the
/// commit numbered one above `newest_holding`'s place landed, if stored.
pub fn unreleased(
    tags: &[StoredTag],
    state: &TagState,
    top: Option<i64>,
    tip: Option<(Option<i64>, i64)>,
    oldest_landed_ms: Option<i64>,
) -> Unreleased {
    let Some(read_ms) = state.synced_ms else {
        return Unreleased::Unknown(NotKnown::NotRead);
    };
    if state.source == Some(TagSource::None) {
        return Unreleased::NoReleases;
    }
    // The newest landing must be on the chain, and the list read after
    // it landed: a release published since the read may hold it, as
    // `first_release` says. A walk below the stored chain (NEX-175) can
    // move the chain to the tip without a read of releases.
    let top = match (tip, top) {
        (None, _) => return Unreleased::Unknown(NotKnown::Quiet),
        (Some((Some(_), fetched)), Some(top)) if fetched <= read_ms => top,
        (Some(_), _) => return Unreleased::Unknown(NotKnown::Behind),
    };
    // An unplaced release, the latest published first: published after
    // the oldest waiting commit landed, it may hold it (as
    // `first_release` says).
    let unplaced = |after: Option<i64>| {
        tags.iter()
            .filter(|t| !t.moving && t.base_seq.is_none())
            // One from before the reach holds no commit of it, and waits
            // for no compare.
            .filter(|t| t.tag.at_ms >= after.unwrap_or_else(|| tags_from(read_ms)))
            .max_by_key(|t| t.tag.at_ms)
            .map(|t| Unreleased::Unknown(NotKnown::Unplaced(t.tag.name.clone())))
    };
    let Some(newest) = newest_holding(tags) else {
        return unplaced(None).unwrap_or(Unreleased::Unknown(NotKnown::NoneInReach));
    };
    let base = newest.base_seq.unwrap_or_default();
    let commits = u64::try_from(top - base).unwrap_or(0);
    let waiting = |oldest_landed_ms| {
        Unreleased::Known(Waiting {
            tag: newest.tag.name.clone(),
            prerelease: newest.tag.prerelease,
            released_at_ms: (state.source == Some(TagSource::Releases)).then_some(newest.tag.at_ms),
            commits,
            oldest_landed_ms,
            read_ms,
        })
    };
    // The newest release holds the tip: no other can hold more.
    if commits == 0 {
        return waiting(None);
    }
    if let Some(u) = unplaced(oldest_landed_ms) {
        return u;
    }
    // A plain tag named like a release may hold some of them (#1016).
    if let Some(bare) = &state.bare
        && oldest_landed_ms.is_none_or(|l| bare.may_hold(base + 1, l))
    {
        return Unreleased::Unknown(NotKnown::Unplaced(bare.name.clone()));
    }
    // A cut list misses releases published before its end: one of them
    // may hold a commit that landed before that end. A release from
    // before the reach (#879) can have no place; the check above leaves
    // out only those published before the oldest waiting commit landed. A
    // waiting commit whose landing is
    // not stored (pruned, or never listed by GitHub) may be in a release
    // the list missed.
    let whole = state
        .complete_from_ms
        .is_some_and(|from| oldest_landed_ms.is_some_and(|l| from <= l));
    // The newest release left the reach, and the commit after it is
    // stored no more: nothing says since when the others wait (#1028).
    if oldest_landed_ms.is_none() && newest.tag.at_ms < tags_from(read_ms) {
        return Unreleased::Unknown(NotKnown::NoneInReach);
    }
    if !whole {
        return Unreleased::Unknown(NotKnown::Cut);
    }
    waiting(oldest_landed_ms)
}

/// One repo's releases, for the summary and the heads between rows
/// (NEX-313).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoReleases {
    pub repo: String,
    pub source: Option<TagSource>,
    /// Its releases that hold a chain commit, never a moving one: a head
    /// goes above the newest row each holds.
    pub placed: Vec<StoredTag>,
    pub unreleased: Unreleased,
    /// The last read of releases failed: the count is as of
    /// `Waiting::read_ms`, and a release published since is missing.
    pub read_failed: bool,
    /// Its newest landing in reach, with the CI on it: agents get a
    /// `branch` record also for a repo with no row in the window.
    pub tip: Option<LandedRow>,
    /// The issues each of `placed` fixed (NEX-426), in its order.
    /// `None`: not read, as the release cannot head a row of the window
    /// (its base is below the window's oldest landing); it says nothing.
    pub fixed: Vec<Option<ReleaseFixes>>,
    /// How often the repo releases (#669), from the same stored list.
    pub rhythm: crate::release_rhythm::Rhythm,
}

/// Where each release goes among the rows shown (NEX-313): above the
/// newest row it holds, below the row of its repo shown before, which it
/// does not hold. Rows are newest first, so per repo the places only go
/// down; a row off the stored chain places nothing. A release that holds
/// the first row of its repo shown heads it only when it sits on that
/// row: else its place is among rows not shown. One rule for the TUI's
/// release heads and `gic landed`'s `release` records (#614).
pub struct Heads<'a> {
    /// Per repo: its index in the facts, its releases newest place first
    /// (with their index), the next to place, and the place of the last
    /// row shown.
    repos: std::collections::HashMap<&'a str, HeadsOf>,
}

struct HeadsOf {
    at: usize,
    order: Vec<(i64, usize)>,
    next: usize,
    above: Option<i64>,
}

impl<'a> Heads<'a> {
    pub fn new(feed: &'a Feed) -> Self {
        let releases = feed.facts.as_ref().map_or(&[][..], |w| &w.releases[..]);
        let repos = releases
            .iter()
            .enumerate()
            .filter(|(_, r)| !r.placed.is_empty())
            .map(|(at, r)| {
                let mut order: Vec<(i64, usize)> = r
                    .placed
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| Some((t.base_seq?, i)))
                    .collect();
                // Newest place first; at one place, the latest published.
                order.sort_by(|a, b| {
                    b.0.cmp(&a.0)
                        .then(r.placed[b.1].tag.at_ms.cmp(&r.placed[a.1].tag.at_ms))
                });
                (
                    r.repo.as_str(),
                    HeadsOf {
                        at,
                        order,
                        next: 0,
                        above: None,
                    },
                )
            })
            .collect();
        Self { repos }
    }

    /// The heads that go right above `r`, the next row shown: `head` gets
    /// each as its repo's index in `WindowFacts::releases` and its index
    /// in that repo's `placed`.
    pub fn before(&mut self, r: &LandedRow, mut head: impl FnMut(usize, usize)) {
        let (Some(seq), Some(repo)) = (r.seq, self.repos.get_mut(r.repo.as_str())) else {
            return;
        };
        while let Some(&(base, i)) = repo.order.get(repo.next) {
            let shown_above = match repo.above {
                Some(above) => base < above,
                None => base == seq,
            };
            if base < seq {
                break;
            }
            if shown_above {
                head(repo.at, i);
            }
            repo.next += 1;
        }
        repo.above = Some(seq);
    }
}

/// The issues one release fixed (NEX-426, `docs/specs/issues.md`,
/// "Issues per release"): those the PRs of its own commits close, from
/// the stored closing links only.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReleaseFixes {
    /// `owner/name` and number, each once, the newest commit's first.
    pub issues: Vec<(String, u64)>,
    /// The list is the whole answer: every chain commit up to its base is
    /// stored with a landing, a known PR link and a known first release;
    /// a release published before it holds a chain commit, so commits
    /// older than the chain are not its own; and each PR's closing links
    /// are stored for its last update with no more issues than read.
    pub whole: bool,
}

/// One commit of the stored chain for `release_fixes`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChainCommit {
    pub seq: i64,
    /// Its PR link. `None`: its landing is not stored.
    pub pr: Option<PrLink>,
    /// Where its change stands, by the rows' rule (#662). `None`: its
    /// landing is not stored.
    pub placed: Option<Placement>,
}

impl ChainCommit {
    /// `landing`: its PR link and the landing's times (GitHub's, gic's).
    pub fn new(
        oid: &str,
        seq: i64,
        landing: Option<(PrLink, i64, i64)>,
        tags: &[StoredTag],
        state: &TagState,
        reverts: &RepoReverts,
    ) -> Self {
        Self {
            seq,
            pr: landing.map(|l| l.0),
            placed: landing.map(|(_, landed_ms, fetched_ms)| {
                reverts
                    .place(oid, Some(seq), landed_ms, fetched_ms, tags, state)
                    .placement()
            }),
        }
    }
}

/// The PRs of the chain commits whose first release is one of `placed`
/// (NEX-426): the only PRs whose closing links `release_fixes` reads.
pub fn release_prs(placed: &[StoredTag], chain: &[ChainCommit]) -> std::collections::BTreeSet<u64> {
    chain
        .iter()
        .filter_map(|c| match (&c.placed, c.pr) {
            (Some(Placement::Release(Release::Tag { name, .. })), Some(PrLink::Pr(n)))
                if placed.iter().any(|p| p.tag.name == *name) =>
            {
                Some(n)
            }
            _ => None,
        })
        .collect()
}

/// The issues each release in `placed` fixed (NEX-426). `chain`: the
/// stored first-parent chain, newest first; `closes`: each PR's issues;
/// `read`: the PRs whose closing links are stored whole for their last
/// update. A release's own commits are those whose first release
/// (`Placement`, the rows' rule) is it, wherever they sit on the chain: a
/// patch release published later can tag an older commit. A change
/// reverted before its release is no release's own (#662).
pub fn release_fixes(
    placed: &[StoredTag],
    tags: &[StoredTag],
    chain: &[ChainCommit],
    closes: &std::collections::HashMap<u64, Vec<(String, u64)>>,
    read: &std::collections::HashSet<u64>,
) -> Vec<ReleaseFixes> {
    placed
        .iter()
        .map(|p| {
            let Some(base) = p.base_seq else {
                return ReleaseFixes::default();
            };
            // Commits older than the stored chain: a release published
            // before this one that holds the chain's lowest row holds them
            // too, and the first release goes by publish order. Else they
            // may be this release's, and they are not stored. The lowest
            // row is the oldest landing, not 1: the prune drops the rows
            // below it (#613).
            let Some(bottom) = chain.iter().map(|c| c.seq).min() else {
                return ReleaseFixes::default();
            };
            let at = tags.iter().position(|t| t.tag.name == p.tag.name);
            // The highest commit a release published before this one holds:
            // none at or below it is this release's own.
            let older_base = at.and_then(|at| {
                tags[..at]
                    .iter()
                    .filter(|t| !t.moving)
                    .filter_map(|t| t.base_seq)
                    .max()
            });
            let older_held = older_base.is_some_and(|b| b >= bottom);
            let mut out = ReleaseFixes {
                issues: Vec::new(),
                whole: older_held,
            };
            let mut held = 0;
            for c in chain {
                let seq = c.seq;
                // Only a commit this release holds, and no release before
                // it holds, can be its own (#613: a chain commit with no
                // stored landing under the release before).
                held += usize::from(seq <= base);
                let mine_maybe = seq <= base && older_base.is_none_or(|b| seq > b);
                // A reverted change (or one whose revert is not known) can be
                // this release's own, also when one published before holds
                // it with its revert.
                let reverted_maybe = seq <= base
                    && matches!(
                        c.placed,
                        Some(
                            Placement::RevertReverted
                                | Placement::RevertUndoneNotKnown
                                | Placement::RevertReleaseNotKnown
                                | Placement::RevertNotKnown
                        )
                    );
                match &c.placed {
                    Some(Placement::Release(Release::Tag { name, .. })) if *name == p.tag.name => {}
                    Some(Placement::Release(Release::Tag { .. }) | Placement::Reverted) => {
                        continue;
                    }
                    // No landing stored, or its place not known.
                    _ => {
                        out.whole &= !mine_maybe && !reverted_maybe;
                        continue;
                    }
                }
                match c.pr {
                    Some(PrLink::Pr(n)) => {
                        out.whole &= read.contains(&n);
                        for i in closes.get(&n).into_iter().flatten() {
                            if !out
                                .issues
                                .iter()
                                .any(|(r, k)| *k == i.1 && r.eq_ignore_ascii_case(&i.0))
                            {
                                out.issues.push(i.clone());
                            }
                        }
                    }
                    Some(PrLink::None) => {}
                    Some(PrLink::Unknown) | None => out.whole = false,
                }
            }
            // A gap in the stored chain, or a chain cut below the base: a
            // commit this release holds is not stored.
            if held != usize::try_from(base - bottom + 1).unwrap_or(usize::MAX) {
                out.whole = false;
            }
            out
        })
        .collect()
}

/// How long after `landed_ms` the release `name` of `tags` was published
/// (NEX-313): only for a GitHub Release, and never below 0.
pub fn released_after(
    release: &Release,
    landed_ms: i64,
    tags: &[StoredTag],
    state: &TagState,
) -> Option<i64> {
    let Release::Tag { name, .. } = release else {
        return None;
    };
    if state.source != Some(TagSource::Releases) {
        return None;
    }
    let t = tags.iter().find(|t| t.tag.name == *name)?;
    (t.tag.at_ms >= landed_ms).then(|| t.tag.at_ms - landed_ms)
}

/// The first parents whose message a sync read (#662): also those no event
/// landed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChainReverts {
    /// Each commit, and the commit it reverts.
    pub read: Vec<(String, RevertRead)>,
    /// A stored chain commit that the host's repo does not have any more:
    /// it stays unread and is not asked again.
    pub gone: Option<String>,
}

/// How to bring the stored chain up to a chain read from the tip.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChainUpdate {
    /// Drop every stored row first: the read does not meet the stored
    /// chain. Every tag's place goes with it.
    pub reset: bool,
    /// Drop rows numbered above this: a force push replaced them. Tags
    /// placed above it lose their place.
    pub cut_above: Option<i64>,
    /// New rows, `(oid, number)`.
    pub rows: Vec<(String, i64)>,
}

/// Number the commits of `read` (first parents from the tip) above the
/// stored chain. `stored`: oid to number; `top`: the highest number. A
/// read that meets no stored commit replaces the chain.
pub fn extend_chain(
    stored: &HashMap<String, i64>,
    top: Option<i64>,
    read: &[MainCommit],
) -> ChainUpdate {
    let meet = read
        .iter()
        .enumerate()
        .find_map(|(i, c)| stored.get(&c.oid).map(|s| (i, *s)));
    let (new, base, reset) = match meet {
        Some((i, s)) => (&read[..i], s, false),
        None => (read, 0, !stored.is_empty()),
    };
    let n = new.len() as i64;
    ChainUpdate {
        reset,
        cut_above: meet.and_then(|(_, s)| (top.is_some_and(|t| t > s)).then_some(s)),
        rows: new
            .iter()
            .enumerate()
            .map(|(j, c)| (c.oid.clone(), base + n - j as i64))
            .collect(),
    }
}

/// The UTC day of `ms` as `YYYY-MM-DD`, and its first millisecond.
pub fn utc_day(ms: i64) -> (String, i64) {
    let days = ms.div_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    (format!("{y:04}-{m:02}-{d:02}"), days * 86_400_000)
}

/// Store the name and the visibility that the host gives a repo now, and
/// search for it by that name from here on.
async fn learn_name(
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    work: &mut LandedWork,
    now: Option<RepoNow>,
    started_ms: i64,
) -> crate::Result<()> {
    let Some(now) = now else {
        return Ok(());
    };
    work.full_name.clone_from(&now.full_name);
    cache.record_repo_now(repo_db_id, now, started_ms).await
}

/// The default branch's history, read page by page from its tip.
struct Reader {
    repo: Option<RepoNow>,
    branch: String,
    tip: String,
    history: Vec<MainCommit>,
    next: Option<String>,
    pages: usize,
}

impl Reader {
    async fn start<P: crate::provider::Provider>(
        provider: &P,
        node_id: &str,
    ) -> crate::Result<Self> {
        let page = provider.main_history(node_id, None).await?;
        Ok(Self {
            repo: page.repo,
            branch: page.branch,
            tip: page.tip,
            history: page.commits,
            next: page.next,
            pages: 1,
        })
    }

    /// Read the next, older page. `false`: the history ended, or the page
    /// cap came first.
    async fn more<P: crate::provider::Provider>(
        &mut self,
        provider: &P,
        node_id: &str,
        host: &str,
    ) -> crate::Result<bool> {
        let Some(next) = self.next.clone() else {
            return Ok(false);
        };
        if self.pages == MAX_HISTORY_PAGES {
            return Ok(false);
        }
        let mut page = provider.main_history(node_id, Some(next)).await?;
        if page.tip != self.tip {
            return Err(crate::Error::Host {
                host: host.to_owned(),
                message: "the default branch moved during the sync; trying again later".into(),
            });
        }
        self.history.append(&mut page.commits);
        self.next = page.next;
        self.pages += 1;
        Ok(true)
    }

    fn chain(&self) -> Vec<MainCommit> {
        first_parents(&self.tip, &self.history)
    }
}

/// Sync what landed in one repo: map new landing events to commits, find
/// their PRs, read the Actions runs on the branch, and the releases that
/// hold its commits. Nothing is stored on an error; the caller records the
/// failure. A failed read of releases is recorded on its own, and the rest
/// is stored.
pub async fn sync_repo<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    now_ms: i64,
) -> crate::Result<RepoLanded> {
    let landings = read_landings(provider, cache, repo_db_id, now_ms).await?;
    read_facts(provider, landings).await
}

/// The first part of a repo's landed read: its new landings and their
/// PRs. What belongs to them (runs, releases, sizes) is most of a first
/// read of a busy repo, minutes of it, so the world sync stores the
/// landings of every new repo before (`early`, #1009).
pub(crate) struct Landings {
    /// When the read started: its time for the store.
    pub(crate) now_ms: i64,
    host: String,
    work: LandedWork,
    out: RepoLanded,
    /// The walk from the tip, which the releases go on with.
    reader: Option<Reader>,
    /// The chain of a walk from the tip that left events behind.
    cut_chain: Option<Vec<MainCommit>>,
    deep: Option<Below>,
    steps: Steps,
    /// Nothing landed in reach: there is no second part.
    quiet: bool,
}

impl Landings {
    /// Whether the second part waits for the landings of the other new
    /// repos: of a repo with landings whose read was never whole. A quiet
    /// repo has no second part.
    pub(crate) fn waits(&self) -> bool {
        !self.quiet && !self.work.synced_before
    }

    /// The new landings alone, to store before the second part is read.
    /// Everything else stays not known, and the repo not synced
    /// (`Cache::record_early_landings`). An event the walk left behind
    /// stays unmapped until the whole read is stored.
    pub(crate) fn early(&self) -> Option<RepoLanded> {
        let mut early = RepoLanded::nothing(self.out.repo_db_id);
        early.branch = self.out.branch.clone();
        early.commits = self.out.commits.clone();
        early.missed = self.out.missed.clone();
        early.events = (self.out.events.iter())
            .filter(|(_, state)| *state != EventState::Unreached)
            .cloned()
            .collect();
        (!self.quiet && !early.commits.is_empty()).then_some(early)
    }
}

/// How long each step of one repo's landed read took, for the debug log
/// (NEX-338): a quiet world sync took 45 s, and the log did not say why.
#[derive(Debug, Default)]
pub(crate) struct Steps {
    done: Vec<(&'static str, u64)>,
    at: Option<std::time::Instant>,
}

impl Steps {
    /// End the step that ran since the last mark, named `name`.
    pub(crate) fn mark(&mut self, name: &'static str) {
        let now = std::time::Instant::now();
        let since = self.at.unwrap_or(now);
        self.done
            .push((name, now.duration_since(since).as_millis() as u64));
        self.at = Some(now);
    }

    /// Start timing.
    pub(crate) fn start(&mut self) {
        self.at = Some(std::time::Instant::now());
    }

    pub(crate) fn total(&self) -> u64 {
        self.done.iter().map(|(_, ms)| ms).sum()
    }
}

impl std::fmt::Display for Steps {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, (name, ms)) in self.done.iter().filter(|(_, ms)| *ms > 0).enumerate() {
            if i > 0 {
                f.write_str(" ")?;
            }
            write!(f, "{name}={ms}")?;
        }
        Ok(())
    }
}

/// `Landings`, from the events stored.
pub(crate) async fn read_landings<P: crate::provider::Provider>(
    provider: &P,
    cache: &crate::cache::Cache,
    repo_db_id: u64,
    now_ms: i64,
) -> crate::Result<Landings> {
    let mut steps = Steps::default();
    steps.start();
    let from = now_ms - REACH.as_millis() as i64;
    let mut work = cache.landed_work(repo_db_id, from, now_ms).await?;
    steps.mark("work");
    let host = cache.account().host.to_string();
    let on = |branch: &str| {
        let r = format!("refs/heads/{branch}");
        work.unmapped
            .iter()
            .filter(|e| e.git_ref == r)
            .cloned()
            .collect::<Vec<_>>()
    };
    let needs_history = match &work.branch {
        Some(b) => !on(b).is_empty(),
        None => !work.unmapped.is_empty(),
    };
    // #987: or landings the chain held until a walk stopped at the cap.
    let needs_deep =
        work.frontier.is_some() && !(work.unreached.is_empty() && work.off_chain.is_empty());
    let mut out = RepoLanded {
        branch: work.branch.clone(),
        // The history or the landings in reach move on from the tip that
        // a quiet sync read (#908).
        tip: TipRead::Clear,
        ..RepoLanded::nothing(repo_db_id)
    };
    // No landing in reach waits below it: rows above it need not stay.
    if work.frontier.is_some() && !needs_deep {
        out.frontier = Frontier::Clear;
    }
    // Nothing landed in reach: record the sync, so the view knows this
    // repo is read and not waiting. #908: no walk tells the default
    // branch, so read its tip: the branch and how old its tip is, the
    // reason its CI is not known. Read it again each `TIP_REFRESH`: a
    // renamed default branch is then stored, and the next sync walks
    // the pushes to it. A failed read fails the sync, as any other read
    // here does. An empty repo has no branch to store: it is read at
    // each quiet sync.
    if !needs_history && !needs_deep && !work.active {
        out.tip = TipRead::Keep;
        let refresh = TIP_REFRESH.as_millis() as i64;
        if work.tip_read_ms.is_none_or(|at| now_ms - at >= refresh) {
            out.tip = match provider.default_tip(&work.node_id).await? {
                Some(tip) => {
                    learn_name(cache, repo_db_id, &mut work, tip.repo, now_ms).await?;
                    out.branch = Some(tip.branch);
                    TipRead::Quiet(tip.committed_at_ms)
                }
                None => TipRead::Clear,
            };
        }
        steps.mark("tip");
        return Ok(Landings {
            now_ms,
            host,
            work,
            out,
            reader: None,
            cut_chain: None,
            deep: None,
            steps,
            quiet: true,
        });
    }
    let mut reader = None;
    let mut pages = 0;
    // The chain of a walk from the tip that left events behind.
    let mut cut_chain = None;
    if needs_history {
        let mut r = Reader::start(provider, &work.node_id).await?;
        let events = on(&r.branch);
        learn_name(cache, repo_db_id, &mut work, r.repo.take(), now_ms).await?;
        let (m, chain) = loop {
            let chain = r.chain();
            let m = landings(&chain, &events, r.next.is_none());
            if m.cut.is_empty() || !r.more(provider, &work.node_id, &host).await? {
                break (m, chain);
            }
        };
        steps.mark("walk");
        out.reverts.read.extend(reverts_in(&chain));
        let by: HashMap<&str, &MainCommit> = chain.iter().map(|c| (c.oid.as_str(), c)).collect();
        let cut: HashSet<&str> = m.cut.iter().map(String::as_str).collect();
        let landed: Vec<&Landing> = m
            .landings
            .iter()
            .filter(|l| !cut.contains(l.event_key.as_str()))
            .collect();
        let prs = if landed.is_empty() {
            HashMap::new()
        } else {
            let times = || landed.iter().map(|l| l.landed_at_ms);
            let oldest = times().min().unwrap_or(now_ms);
            let newest = times().max().unwrap_or(now_ms);
            let oids: Vec<&str> = landed.iter().map(|l| l.oid.as_str()).collect();
            if newest < now_ms - SEARCHED_AFTER.as_millis() as i64 {
                links_between(provider, &work, &r.branch, &oids, (oldest, newest)).await?
            } else {
                links_since(provider, &work.node_id, &r.branch, &oids, oldest).await?
            }
        };
        steps.mark("links");
        for l in landed {
            out.commits.push(landed_commit(l, by[l.oid.as_str()], &prs));
        }
        out.events
            .extend(m.done.into_iter().map(|k| (k, EventState::Done)));
        out.events
            .extend(m.gone.into_iter().map(|k| (k, EventState::Gone)));
        // NEX-175: a later sync reads on from where this walk stopped. The
        // stored chain may end above it (pruned to the oldest landing):
        // it goes on under, so the frontier is one of its rows.
        if !m.cut.is_empty() {
            out.frontier = frontier(&chain, &events, &m.cut).map_or(Frontier::Keep, Frontier::Set);
            out.chain_below = under(&work.chain, &chain);
            cut_chain = Some(chain.clone());
        } else {
            // NEX-379: the stored chain was pruned to the oldest landing an
            // earlier sync knew, and older events arrive later. It goes on
            // under down to the oldest landing below it, so each is a row.
            let landed: HashSet<&str> = work
                .landed_oids
                .iter()
                .chain(out.commits.iter().map(|c| &c.oid))
                .map(String::as_str)
                .collect();
            out.chain_below = under(&work.chain, &chain).and_then(|mut b| {
                let last = b.rows.iter().rposition(|o| landed.contains(o.as_str()))?;
                b.rows.truncate(last + 1);
                Some(b)
            });
        }
        out.events
            .extend(m.cut.into_iter().map(|k| (k, EventState::Unreached)));
        out.branch = Some(r.branch.clone());
        pages = r.pages;
        reader = Some(r);
    }
    // NEX-175: read on below the frontier with the pages left. A walk from
    // the tip that left events behind used every page.
    let mut deep = None;
    if let (true, Some(from), Some(branch)) = (needs_deep, &work.frontier, &out.branch)
        && out.frontier == Frontier::Keep
        && pages < MAX_HISTORY_PAGES
    {
        match below(provider, &work, from, branch, MAX_HISTORY_PAGES - pages).await {
            Ok(b) => {
                if !b.commits.is_empty() && reader.is_none() {
                    // Releases then read from the tip, which shows whether a
                    // force push replaced the frontier.
                    reader = Some(Reader::start(provider, &work.node_id).await?);
                }
                out.commits.extend(b.commits.iter().cloned());
                out.reverts.read.extend(b.reverts.iter().cloned());
                deep = Some(b);
            }
            Err(e) if e.stops_all() => return Err(e),
            // #987: an old page that always fails must not hold back the new
            // landings. The frontier stays: the next sync reads there again,
            // and what is below it stays "not known".
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "history below the chain of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
        steps.mark("below");
    }
    if let (Some(missed), Some(branch)) = (&work.missed, &out.branch) {
        match missed_merges(provider, repo_db_id, &work, branch, missed).await {
            Ok((read, commits)) => {
                out.events
                    .extend((read.events.iter()).map(|e| (e.key.clone(), EventState::Done)));
                out.commits.extend(commits);
                out.missed = read;
            }
            Err(e) if e.stops_all() => return Err(e),
            // They are asked for again at the next sync.
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "merges with no event in repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
        steps.mark("missed");
    }
    Ok(Landings {
        now_ms,
        host,
        work,
        out,
        reader,
        cut_chain,
        deep,
        steps,
        quiet: false,
    })
}

/// The second part of a repo's landed read: what belongs to its landings.
pub(crate) async fn read_facts<P: crate::provider::Provider>(
    provider: &P,
    landings: Landings,
) -> crate::Result<RepoLanded> {
    let mut steps = Steps::default();
    let repo = landings.out.repo_db_id;
    steps.done.clone_from(&landings.steps.done);
    let result = read_facts_steps(provider, landings, &mut steps).await;
    tracing::debug!(repo, ms = steps.total(), steps = %steps, "landed read");
    result
}

async fn read_facts_steps<P: crate::provider::Provider>(
    provider: &P,
    landings: Landings,
    steps: &mut Steps,
) -> crate::Result<RepoLanded> {
    let Landings {
        now_ms,
        host,
        work,
        mut out,
        reader,
        cut_chain,
        mut deep,
        quiet,
        ..
    } = landings;
    if quiet {
        return Ok(out);
    }
    steps.start();
    let repo_db_id = out.repo_db_id;
    let from = now_ms - REACH.as_millis() as i64;
    let mut answered = RunFacts::default();
    if let Some(branch) = out.branch.clone()
        && (work.active || !out.commits.is_empty())
    {
        let (day, day_ms) = utc_day(from);
        // A whole read after now (a clock step) is none.
        let lately = work
            .runs_full_ms
            .is_some_and(|at| (0..RERUN_EVERY.as_millis() as i64).contains(&(now_ms - at)));
        let reread = work.runs_unsettled && !lately;
        let due = !out.commits.is_empty()
            || work
                .tags_attempt_ms
                .is_none_or(|at| now_ms - at >= TAGS_EVERY.as_millis() as i64);
        let mut whole = true;
        for (event, etag, since) in [
            ("push", &work.push_etag, work.push_since_ms),
            ("merge_group", &work.queue_etag, work.queue_since_ms),
        ] {
            // A repo with no merge queue (#725): its list was read and holds
            // no run in reach. Asked after a landing, again when the
            // landing's runs have appeared, and with the releases.
            if event == "merge_group"
                && since.is_some()
                && !work.queue_runs
                && !(reread || due || work.queue_after_ms.is_some_and(|at| now_ms >= at))
            {
                continue;
            }
            let etag = if reread { &None } else { etag };
            // Not in a whole read (#725).
            let stored = (etag.as_ref().and(since)).map(|since| (&work.run_states, since));
            let day = (day.as_str(), day_ms);
            let read = read_runs(provider, repo_db_id, event, &branch, day, etag, stored).await?;
            *(if event == "push" {
                &mut answered.push_answered
            } else {
                &mut answered.queue_answered
            }) = true;
            if let Some((runs, read, full)) = read {
                whole &= full;
                out.runs.extend(runs);
                *(if event == "push" {
                    &mut out.push
                } else {
                    &mut out.queue
                }) = Some(read);
            }
        }
        out.runs_full = whole && out.push.is_some() && out.queue.is_some();
        steps.mark("runs");
        if due {
            match releases(
                provider,
                repo_db_id,
                &work,
                &out.commits,
                reader,
                now_ms,
                &host,
            )
            .await
            {
                Ok(ReleasesPlaced {
                    chain,
                    read,
                    reverts,
                    cut,
                }) => {
                    out.reverts.read.extend(reverts);
                    // The chain no longer holds where the walk below began:
                    // a force push replaced it. What it found is not the
                    // branch's.
                    let moved = |from: &str| {
                        chain.reset
                            || chain
                                .cut_above
                                .is_some_and(|c| work.chain.get(from).is_none_or(|s| *s > c))
                    };
                    if let Some(b) = deep.take_if(|b| moved(&b.from)) {
                        let gone: HashSet<&str> =
                            b.commits.iter().map(|c| c.oid.as_str()).collect();
                        out.commits.retain(|c| !gone.contains(c.oid.as_str()));
                        out.frontier = Frontier::Clear;
                    }
                    // #987: the page cap stopped the read above landings the
                    // chain held before. Later syncs read on below it, as
                    // for events a walk left behind.
                    if let Some(last) = cut
                        && !matches!(out.frontier, Frontier::Set(_))
                    {
                        out.frontier = Frontier::Set(last);
                    }
                    out.chain = Some(chain);
                    out.releases = Some(read);
                    steps.mark("releases");
                }
                Err(e) if e.stops_all() => return Err(e),
                Err(e) => {
                    tracing::warn!(
                        code = e.code().as_str(),
                        "releases of repo {repo_db_id}: {}",
                        e.log_text()
                    );
                    out.releases = Some(ReleasesRead::Failed(e.to_string()));
                    // Unchecked against the tip: what the walk below found
                    // waits for the next sync.
                    if let Some(b) = deep.take() {
                        let found: HashSet<&str> =
                            b.commits.iter().map(|c| c.oid.as_str()).collect();
                        out.commits.retain(|c| !found.contains(c.oid.as_str()));
                    }
                }
            }
        }
    }
    // NEX-175: without the chain from releases, the walk's own chain makes
    // the frontier a chain row.
    if out.chain.is_none()
        && let Some(chain) = &cut_chain
    {
        out.chain = Some(extend_chain(&work.chain, work.chain_top, chain));
    }
    if let Some(b) = deep {
        out.events.extend(b.events);
        out.frontier = b.frontier;
        // Both reads go on under the same lowest row, down one line: the
        // longer holds the other.
        if b.chain_below.as_ref().map_or(0, |c| c.rows.len())
            > out.chain_below.as_ref().map_or(0, |c| c.rows.len())
        {
            out.chain_below = b.chain_below;
        }
    }
    // #662: a chain stored before step 90 holds commits whose message was
    // not read and that no event landed: each reads as a gap until then.
    // One page a sync, from the highest down.
    if let Some(from) = work.chain_unread.as_deref()
        && !out.reverts.read.iter().any(|(oid, _)| oid == from)
    {
        match provider.history_from(&work.node_id, from, None).await {
            Ok(page) => {
                let read = page.map_or(Vec::new(), |p| p.commits);
                let read = first_parents(from, &read);
                if read.is_empty() {
                    out.reverts.gone = Some(from.to_owned());
                }
                out.reverts.read.extend(reverts_in(&read));
            }
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "unread commits of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
        steps.mark("unread");
    }
    // Rule 121: the host may have closed the PR since.
    if !work.links_due.is_empty()
        && let Some(branch) = out.branch.as_deref()
    {
        match provider
            .commit_prs(&work.node_id, branch, &work.links_due)
            .await
        {
            Ok(links) => out.links = links,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "PRs of landings in repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
    }
    // The size of each merged PR, new landings first. The merged
    // lists do not carry it (up to 2 s more a page, NEX-162), and most
    // landed PRs are not in the PR list's cache.
    let mut seen = HashSet::new();
    let numbers: Vec<u64> = out
        .commits
        .iter()
        .filter_map(|c| match c.pr {
            PrLink::Pr(n) => Some(n),
            _ => None,
        })
        .chain(work.no_size.iter().copied())
        .filter(|n| seen.insert(*n))
        .take(SIZES_PER_SYNC)
        .collect();
    steps.mark("rest");
    if !numbers.is_empty() {
        match provider.merged_pr_sizes(&work.node_id, &numbers).await {
            Ok(sizes) => out.sizes = sizes,
            Err(e) if e.stops_all() => return Err(e),
            // The sizes stay unknown; the next sync asks again.
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "PR sizes of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
    }
    steps.mark("sizes");
    out.closes = closes(provider, repo_db_id, &work, &out.commits, now_ms).await?;
    steps.mark("closes");
    out.run_facts = RunFacts {
        push_answered: answered.push_answered,
        queue_answered: answered.queue_answered,
        ..run_facts(provider, repo_db_id, &work).await?
    };
    steps.mark("facts");
    out.rollups = rollups(provider, repo_db_id, &work, &out.commits, &out.runs, now_ms).await?;
    steps.mark("rollups");
    Ok(out)
}

/// The issues merged PRs close (#613), for Landed's release heads and its
/// `closes #n`: the due PRs a placed release holds first, then the PRs of
/// this sync's new landings, then the other due PRs, newest first; at
/// most `CLOSES_PER_SYNC`. Not read while the token's GraphQL budget is
/// under its reserve: they wait for a later sync. A failed read stores
/// nothing, and its PRs stay due; a rate limit or a refused token fails
/// the sync, as every read here does. An organization that keeps data
/// from the token fails no sync (NEX-400): the landings, runs and tags
/// read before stay.
async fn closes<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    work: &LandedWork,
    new: &[LandedCommit],
    now_ms: i64,
) -> crate::Result<ClosesRead> {
    let due = |released: bool| {
        work.closes_due
            .iter()
            .filter(move |(_, r)| *r == released)
            .map(|(n, _)| *n)
    };
    let landed = new.iter().filter_map(|c| match c.pr {
        PrLink::Pr(n) => Some(n),
        _ => None,
    });
    let mut seen = HashSet::new();
    let numbers: Vec<u64> = due(true)
        .chain(landed)
        .chain(due(false))
        .filter(|n| seen.insert(*n))
        .take(CLOSES_PER_SYNC)
        .collect();
    if numbers.is_empty() {
        return Ok(ClosesRead::default());
    }
    if provider
        .graphql_budget()
        .is_some_and(|b| !b.allows_background(now_ms))
    {
        tracing::info!("closing links of repo {repo_db_id} not read: the GraphQL budget is low");
        return Ok(ClosesRead::default());
    }
    match provider.merged_pr_closes(&work.node_id, &numbers).await {
        Ok(read) => Ok(read),
        Err(e) if e.stops_all() => Err(e),
        Err(e) => {
            tracing::warn!(
                code = e.code().as_str(),
                "closing links of repo {repo_db_id}: {}",
                e.log_text()
            );
            Ok(ClosesRead::default())
        }
    }
}

/// GitHub's rollup of the landings that are due, and the failed checks of
/// those that failed (NEX-333): new landings first, then landings whose
/// runs changed in this sync, so the rollup agrees with the runs read
/// with it. The runs list holds only push and merge-queue workflows:
/// other CI apps and commit statuses are only in the rollup. A failed
/// read keeps what is stored, and its commits wait for the next sync.
async fn rollups<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    work: &LandedWork,
    new: &[LandedCommit],
    runs: &[WorkflowRun],
    now_ms: i64,
) -> crate::Result<RollupsRead> {
    let mut out = RollupsRead::default();
    let landed: HashSet<&str> = work.landed_oids.iter().map(String::as_str).collect();
    let changed = runs
        .iter()
        .filter(|r| work.run_states.get(&r.run_id) != Some(&RunState::of(r)))
        .map(|r| r.head_sha.as_str())
        .filter(|oid| landed.contains(oid));
    let mut seen = HashSet::new();
    let oids: Vec<String> = new
        .iter()
        .map(|c| c.oid.as_str())
        .chain(changed)
        .chain(work.rollup_due.iter().map(String::as_str))
        .filter(|o| seen.insert(*o))
        .take(ROLLUPS_PER_SYNC)
        .map(str::to_owned)
        .collect();
    if !oids.is_empty() {
        match provider.commit_rollups(&work.node_id, &oids).await {
            Ok(states) => out.states = states,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "rollups of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
    }
    // Names with every failure read: a check can fail later under the
    // same state (review of #497). Those past the cap, or of a read that
    // failed, are read in the next syncs: `checks_due` with no stored
    // names, else `rollup_due`, as the stored read stays (#987).
    // #905: then the landings after a check's red whose passed checks
    // are not read, in what is left of the cap.
    let mut seen = HashSet::new();
    let failing: Vec<String> = out
        .states
        .iter()
        .filter(|r| Rollup::of(true, r.state.as_deref()) == Rollup::Failure)
        .map(|r| r.oid.as_str())
        .chain(work.checks_due.iter().map(String::as_str))
        .chain(work.passed_due.iter().map(String::as_str))
        .filter(|o| seen.insert(*o))
        .take(CHECKS_PER_SYNC)
        .map(str::to_owned)
        .collect();
    // The names wait while the budget is low: up to 20 points a sync. Not
    // the states above, 1 point for 100 commits: no view would say that
    // they are old (#1018).
    let low = (provider.graphql_budget()).is_some_and(|b| !b.allows_background(now_ms));
    if low && !failing.is_empty() {
        tracing::info!("failed checks of repo {repo_db_id} not read: the GraphQL budget is low");
    } else if !failing.is_empty() {
        match provider.rollup_contexts(&work.node_id, &failing).await {
            Ok(found) => {
                out.checks = found
                    .into_iter()
                    .map(|(oid, contexts)| RollupChecks::of(oid, &contexts))
                    .collect();
            }
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "failed checks of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
    }
    // Rule 120: whether the others failed or were only cancelled. One
    // request counts the checks of 100 commits, the names take 20.
    let named: HashSet<&str> = out.checks.iter().map(|c| c.oid.as_str()).collect();
    let mut seen = HashSet::new();
    let unnamed: Vec<String> = out
        .states
        .iter()
        .filter(|r| Rollup::of(true, r.state.as_deref()) == Rollup::Failure)
        .map(|r| r.oid.as_str())
        .chain(work.counts_due.iter().map(String::as_str))
        .filter(|o| !named.contains(o) && seen.insert(*o))
        .take(ROLLUPS_PER_SYNC)
        .map(str::to_owned)
        .collect();
    if !unnamed.is_empty() {
        match provider.rollup_counts(&work.node_id, &unnamed).await {
            Ok(counts) => out.counts = counts,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => tracing::warn!(
                code = e.code().as_str(),
                "check counts of repo {repo_db_id}: {}",
                e.log_text()
            ),
        }
    }
    Ok(out)
}

/// How each due re-run's earlier attempt ended, and how many jobs each
/// due cancelled run ran (NEX-335). The runs list says neither: a re-run
/// that passed showed as a plain pass, and a helper workflow cancelled
/// before it started made a green landing "cancelled". A failed read
/// leaves the rest for the next sync.
async fn run_facts<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    work: &LandedWork,
) -> crate::Result<RunFacts> {
    let mut facts = RunFacts::default();
    for &(run_id, attempt) in work.earlier_due.iter().take(RUN_FACTS_PER_SYNC) {
        let failed = match provider.run_attempt(repo_db_id, run_id, attempt - 1).await {
            Ok(a) => a.failed(),
            // GitHub no longer has it: asked once, nothing says it failed.
            Err(e) if e.code() == crate::ErrorCode::NotFound => false,
            Err(e) if e.stops_all() => return Err(e),
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "earlier attempt of run {run_id} in repo {repo_db_id}: {}",
                    e.log_text()
                );
                break;
            }
        };
        facts.earlier.push(EarlierAttempt {
            run_id,
            attempt,
            failed,
        });
    }
    for &(run_id, attempt) in work.jobs_due.iter().take(RUN_FACTS_PER_SYNC) {
        match provider.attempt_jobs(repo_db_id, run_id, attempt).await {
            Ok(jobs) => facts.jobs.push(AttemptJobs {
                run_id,
                attempt,
                jobs,
            }),
            // GitHub deleted the run: its count stays unknown, and the
            // runs after it are still read (review of #493). Not asked
            // again (#1018): a repo that deletes its runs cost 20 requests
            // a round, and older runs were never asked.
            Err(e) if e.code() == crate::ErrorCode::NotFound => {
                facts.jobs_gone.push((run_id, attempt));
            }
            Err(e) if e.stops_all() => return Err(e),
            // The run stays cancelled, as stored; a later sync asks again.
            Err(e) => {
                tracing::warn!(
                    code = e.code().as_str(),
                    "jobs of run {run_id} in repo {repo_db_id}: {}",
                    e.log_text()
                );
                break;
            }
        }
    }
    Ok(facts)
}

/// The commit a later walk reads on from (NEX-175): the commit of the cut
/// event whose walk ran off the chain's end, or else the chain's last.
fn frontier(chain: &[MainCommit], events: &[EventRecord], cut: &[String]) -> Option<String> {
    let index: HashMap<&str, usize> = chain
        .iter()
        .enumerate()
        .map(|(i, c)| (c.oid.as_str(), i))
        .collect();
    let cut: HashSet<&str> = cut.iter().map(String::as_str).collect();
    events
        .iter()
        .filter(|e| cut.contains(e.key.as_str()))
        .filter_map(|e| e.after_oid.as_deref().and_then(|a| index.get(a)))
        .min()
        .map(|i| &chain[*i])
        .or(chain.last())
        .map(|c| c.oid.clone())
}

/// The part of `chain` (first parents, newest first) under the stored
/// chain's lowest row, if `chain` holds that row (NEX-175).
fn under(stored: &HashMap<String, i64>, chain: &[MainCommit]) -> Option<ChainBelow> {
    let (bottom, _) = stored.iter().min_by_key(|(_, s)| **s)?;
    let at = chain.iter().position(|c| &c.oid == bottom)?;
    let rows: Vec<String> = chain[at + 1..].iter().map(|c| c.oid.clone()).collect();
    (!rows.is_empty()).then(|| ChainBelow {
        bottom: bottom.clone(),
        rows,
    })
}

/// What a walk below the frontier found (NEX-175).
struct Below {
    /// The frontier it began at.
    from: String,
    commits: Vec<LandedCommit>,
    events: Vec<(String, EventState)>,
    frontier: Frontier,
    chain_below: Option<ChainBelow>,
    reverts: Vec<(String, RevertRead)>,
}

/// Read the history below the frontier `from`, at most `budget` pages,
/// and map the unreached landing events (NEX-175). The history below a
/// commit never changes, so these pages are the same in every sync.
///
/// It also brings back the landings that a capped read of the tip left
/// below the new chain (#987). The frontier moves down with each sync and
/// is cleared when every landing is found, at the root, or at a page
/// committed `DEEP_SLACK` before the oldest landing still missing. So one
/// cut costs at most the history of `REACH` and that margin, once: a
/// landing that a force push dropped is never found, and ends there too.
async fn below<P: crate::provider::Provider>(
    provider: &P,
    work: &LandedWork,
    from: &str,
    branch: &str,
    budget: usize,
) -> crate::Result<Below> {
    let events = &work.unreached;
    let mut history: Vec<MainCommit> = Vec::new();
    let mut next = None;
    let mut pages = 0;
    let (m, chain, left) = loop {
        let Some(page) = provider
            .history_from(&work.node_id, from, next.take())
            .await?
        else {
            // The repo has no such commit any more: nothing to read below.
            return Ok(Below {
                from: from.to_owned(),
                commits: Vec::new(),
                events: Vec::new(),
                frontier: Frontier::Clear,
                chain_below: None,
                reverts: Vec::new(),
            });
        };
        pages += 1;
        let read: HashSet<String> = page.commits.iter().map(|c| c.oid.clone()).collect();
        history.extend(page.commits);
        next = page.next;
        let chain = first_parents(from, &history);
        let m = landings(&chain, events, next.is_none());
        // The oldest landing still to find, if any: of an unreached event,
        // or stored and not on the chain yet (#987).
        let on: HashSet<&str> = chain.iter().map(|c| c.oid.as_str()).collect();
        let oldest = (work.off_chain.iter())
            .filter(|(oid, _)| !on.contains(oid.as_str()))
            .map(|(_, landed_ms)| *landed_ms)
            .chain(
                (events.iter())
                    .filter(|_| !m.cut.is_empty())
                    .map(|e| e.occurred_at_ms),
            )
            .min();
        // Every first parent of this page is older than that landing could
        // be: what is still missing is not on the branch.
        let mut firsts = chain.iter().filter(|c| read.contains(&c.oid)).peekable();
        let old = oldest.is_some_and(|at| {
            let bound = at - DEEP_SLACK.as_millis() as i64;
            firsts.peek().is_some() && firsts.all(|c| c.committed_at_ms.is_some_and(|t| t < bound))
        });
        let left = oldest.is_some() && next.is_some() && !old;
        if !left || pages == budget {
            break (m, chain, left);
        }
    };
    let by: HashMap<&str, &MainCommit> = chain.iter().map(|c| (c.oid.as_str(), c)).collect();
    let cut: HashSet<&str> = m.cut.iter().map(String::as_str).collect();
    let landed: Vec<&Landing> = m
        .landings
        .iter()
        .filter(|l| !cut.contains(l.event_key.as_str()))
        .collect();
    let prs = match (
        landed.iter().map(|l| l.landed_at_ms).min(),
        landed.iter().map(|l| l.landed_at_ms).max(),
    ) {
        (Some(first), Some(last)) => {
            let oids: Vec<&str> = landed.iter().map(|l| l.oid.as_str()).collect();
            links_between(provider, work, branch, &oids, (first, last)).await?
        }
        _ => HashMap::new(),
    };
    let commits = landed
        .iter()
        .map(|l| landed_commit(l, by[l.oid.as_str()], &prs))
        .collect();
    let frontier = if !left {
        Frontier::Clear
    } else {
        match frontier(&chain, events, &m.cut) {
            Some(f) if f != from => Frontier::Set(f),
            // The event this read began at ran off it too: read on below
            // it; that event stays unreached.
            _ => chain
                .last()
                .filter(|c| c.oid != from)
                .map_or(Frontier::Clear, |c| Frontier::Set(c.oid.clone())),
        }
    };
    let chain_below = under(&work.chain, &chain);
    let mut done: Vec<(String, EventState)> = Vec::new();
    done.extend(m.done.into_iter().map(|k| (k, EventState::Done)));
    done.extend(m.gone.into_iter().map(|k| (k, EventState::Gone)));
    Ok(Below {
        from: from.to_owned(),
        commits,
        events: done,
        frontier,
        chain_below,
        reverts: reverts_in(&chain).collect(),
    })
}

/// The merges that put `missed` on the branch, as their PRs tell them
/// (rule 119): GitHub sends no event for some. Each becomes an event of its
/// own. A commit that is no PR's merge commit, nor a commit of the rebase
/// above it, stays with no landing: who pushed it, and when, is not known.
async fn missed_merges<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    work: &LandedWork,
    branch: &str,
    missed: &Missed,
) -> crate::Result<(MissedRead, Vec<LandedCommit>)> {
    let mut read = MissedRead {
        asked: missed.oids.clone(),
        events: Vec::new(),
    };
    let mut commits = Vec::new();
    let Some(tip) = missed.oids.first() else {
        return Ok((read, commits));
    };
    let Some(page) = provider.history_from(&work.node_id, tip, None).await? else {
        return Ok((read, commits));
    };
    let chain = first_parents(tip, &page.commits);
    let mut links: HashMap<String, CommitPr> = (provider
        .commit_prs(&work.node_id, branch, &missed.oids)
        .await?)
        .into_iter()
        .map(|c| (c.oid.clone(), c))
        .collect();
    // GitHub can link no PR to a commit that is a PR's merge commit (#506).
    if links.values().any(|c| c.merge.is_none()) {
        let overlap = crate::events::OVERLAP.as_millis() as i64;
        let (from, to) = (missed.from_ms - overlap, missed.until_ms + overlap);
        let merged = provider
            .merged_prs_between(&work.full_name, branch, from, to)
            .await?;
        for p in merged.prs {
            if let Some(c) = links.get_mut(&p.merge_oid) {
                c.link = PrLink::Pr(p.number);
                c.facts = Some(p.facts);
                c.merge = p.merge;
            }
        }
    }
    let mut until = (missed.until.clone(), missed.until_ms);
    for (c, oid) in chain.iter().zip(&missed.oids) {
        let Some(link) = links.remove(oid).filter(|_| c.oid == *oid) else {
            break;
        };
        let (PrLink::Pr(number), facts) = (link.link, link.facts) else {
            continue;
        };
        let (event_key, position) = if let Some(m) = link.merge {
            // The event above shows that the branch held it by then.
            if m.at_ms < until.1 {
                until = (m.at, m.at_ms);
            }
            let key = format!("activity:merge-{repo_db_id}-{oid}");
            read.events.push(EventRecord {
                key: key.clone(),
                repo_db_id,
                kind: "pr_merge".into(),
                git_ref: format!("refs/heads/{branch}"),
                before_oid: c.parent.clone(),
                after_oid: Some(oid.clone()),
                actor_login: m.by_login,
                actor_db_id: m.by_db_id,
                actor_kind: m.by_kind,
                occurred_at: until.0.clone(),
                occurred_at_ms: until.1,
            });
            (key, 0)
        } else {
            // A rebase merge: GitHub names only its last commit.
            match commits.last() {
                Some(LandedCommit {
                    oid: above,
                    event_key,
                    position,
                    pr: PrLink::Pr(n),
                    ..
                }) if *n == number
                    && (chain.iter().find(|a| a.oid == *above))
                        .is_some_and(|a| a.parent.as_ref() == Some(oid)) =>
                {
                    if let Some(e) = read.events.last_mut() {
                        e.before_oid.clone_from(&c.parent);
                    }
                    (event_key.clone(), position + 1)
                }
                _ => continue,
            }
        };
        commits.push(LandedCommit {
            oid: oid.clone(),
            event_key,
            position,
            headline: c.headline.clone(),
            author_login: c.author_login.clone(),
            pr: PrLink::Pr(number),
            pr_facts: facts,
            reverts: c.reverts.clone(),
        });
    }
    Ok((read, commits))
}

/// A landed commit to store, with its PR as found.
fn landed_commit(
    l: &Landing,
    c: &MainCommit,
    prs: &HashMap<String, (PrLink, Option<PrFacts>)>,
) -> LandedCommit {
    let (pr, pr_facts) = prs
        .get(l.oid.as_str())
        .cloned()
        .unwrap_or((PrLink::Unknown, None));
    LandedCommit {
        oid: l.oid.clone(),
        event_key: l.event_key.clone(),
        position: l.position,
        headline: c.headline.clone(),
        author_login: c.author_login.clone(),
        pr,
        pr_facts,
        reverts: c.reverts.clone(),
    }
}

/// What a read of a repo's releases found, with the chain it read to
/// place them.
struct ReleasesPlaced {
    chain: ChainUpdate,
    read: ReleasesRead,
    reverts: Vec<(String, RevertRead)>,
    /// The lowest commit read, when the page cap stopped the read before
    /// it met the stored chain or held every landing in reach (#987): the
    /// branch goes on below it, and so may the landings.
    cut: Option<String>,
}

/// Read the repo's releases, bring the stored chain up to the branch tip,
/// and place each release's merge base on it (NEX-65).
async fn releases<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    work: &LandedWork,
    new: &[LandedCommit],
    reader: Option<Reader>,
    now_ms: i64,
    host: &str,
) -> crate::Result<ReleasesPlaced> {
    let from = tags_from(now_ms);
    // The names stored as moving, by `moved_before`'s rule below: the
    // read counts line starts as the rows do (#879).
    let moved: HashSet<String> = (work.tags.iter())
        .filter(|b| b.moving && !work.rewritten_ms.is_some_and(|f| b.tag.at_ms < f))
        .map(|b| b.tag.name.clone())
        .collect();
    let mut list = provider.tags(&work.node_id, from, &moved).await?;
    // Of the whole list, before the git tags are cut to the reach (#904).
    let only_prereleases = list.only_prereleases();
    // A git tag's time is its commit's: the release rhythm has no use for
    // old ones (#879), and a release published before the reach holds no
    // commit that landed in it.
    if list.source != TagSource::Releases {
        list.tags.retain(|t| t.at_ms >= from);
    }
    let stored: HashMap<&str, &StoredTag> =
        work.tags.iter().map(|t| (t.tag.name.as_str(), t)).collect();
    // A name without a digit, or a tag seen at another commit before.
    // A rewrite of the default branch re-points the tags published before
    // it (#902, #901): such a tag is not moving for that, and a move of
    // one is not told apart from the rewrite's. A rewrite this read finds
    // (the chain cut or replaced) counts as well, below.
    let before_rewrite = |t: &Tag| work.rewritten_ms.is_some_and(|f| t.at_ms < f);
    let changed = |t: &Tag| {
        stored
            .get(t.name.as_str())
            .is_some_and(|b| b.tag.commit_oid != t.commit_oid)
    };
    let moved_before = |t: &Tag| {
        moving_name(&t.name)
            || (stored.get(t.name.as_str())).is_some_and(|b| b.moving && !before_rewrite(t))
    };
    let moves =
        |t: &Tag, rewrite: bool| moved_before(t) || (changed(t) && !rewrite && !before_rewrite(t));
    let placed = |t: &Tag| stored.get(t.name.as_str()).and_then(|b| b.base_seq);
    // #879: the branch point read for the rhythm, never of a moving tag.
    let point_of = |tag: &Tag, moving: bool, points: &HashMap<String, BranchPoint>| {
        (points.get(tag.name.as_str()).copied()).filter(|_| !moving)
    };
    // Nothing to place and nothing new read: keep the chain as it is. A
    // tag at another commit reads the chain: a rewrite can have moved it.
    if reader.is_none()
        && !work.chain.is_empty()
        && (list.tags.iter())
            .all(|t| !changed(t) && (t.at_ms < from || moved_before(t) || placed(t).is_some()))
    {
        // The stored chain's top: a commit of the branch to compare with.
        let top = (work.chain_top)
            .and_then(|top| work.chain.iter().find(|(_, s)| **s == top))
            .map(|(oid, _)| oid.as_str());
        let points = branch_points(provider, work, top, &list, &moved_before).await;
        let tags = list
            .tags
            .into_iter()
            .map(|tag| {
                let moving = moved_before(&tag);
                StoredTag {
                    base_seq: placed(&tag)
                        .or_else(|| work.chain.get(&tag.commit_oid).copied())
                        .filter(|_| !moving),
                    branch_point: point_of(&tag, moving, &points),
                    tag,
                    moving,
                }
            })
            .collect();
        return Ok(ReleasesPlaced {
            chain: ChainUpdate::default(),
            read: ReleasesRead::Read {
                bare: list.bare,
                source: list.source,
                tags,
                complete_from_ms: list.complete_from_ms,
                only_prereleases,
            },
            reverts: Vec::new(),
            cut: None,
        });
    }
    // Read from the tip until the read meets the stored chain, or, with no
    // chain stored, until it holds every landed commit in reach.
    let mut r = match reader {
        Some(r) => r,
        None => Reader::start(provider, &work.node_id).await?,
    };
    let (chain, found) = loop {
        let chain = r.chain();
        let read: HashSet<&str> = chain.iter().map(|c| c.oid.as_str()).collect();
        let met = chain.iter().any(|c| work.chain.contains_key(&c.oid));
        let covered = work
            .landed_oids
            .iter()
            .chain(new.iter().map(|c| &c.oid))
            .all(|o| read.contains(o.as_str()));
        if met || covered || !r.more(provider, &work.node_id, host).await? {
            break (chain, met || covered);
        }
    };
    // No match and more history: the page cap stopped the read.
    let cut = (!found && r.next.is_some())
        .then(|| chain.last().map(|c| c.oid.clone()))
        .flatten();
    let update = extend_chain(&work.chain, work.chain_top, &chain);
    let mut seqs: HashMap<&str, i64> = if update.reset {
        HashMap::new()
    } else {
        work.chain
            .iter()
            .filter(|(_, s)| update.cut_above.is_none_or(|c| **s <= c))
            .map(|(o, s)| (o.as_str(), *s))
            .collect()
    };
    seqs.extend(update.rows.iter().map(|(o, s)| (o.as_str(), *s)));
    let on = Chain {
        by_seq: seqs.iter().map(|(o, s)| (*s, *o)).collect(),
        first: chain.iter().map(|c| c.oid.as_str()).collect(),
        seqs,
    };
    // Newest first: the newest landings wait on the newest releases.
    let mut places = PLACES_PER_SYNC;
    let mut tags = Vec::with_capacity(list.tags.len());
    // The read met the stored chain below its top, or not at all: a force
    // push dropped commits, and its tags may point elsewhere now.
    let rewrite = update.reset || update.cut_above.is_some();
    // The same moving rule as the rows stored below (#902, #917).
    let points = branch_points(provider, work, Some(r.tip.as_str()), &list, |t| {
        moves(t, rewrite)
    })
    .await;
    for tag in list.tags {
        let moving = moves(&tag, rewrite);
        // A tag at another commit is placed again: the rewrite moved it.
        let kept = placed(&tag).filter(|s| {
            !moving && !changed(&tag) && !update.reset && update.cut_above.is_none_or(|c| *s <= c)
        });
        let base_seq = if moving {
            None
        } else if kept.is_some() {
            kept
        } else if let Some(s) = on.seqs.get(tag.commit_oid.as_str()) {
            // A tag on the first-parent chain is its own merge base.
            Some(*s)
        } else if on.first.contains(tag.commit_oid.as_str()) {
            // A first parent below the stored chain: it holds no commit in
            // reach.
            Some(0)
        } else if tag.at_ms >= now_ms {
            // Published after this read began, and not on its chain: the
            // tip may be from before what it holds, and a place stays once
            // stored. The next read places it. In a new repo minutes pass
            // between the two (#1009).
            None
        } else if tag.at_ms < from || places == 0 {
            // Published before the reach (#879), it holds no commit that
            // landed in it: not worth a compare. Or placed by a later
            // sync. Until then, what it holds is not known: a stored
            // landing from before the reach may be in it.
            None
        } else {
            places -= 1;
            place(
                provider,
                repo_db_id,
                &work.node_id,
                &r.tip,
                &tag.commit_oid,
                &on,
            )
            .await?
        };
        tags.push(StoredTag {
            branch_point: point_of(&tag, moving, &points),
            tag,
            moving,
            base_seq,
        });
    }
    Ok(ReleasesPlaced {
        chain: update,
        read: ReleasesRead::Read {
            source: list.source,
            tags,
            complete_from_ms: list.complete_from_ms,
            only_prereleases,
            bare: list.bare,
        },
        reverts: reverts_in(&chain).collect(),
        cut,
    })
}

/// The branch point of each stable release in the part of the list read
/// whole, by name, when the repo's lines go by branch point (#879,
/// re-review of #979: `release_rhythm::by_version` over the stable
/// releases of that part, as the rhythm decides it). In the reach too
/// (final review of #979): the rhythm never takes a line from the stored
/// chain. `moving`: the moving rule of the rows stored. A repo whose
/// stable releases there are all semver asks nothing.
///
/// A branch point stored for the release at the same commit is kept: it
/// stays the same when the tip moves. Whether its line is known is
/// decided against the start of the part of the list read whole, so a
/// stored answer holds only while that start stays. Else one query reads
/// the others, newest first, at most `COMPARE_MAX`, by a compare with the
/// branch at `tip` (a commit, never a branch name), and how many of its
/// commits are dated up to that start. One query per read, 1 point: a
/// window with more releases to ask gets the rest in the next reads, and
/// until then the rhythm says `unplaced`.
///
/// A query that fails never fails the read of releases: the rows stay,
/// with what was stored, and a line that cannot be decided is not known
/// (`release_rhythm::Rhythm::Unplaced`). It is logged.
async fn branch_points<P: crate::provider::Provider>(
    provider: &P,
    work: &LandedWork,
    tip: Option<&str>,
    list: &TagList,
    moving: impl Fn(&Tag) -> bool,
) -> HashMap<String, BranchPoint> {
    use crate::release_rhythm::{COMPARE_MAX, by_version};
    if list.source != TagSource::Releases {
        return HashMap::new();
    }
    let stable = |t: &&Tag| !is_prerelease(t) && !moving(t);
    let mut window: Vec<&Tag> = (list.tags.iter())
        .filter(|t| t.at_ms >= list.complete_from_ms)
        .filter(stable)
        .collect();
    if by_version(window.iter().copied()) || window.is_empty() {
        return HashMap::new();
    }
    let kept = |t: &Tag| {
        (work.tags.iter())
            .find(|s| s.tag.name == t.name && s.tag.commit_oid == t.commit_oid)
            .and_then(|s| s.branch_point)
    };
    let same_start = work.tags_complete_from_ms == Some(list.complete_from_ms);
    let stored = |window: &[&Tag]| -> HashMap<String, BranchPoint> {
        (window.iter())
            .filter_map(|&t| {
                let p = kept(t)?;
                let known = p.known.filter(|_| same_start);
                Some((t.name.clone(), BranchPoint { known, ..p }))
            })
            .collect()
    };
    if same_start
        && window
            .iter()
            .all(|&t| kept(t).is_some_and(|p| p.known.is_some()))
    {
        return stored(&window);
    }
    // Newest first: the newest lines matter most.
    window.sort_by(|a, b| (b.at_ms, &b.name).cmp(&(a.at_ms, &a.name)));
    let ask: Vec<String> = (window.iter())
        .filter(|&&t| kept(t).is_none())
        .take(COMPARE_MAX)
        .map(|t| t.name.clone())
        .collect();
    let read = match tip {
        Some(tip) => (provider
            .branch_points(&work.node_id, tip, list.complete_from_ms, &ask)
            .await)
            .and_then(|r| {
                if r.points.len() == ask.len() {
                    Ok(r)
                } else {
                    Err(crate::Error::Internal(
                        "branch points of other releases".into(),
                    ))
                }
            }),
        None => Err(crate::Error::Internal(
            "no branch tip to compare with".into(),
        )),
    };
    let read = match read {
        Ok(read) => read,
        Err(e) => {
            tracing::warn!("release branch points not read: {}", e.log_text());
            return stored(&window);
        }
    };
    let new: HashMap<&str, i64> = (ask.iter())
        .zip(&read.points)
        .filter_map(|(name, p)| Some((name.as_str(), (*p)?)))
        .collect();
    (window.iter())
        .filter_map(|&t| {
            let commits =
                (kept(t).map(|p| p.commits)).or_else(|| new.get(t.name.as_str()).copied())?;
            let known = Some(commits > read.until_commits);
            Some((t.name.clone(), BranchPoint { commits, known }))
        })
        .collect()
}

/// The numbered chain both ways, and the first parents read: those below
/// the stored chain are not numbered.
pub(crate) struct Chain<'a> {
    pub seqs: HashMap<&'a str, i64>,
    pub by_seq: BTreeMap<i64, &'a str>,
    pub first: HashSet<&'a str>,
}

/// Where a release's commit sits on the chain: the number of the newest
/// chain commit it holds, 0 when it holds none, `None` when that is not
/// known.
///
/// Its merge base with the tip is on the chain when the release was cut
/// from the branch. A release cut on its own line and merged back has its
/// merge base off the chain: in one private repo every release is a merge of
/// the last release and a commit of the branch (founder report
/// 2026-11-06). Then the release's own history is read newest first, and
/// the newest chain commit in it is the one it holds. The chain is a
/// line, so a release that holds a chain commit holds every one below it:
/// one compare of the release with the next commit up proves the answer.
/// The release, not its merge base: with two best merge bases (a
/// criss-cross merge) GitHub names one, which may hold less (review of
/// #436).
pub(crate) async fn place<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    node_id: &str,
    tip: &str,
    oid: &str,
    on: &Chain<'_>,
) -> crate::Result<Option<i64>> {
    let Chain {
        seqs,
        by_seq,
        first,
    } = on;
    let base = provider.merge_base(repo_db_id, tip, oid).await?;
    if let Some(s) = seqs.get(base.as_str()) {
        return Ok(Some(*s));
    }
    // A first parent below the stored chain, or no chain stored: nothing
    // it could hold.
    let Some((_, &bottom)) = by_seq
        .first_key_value()
        .filter(|_| !first.contains(base.as_str()))
    else {
        return Ok(Some(0));
    };
    let Some(ancestors) = provider.ancestors(node_id, oid).await? else {
        return Ok(None);
    };
    let newest = ancestors.iter().filter_map(|o| seqs.get(o.as_str())).max();
    // None among its newest ancestors: it holds a chain commit only if it
    // holds the lowest. Else it must not hold the next one up.
    let (check, found) = match newest {
        None => (Some(bottom), Some(0)),
        Some(&s) => (by_seq.range(s + 1..).next().map(|(_, o)| *o), Some(s)),
    };
    let Some(check) = check else {
        return Ok(found);
    };
    let holds = provider.merge_base(repo_db_id, oid, check).await? == check;
    Ok(if holds { None } else { found })
}

/// The PR of each commit that landed on `branch` from `oldest_ms` on,
/// as the sync from the tip links it: the PRs merged since then, then
/// `pr_links`. `doctor --verify` checks a stored link the same way
/// (NEX-368): GitHub can associate no PR with a squash merge commit
/// that is a PR's `mergeCommit` (#506, hours after the merge).
pub(crate) async fn links_since<P: crate::provider::Provider>(
    provider: &P,
    node_id: &str,
    branch: &str,
    oids: &[&str],
    oldest_ms: i64,
) -> crate::Result<HashMap<String, (PrLink, Option<PrFacts>)>> {
    let since = oldest_ms - crate::events::OVERLAP.as_millis() as i64;
    let merged = provider.merged_prs(node_id, branch, since).await?;
    pr_links(provider, node_id, branch, &merged, oids).await
}

/// The PR of each commit that landed on `branch` between two times, by a
/// search for the PRs merged then. The list of `links_since` begins at now:
/// for landings of weeks ago in a busy repo it ended before them, and each
/// commit was asked for alone.
async fn links_between<P: crate::provider::Provider>(
    provider: &P,
    work: &LandedWork,
    branch: &str,
    oids: &[&str],
    (first, last): (i64, i64),
) -> crate::Result<HashMap<String, (PrLink, Option<PrFacts>)>> {
    let overlap = crate::events::OVERLAP.as_millis() as i64;
    let merged = provider
        .merged_prs_between(&work.full_name, branch, first - overlap, last + overlap)
        .await?;
    pr_links(provider, &work.node_id, branch, &merged, oids).await
}

/// The PR of each landed commit: `merged` PRs matched on their merge
/// commit, then the host's association for the rest.
async fn pr_links<P: crate::provider::Provider>(
    provider: &P,
    node_id: &str,
    branch: &str,
    merged: &MergedPrs,
    oids: &[&str],
) -> crate::Result<HashMap<String, (PrLink, Option<PrFacts>)>> {
    let by_merge: HashMap<&str, &MergedPr> = merged
        .prs
        .iter()
        .map(|p| (p.merge_oid.as_str(), p))
        .collect();
    let mut links = HashMap::new();
    let mut rest = Vec::new();
    for &oid in oids {
        match by_merge.get(oid) {
            Some(p) => {
                links.insert(
                    oid.to_owned(),
                    (PrLink::Pr(p.number), Some(p.facts.clone())),
                );
            }
            None => rest.push(oid.to_owned()),
        }
    }
    if !rest.is_empty() {
        for c in provider.commit_prs(node_id, branch, &rest).await? {
            // Facts only go with a PR: the store refuses a title without one.
            let facts = c.facts.filter(|_| matches!(c.link, PrLink::Pr(_)));
            links.insert(c.oid, (c.link, facts));
        }
    }
    Ok(links)
}

/// Read one runs list back to `day`. `None`: unchanged (304). With `stored`
/// (each stored run as it stands, and the stored start) the read stops after
/// the first page on which every run stands as it is stored (#725): the runs
/// below it are stored as the last read left them, and the start holds. One
/// that changed below waits for the next whole read. One comes within
/// `RERUN_EVERY`, as the read stops only while a run of this list stays
/// unsettled (review of #785): only a read of this list settles it, and the
/// one that settles the last goes to the end. Whether the read was whole
/// comes last.
async fn read_runs<P: crate::provider::Provider>(
    provider: &P,
    repo_db_id: u64,
    event: &str,
    branch: &str,
    (day, day_ms): (&str, i64),
    etag: &Option<String>,
    stored: Option<(&RunStates, i64)>,
) -> crate::Result<Option<(Vec<WorkflowRun>, RunsRead, bool)>> {
    let mut runs: Vec<WorkflowRun> = Vec::new();
    let mut first_etag = None;
    for page in 1..=MAX_RUN_PAGES {
        let tag = if page == 1 { etag.clone() } else { None };
        match provider
            .workflow_runs(repo_db_id, event, branch, day, page, tag)
            .await?
        {
            RunsPage::NotModified if page == 1 => return Ok(None),
            RunsPage::NotModified => {
                return Err(crate::Error::Internal(
                    "a later runs page answered 304".into(),
                ));
            }
            RunsPage::Page {
                runs: mut batch,
                last,
                etag,
            } => {
                if page == 1 {
                    first_etag = etag;
                }
                // An empty page says nothing: the provider leaves out the
                // queue runs of other branches.
                let start = stored
                    .filter(|(stored, _)| {
                        let same =
                            |r: &WorkflowRun| stored.get(&r.run_id) == Some(&RunState::of(r));
                        !batch.is_empty() && batch.iter().all(same)
                    })
                    .map(|(_, since)| since);
                runs.append(&mut batch);
                let start = start.filter(|_| {
                    let read: HashSet<u64> = runs.iter().map(|r| r.run_id).collect();
                    let queue = event == "merge_group";
                    runs.iter().any(|r| RunState::of(r).unsettled())
                        || (stored.into_iter().flat_map(|(stored, _)| stored))
                            .any(|(id, s)| s.queue == queue && s.unsettled() && !read.contains(id))
                });
                if last {
                    let read = RunsRead {
                        etag: first_etag,
                        since_ms: Some(day_ms),
                    };
                    return Ok(Some((runs, read, true)));
                }
                if start.is_some() {
                    let read = RunsRead {
                        etag: first_etag,
                        since_ms: start,
                    };
                    return Ok(Some((runs, read, false)));
                }
            }
        }
    }
    // The page cap came first: complete only from the oldest run read.
    let since = runs.iter().map(|r| r.created_at_ms).min();
    let read = RunsRead {
        etag: first_etag,
        since_ms: since,
    };
    Ok(Some((runs, read, true)))
}

fn is_zero(oid: &str) -> bool {
    oid.bytes().all(|b| b == b'0')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the messages say alone, with no host to ask for a PR.
    fn revert_read(messages: &[&str]) -> RevertRead {
        let names = revert_names(messages);
        match names.unclear || !names.prs.is_empty() {
            true => RevertRead::NotKnown,
            false => RevertRead::of(names.commits),
        }
    }

    /// NEX-69: only a whole object ID after git's words is taken; the
    /// message is host text.
    #[test]
    fn a_revert_names_only_a_whole_object_id() {
        let oid = "38316c1c4f275030e3df6666382922e75410d68b";
        let one = RevertRead::Commit(oid.into());
        let read = |m: &str| revert_read(&[m]);
        assert_eq!(
            read(&format!("Revert \"x\"\n\nThis reverts commit {oid}.")),
            one
        );
        // git's message for a merge: the first ID is the reverted one.
        let merge = format!(
            "This reverts commit {oid}, reversing\nchanges made to {}.",
            "a".repeat(40)
        );
        assert_eq!(read(&merge), one);
        let upper = oid.to_ascii_uppercase();
        assert_eq!(read(&format!("This reverts commit {upper}")), one);
        // The same ID twice is one revert.
        assert_eq!(
            read(&format!(
                "This reverts commit {oid}.\n\nThis reverts commit {oid}."
            )),
            one
        );
        for none in [
            String::new(),
            format!("this reverts commit {oid}"),
            "Revert the cache salt change".to_owned(),
            "See #12, which reverts nothing".to_owned(),
        ] {
            assert_eq!(read(&none), RevertRead::None, "{none}");
        }
    }

    /// #726: a revert is read only at indent 0, after the squash body's
    /// `* ` bullet, or at its indent of 2 spaces. There, one that gic
    /// cannot read is not known; elsewhere a line names no revert.
    #[test]
    fn a_revert_is_read_only_where_git_and_github_write_it() {
        let oid = "38316c1c4f275030e3df6666382922e75410d68b";
        let one = RevertRead::Commit(oid.into());
        let read = |m: &str| revert_read(&[m]);
        for (m, want) in [
            (format!("This reverts commit {oid}."), &one),
            (format!("* This reverts commit {oid}."), &one),
            (format!("  This reverts commit {oid}."), &one),
            ("Reverts #12".to_owned(), &RevertRead::NotKnown),
            ("* Reverts #12".to_owned(), &RevertRead::NotKnown),
            ("  Reverts #12".to_owned(), &RevertRead::NotKnown),
            (
                "  This reverts commit 1a2b3c4.".to_owned(),
                &RevertRead::NotKnown,
            ),
            (
                format!("This reverts commit `{oid}`."),
                &RevertRead::NotKnown,
            ),
            // Not a place where git or GitHub writes a revert.
            ("- Reverts #12".to_owned(), &RevertRead::None),
            ("> Reverts #12".to_owned(), &RevertRead::None),
            ("    Reverts #12".to_owned(), &RevertRead::None),
            ("\tReverts #12".to_owned(), &RevertRead::None),
            ("  * Reverts #12".to_owned(), &RevertRead::None),
            (format!("> This reverts commit {oid}."), &RevertRead::None),
            (
                "> This reverts commit 1a2b3c4.".to_owned(),
                &RevertRead::None,
            ),
            (
                "git writes \"This reverts commit 1a2b3c4.\" in a revert".to_owned(),
                &RevertRead::None,
            ),
            (
                format!("See `This reverts commit {oid}` in git's docs"),
                &RevertRead::None,
            ),
        ] {
            assert_eq!(&read(&m), want, "{m:?}");
        }
    }

    /// #726: a message that names a revert gic cannot read for sure makes
    /// the commit not known, never "reverts nothing" or only some of them.
    #[test]
    fn a_revert_that_is_not_one_whole_id_is_not_known() {
        let oid = "38316c1c4f275030e3df6666382922e75410d68b";
        let other = "5928613aa161553aa4a1beb17a3850da89d17169";
        for bad in [
            // An abbreviated ID (cli/cli 5a46c1c).
            "This reverts commit 85d0447.".to_owned(),
            format!("This reverts commit {oid}ab"),
            format!("This reverts commit {oid}g"),
            format!("This reverts commit  {oid}"),
            // GitHub's revert button's PR body, squashed (vscode 503e5dc).
            "Reverts microsoft/vscode#332904.".to_owned(),
            "Reverts #12".to_owned(),
            "* Revert \"x\"\n\n  Reverts cli/cli#14437".to_owned(),
            // One read and one not: the other may be a second revert.
            format!("This reverts commit abc.\nThis reverts commit {oid}."),
            format!("This reverts commit {oid}.\n\nReverts cli/cli#14437"),
        ] {
            assert_eq!(revert_read(&[&bad]), RevertRead::NotKnown, "{bad}");
        }
        // A merge: its own message and its merged branch tip's are one.
        let tip = format!("This reverts commit {oid}.");
        assert_eq!(
            revert_read(&["Revert \"x\"", &tip]),
            RevertRead::Commit(oid.into())
        );
        assert_eq!(
            revert_read(&["Reverts cli/cli#14437", &tip]),
            RevertRead::NotKnown
        );
        assert_eq!(
            revert_read(&[
                "Reverts cli/cli#14437",
                &format!("This reverts commit {other}.")
            ]),
            RevertRead::NotKnown
        );
    }

    /// #831: a squash of several reverts names two or more whole IDs: it
    /// reverts each, in the order the message names them. One ID that
    /// gic cannot read beside them still makes the whole message not known.
    #[test]
    fn a_squash_of_several_reverts_reverts_each_commit() {
        let oid = "38316c1c4f275030e3df6666382922e75410d68b";
        let other = "5928613aa161553aa4a1beb17a3850da89d17169";
        let both = RevertRead::Commits(vec![oid.into(), other.into()]);
        // vscode 9269826's form: each revert after its `* ` bullet.
        let squash = format!(
            "* Revert \"a\"\n\nThis reverts commit {oid}.\n\n* Revert \"b\"\n\nThis reverts commit {other}."
        );
        assert_eq!(revert_read(&[&squash]), both);
        assert_eq!(both.oid(), None);
        assert_eq!(both.several(), [oid, other]);
        // The same ID again counts once; the case does not matter.
        let again = format!(
            "{squash}\n\nThis reverts commit {}.",
            oid.to_ascii_uppercase()
        );
        assert_eq!(revert_read(&[&again]), both);
        // A merge: its own message and its merged branch tip's are one.
        let tip = format!("This reverts commit {other}.");
        assert_eq!(
            revert_read(&[&format!("This reverts commit {oid}."), &tip]),
            both
        );
        // An abbreviated ID or a PR beside them: one more revert, not
        // known.
        for bad in [
            format!("{squash}\n\nThis reverts commit 85d0447."),
            format!("This reverts commit 85d0447.\n{squash}"),
            format!("{squash}\n\nReverts cli/cli#14437"),
        ] {
            assert_eq!(revert_read(&[&bad]), RevertRead::NotKnown, "{bad}");
        }
    }

    fn c(oid: &str, parent: Option<&str>) -> MainCommit {
        MainCommit {
            oid: oid.into(),
            parent: parent.map(str::to_owned),
            headline: format!("commit {oid}"),
            author_login: None,
            reverts: RevertRead::None,
            committed_at_ms: None,
        }
    }

    fn ev(key: &str, kind: &str, before: &str, after: &str, at: i64) -> EventRecord {
        EventRecord {
            key: key.into(),
            repo_db_id: 1,
            kind: kind.into(),
            git_ref: "refs/heads/main".into(),
            before_oid: Some(before.into()),
            after_oid: Some(after.into()),
            actor_login: None,
            actor_db_id: None,
            actor_kind: gic_proto::AuthorKind::Unknown,
            occurred_at: String::new(),
            occurred_at_ms: at,
        }
    }

    /// A merge commit's second parent (the PR branch) is not on the
    /// first-parent chain.
    #[test]
    fn utc_days() {
        assert_eq!(utc_day(0), ("1970-01-01".into(), 0));
        // 2026-09-25T17:36:04Z
        assert_eq!(
            utc_day(1_790_357_764_000),
            ("2026-09-25".into(), 1_790_294_400_000)
        );
        assert_eq!(utc_day(951_782_400_000).0, "2000-02-29");
    }

    #[test]
    fn the_chain_follows_first_parents_only() {
        let history = [
            c("m", Some("b")),
            c("side", Some("a")),
            c("b", Some("a")),
            c("a", None),
        ];
        let oids: Vec<String> = first_parents("m", &history)
            .into_iter()
            .map(|c| c.oid)
            .collect();
        assert_eq!(oids, ["m", "b", "a"]);
        // Security audit 2026-12-30: a host's circle of parents took all
        // memory. Each commit comes once.
        for circle in [
            vec![c("m", Some("m")), c("x", None), c("y", None)],
            vec![c("m", Some("b")), c("b", Some("m"))],
        ] {
            let chain = first_parents("m", &circle);
            let oids: HashSet<&str> = chain.iter().map(|c| c.oid.as_str()).collect();
            assert_eq!(chain.len(), oids.len(), "{oids:?}");
        }
    }

    /// A push of two commits lands both; a merge lands one; a merge whose
    /// before is not read yet is cut; an event whose commit left the
    /// branch is gone.
    #[test]
    fn each_event_lands_its_commits() {
        let chain = first_parents(
            "e",
            &[
                c("e", Some("d")),
                c("d", Some("c")),
                c("c", Some("b")),
                c("b", Some("a")),
            ],
        );
        let events = [
            ev("activity:4", "pr_merge", "d", "e", 40),
            ev("activity:3", "push", "b", "d", 30),
            ev("activity:2", "push", "x", "zz", 20),
            ev("activity:1", "pr_merge", "a0", "b", 10),
        ];
        let m = landings(&chain, &events, false);
        let got: Vec<(&str, &str, i64, u32)> = m
            .landings
            .iter()
            .map(|l| {
                (
                    l.oid.as_str(),
                    l.event_key.as_str(),
                    l.landed_at_ms,
                    l.position,
                )
            })
            .collect();
        assert_eq!(
            got,
            [
                ("e", "activity:4", 40, 0),
                ("d", "activity:3", 30, 0),
                ("c", "activity:3", 30, 1),
                ("b", "activity:1", 10, 0),
            ]
        );
        assert_eq!(m.done, ["activity:4", "activity:3"]);
        // `zz` may be further down, and `a0` was not read: both are cut.
        assert_eq!(m.cut, ["activity:2", "activity:1"]);
        assert!(m.gone.is_empty());

        // With the whole history read, a missing commit is gone and a
        // chain that ends is done.
        let m = landings(&chain, &events, true);
        assert_eq!(m.gone, ["activity:2"]);
        assert_eq!(m.done, ["activity:4", "activity:3", "activity:1"]);
    }

    /// NEX-175: a merge pushed with the old tip as its second parent has
    /// its `before` off the first-parent chain. Its walk stops at the
    /// next older landing, which keeps its own commits; it never runs on
    /// to the end of the read.
    #[test]
    fn a_walk_whose_before_is_off_the_chain_stops_at_an_older_landing() {
        let chain = first_parents(
            "m",
            &[
                c("m", Some("f")),
                c("f", Some("d")),
                c("d", Some("c")),
                c("c", Some("b")),
            ],
        );
        let events = [
            // The old tip `x` is the merge's second parent, not on the chain.
            ev("activity:3", "push", "x", "m", 30),
            ev("activity:2", "push", "c", "d", 20),
            ev("activity:1", "push", "a", "b", 10),
        ];
        let m = landings(&chain, &events, false);
        let got: Vec<(&str, &str)> = m
            .landings
            .iter()
            .map(|l| (l.oid.as_str(), l.event_key.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("m", "activity:3"),
                ("f", "activity:3"),
                ("d", "activity:2")
            ]
        );
        assert_eq!(m.done, ["activity:3", "activity:2"]);
        assert_eq!(m.cut, ["activity:1"], "`b` is below the read");
    }

    /// A force push lands only its `after`. A branch creation (zero
    /// before) lands its chain; a deletion (zero after) lands nothing.
    #[test]
    fn a_force_push_lands_one_commit_and_zero_oids_mean_none() {
        let chain = first_parents("f", &[c("f", Some("g")), c("g", Some("h")), c("h", None)]);
        let zero = "0".repeat(40);
        let m = landings(
            &chain,
            &[
                ev("activity:9", "force_push", "old", "f", 90),
                ev("activity:8", "push", &zero, "g", 80),
                ev("activity:7", "push", "g", &zero, 70),
                // An older event over commits already landed lands nothing
                // again: each commit has one landing.
                ev("activity:6", "push", "x", "h", 60),
            ],
            true,
        );
        let got: Vec<(&str, &str)> = m
            .landings
            .iter()
            .map(|l| (l.oid.as_str(), l.event_key.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("f", "activity:9"),
                ("g", "activity:8"),
                ("h", "activity:8")
            ]
        );
        assert_eq!(m.gone, ["activity:7"]);
        assert_eq!(m.done, ["activity:9", "activity:8", "activity:6"]);
    }

    /// NEX-290: a run's row and its landing's CI never disagree: one run
    /// alone gives the CI its outcome says, and a conclusion gic does
    /// not know is not a pass. A run that has not finished runs, waits,
    /// or is pending on its row, as its landing says (#870, #876).
    #[test]
    fn a_runs_outcome_agrees_with_its_landings_ci() {
        use crate::checks::Outcome;
        for (status, conclusion, outcome, ci) in [
            ("completed", Some("failure"), Outcome::Failed, Ci::Fail),
            ("completed", Some("timed_out"), Outcome::Failed, Ci::Fail),
            (
                "completed",
                Some("startup_failure"),
                Outcome::Failed,
                Ci::Fail,
            ),
            ("in_progress", None, Outcome::Running, Ci::Running),
            ("queued", None, Outcome::Waiting, Ci::Waiting),
            ("waiting", None, Outcome::Waiting, Ci::Waiting),
            ("something_new", None, Outcome::Pending, Ci::Pending),
            (
                "completed",
                Some("cancelled"),
                Outcome::Cancelled,
                Ci::Cancelled,
            ),
            ("completed", Some("success"), Outcome::Passed, Ci::Pass),
            ("completed", Some("neutral"), Outcome::Skipped, Ci::Pass),
            ("completed", Some("skipped"), Outcome::Skipped, Ci::Pass),
            (
                "completed",
                Some("action_required"),
                Outcome::Unknown,
                Ci::Unknown,
            ),
            ("completed", Some("stale"), Outcome::Unknown, Ci::Unknown),
            ("completed", None, Outcome::Unknown, Ci::Unknown),
        ] {
            let r = run(1, 1, status, conclusion);
            assert_eq!(r.outcome(), outcome, "{status} {conclusion:?}");
            assert_eq!(ci_of(&[&r], true), ci, "{status} {conclusion:?}");
        }
    }

    /// NEX-290: a finished run took until its last change; one still
    /// running had run until the read. No times, or times out of order,
    /// are no time, never 0.
    #[test]
    fn a_run_takes_its_time_from_stored_times_only() {
        let mut r = run(1, 1, "completed", Some("success"));
        r.started_at_ms = Some(1_000);
        r.updated_at_ms = Some(61_000);
        assert_eq!(r.took_ms(Some(500_000)), Some(60_000));
        r.status = "in_progress".into();
        assert_eq!(r.took_ms(Some(31_000)), Some(30_000));
        assert_eq!(r.took_ms(None), None);
        r.status = "completed".into();
        r.updated_at_ms = Some(500);
        assert_eq!(r.took_ms(None), None, "out of order");
        r.started_at_ms = None;
        r.updated_at_ms = Some(61_000);
        assert_eq!(r.took_ms(None), None, "no start");
    }

    fn run(workflow: u64, id: u64, status: &str, conclusion: Option<&str>) -> WorkflowRun {
        WorkflowRun {
            run_id: id,
            workflow_id: workflow,
            name: format!("w{workflow}"),
            event: "push".into(),
            head_sha: "e".into(),
            status: status.into(),
            conclusion: conclusion.map(str::to_owned),
            attempt: 1,
            attempt_given: true,
            started_at_ms: None,
            updated_at_ms: None,
            created_at_ms: id as i64,
        }
    }

    /// #870: a landing runs when the newest run of a workflow is
    /// `in_progress`, and waits when none is and one waits to start
    /// (`queued`, `waiting` for an approval, `requested`, `pending`). A
    /// status gic does not know is not finished, and never says runs or
    /// waits: `pending`.
    #[test]
    fn a_landing_runs_or_waits_by_its_runs_status() {
        let s = Some("success");
        let pass = run(1, 1, "completed", s);
        let busy = run(2, 2, "in_progress", None);
        let queued = run(3, 3, "queued", None);
        // In progress beside queued: it runs.
        assert_eq!(ci_of(&[&pass, &busy, &queued], true), Ci::Running);
        // All queued: it waits.
        let queued_too = run(4, 4, "queued", None);
        assert_eq!(ci_of(&[&queued, &queued_too], true), Ci::Waiting);
        assert_eq!(ci_of(&[&pass, &queued], true), Ci::Waiting);
        // A workflow that waits for an approval (an environment's rule).
        let approval = run(5, 5, "waiting", None);
        assert_eq!(ci_of(&[&pass, &approval], true), Ci::Waiting);
        for status in ["requested", "pending"] {
            let r = run(6, 6, status, None);
            assert_eq!(ci_of(&[&pass, &r], true), Ci::Waiting, "{status}");
        }
        // A re-run in progress after a failure: the newer attempt runs.
        let failed = run(7, 7, "completed", Some("failure"));
        let mut again = run(7, 7, "in_progress", None);
        again.attempt = 2;
        assert_eq!(ci_of(&[&failed], true), Ci::Fail);
        assert_eq!(ci_of(&[&failed, &again], true), Ci::Running);
        // A status gic does not know, or none stored: not finished only.
        let odd = run(8, 8, "something_new", None);
        assert_eq!(ci_of(&[&pass, &odd], true), Ci::Pending);
        let blank = run(8, 8, "", None);
        assert_eq!(ci_of(&[&pass, &blank], true), Ci::Pending);
        // Beside one that waits, it may run: still not known.
        assert_eq!(ci_of(&[&queued, &odd], true), Ci::Pending);
        // Beside one that runs, the landing runs.
        assert_eq!(ci_of(&[&busy, &odd], true), Ci::Running);
        assert!(
            [Ci::Running, Ci::Waiting, Ci::Pending]
                .iter()
                .all(|c| c.not_finished())
        );
        assert!(!Ci::Cancelled.not_finished() && !Ci::Unknown.not_finished());
    }

    /// Each workflow counts by its newest run: a failure fixed by a later
    /// run passes. No runs is known only when the list reaches back.
    #[test]
    fn ci_is_the_newest_run_of_each_workflow() {
        let s = Some("success");
        let pass = run(1, 1, "completed", s);
        let fail = run(2, 2, "completed", Some("failure"));
        let fixed = run(2, 3, "completed", s);
        let busy = run(3, 4, "in_progress", None);
        let cancelled = run(3, 5, "completed", Some("cancelled"));
        let odd = run(4, 6, "completed", Some("action_required"));
        assert_eq!(ci_of(&[&pass], true), Ci::Pass);
        assert_eq!(ci_of(&[&pass, &fail], true), Ci::Fail);
        assert_eq!(ci_of(&[&pass, &fixed, &fail], true), Ci::Pass);
        assert_eq!(ci_of(&[&pass, &busy], true), Ci::Running);
        assert_eq!(ci_of(&[&fail, &busy], true), Ci::Fail);
        assert_eq!(ci_of(&[&pass, &cancelled], true), Ci::Cancelled);
        assert_eq!(ci_of(&[&pass, &odd], true), Ci::Unknown);
        assert_eq!(ci_of::<WorkflowRun>(&[], true), Ci::NoRuns);
        assert_eq!(ci_of::<WorkflowRun>(&[], false), Ci::Unknown);
        // A re-run keeps the run ID; the later attempt wins.
        let mut again = fail.clone();
        again.attempt = 2;
        again.conclusion = s.map(str::to_owned);
        assert_eq!(ci_of(&[&fail, &again], true), Ci::Pass);
    }

    /// NEX-333: GitHub's rollup decides whether a landing passed; the
    /// Actions runs keep what they explain. A failing rollup fails it only
    /// where a failure explains it: a cancelled check, of any workflow or
    /// app, is no failure (founder, 2026-11-30 (#900), extending NEX-335).
    /// A pass needs a read; a state gic does not know is unknown.
    #[test]
    fn the_rollup_decides_whether_a_landing_passed() {
        use Ci::*;
        use Rollup::{Failure, NoChecks, NotRead, Other, Success};
        // What the stored check lists say.
        const FAILED: Checks = Checks::Read {
            failed: true,
            cancelled: false,
        };
        const BOTH: Checks = Checks::Read {
            failed: true,
            cancelled: true,
        };
        const CANCELLED: Checks = Checks::Read {
            failed: false,
            cancelled: true,
        };
        const NONE: Checks = Checks::Read {
            failed: false,
            cancelled: false,
        };
        const NOT_KNOWN: Checks = Checks::NotKnown;
        const COUNTED: Checks = Checks::CountedFailed;
        let cases = [
            // (actions, cancelled newest, rollup, checks) => ci
            ((Pass, false, Failure, FAILED), Fail),
            ((Unknown, false, Failure, FAILED), Fail),
            ((Cancelled, true, Failure, FAILED), Fail),
            // #900: a real failure next to a cancelled check fails.
            ((Pass, false, Failure, BOTH), Fail),
            ((Fail, false, Failure, NOT_KNOWN), Fail),
            ((Fail, false, Failure, CANCELLED), Fail),
            // #900: a cancelled check of another app alone is no failure.
            ((Pass, false, Failure, CANCELLED), Cancelled),
            ((NoRuns, false, Failure, CANCELLED), Cancelled),
            ((Unknown, false, Failure, CANCELLED), Cancelled),
            // NEX-335: a cancelled Actions run alone, still.
            ((Cancelled, true, Failure, NONE), Cancelled),
            ((Cancelled, true, Failure, CANCELLED), Cancelled),
            ((Running, true, Failure, NONE), Running),
            ((Running, false, Failure, CANCELLED), Running),
            // #900: lists not read, or stored before #900, cannot tell.
            ((Pass, false, Failure, NOT_KNOWN), Unknown),
            ((NoRuns, false, Failure, NOT_KNOWN), Unknown),
            ((Cancelled, true, Failure, NOT_KNOWN), Unknown),
            // Rule 120: counted as failed, not named. While a run goes on,
            // it can be the re-run of the check that failed.
            ((Pass, false, Failure, COUNTED), Fail),
            ((Unknown, false, Failure, COUNTED), Fail),
            ((NoRuns, false, Failure, COUNTED), Fail),
            ((Cancelled, true, Failure, COUNTED), Fail),
            ((Fail, false, Failure, COUNTED), Fail),
            ((Running, false, Failure, COUNTED), Unknown),
            ((Waiting, false, Failure, COUNTED), Unknown),
            ((Pending, false, Failure, COUNTED), Unknown),
            // #900: nothing stored explains the failure.
            ((Pass, false, Failure, NONE), Unknown),
            ((NoRuns, false, Failure, NONE), Unknown),
            ((Fail, false, Success, NOT_KNOWN), Fail),
            ((Running, false, Success, NOT_KNOWN), Running),
            ((Pass, false, Success, NOT_KNOWN), Pass),
            ((NoRuns, false, Success, NOT_KNOWN), Pass),
            ((Unknown, false, Success, NOT_KNOWN), Pass),
            ((Waiting, false, Success, NOT_KNOWN), Waiting),
            ((Pending, false, Success, NOT_KNOWN), Pending),
            // #870: a run in progress says it runs; a rollup that says
            // pending where no run says why is not finished only.
            ((Running, false, Rollup::Pending, NOT_KNOWN), Running),
            // #876: runs that wait do not explain the rollup: another
            // app's check or a status, with no run status stored, can run.
            ((Waiting, false, Rollup::Pending, NOT_KNOWN), Pending),
            ((Pending, false, Rollup::Pending, NOT_KNOWN), Pending),
            ((Pass, false, Rollup::Pending, NOT_KNOWN), Pending),
            ((NoRuns, false, Rollup::Pending, NOT_KNOWN), Pending),
            ((Unknown, false, Rollup::Pending, NOT_KNOWN), Pending),
            ((Cancelled, true, Rollup::Pending, NOT_KNOWN), Pending),
            ((Fail, false, Rollup::Pending, NOT_KNOWN), Fail),
            ((Pass, false, NoChecks, NOT_KNOWN), Pass),
            ((NoRuns, false, NoChecks, NOT_KNOWN), NoRuns),
            ((Pass, false, NotRead, NOT_KNOWN), Unknown),
            ((NoRuns, false, NotRead, NOT_KNOWN), NoRuns),
            ((Fail, false, NotRead, NOT_KNOWN), Fail),
            ((Pass, false, Other, NOT_KNOWN), Unknown),
            ((Fail, false, Other, NOT_KNOWN), Fail),
        ];
        for ((actions, cancelled, rollup, checks), ci) in cases {
            assert_eq!(
                ci_with(actions, cancelled, rollup, checks),
                ci,
                "{actions:?} {cancelled} {rollup:?} {checks:?}"
            );
        }
        assert_eq!(Rollup::of(true, Some("ERROR")), Failure);
        assert_eq!(Rollup::of(true, Some("EXPECTED")), Rollup::Pending);
        assert_eq!(Rollup::of(true, Some("SOMETHING_NEW")), Other);
        assert_eq!(Rollup::of(false, Some("SUCCESS")), NotRead);
    }

    /// NEX-333: the checks a rollup failed on that the runs list does not
    /// name. Push and merge-queue runs are left out; the rest go by app,
    /// workflow or status context. Only the newest run of each check
    /// counts. A cancelled one is counted apart (#900): no failure.
    #[test]
    fn failing_checks_name_what_the_runs_do_not() {
        let run = |id: u64, name: &str, conclusion: &str, app: &str, wf: Option<(&str, &str)>| {
            RollupContext::Run {
                app_id: None,
                id,
                name: name.into(),
                conclusion: Some(conclusion.into()),
                app: Some(app.into()),
                workflow: wf.map(|(w, _)| w.into()),
                event: wf.map(|(_, e)| e.into()),
            }
        };
        let status = |context: &str, state: &str| RollupContext::Status {
            context: context.into(),
            state: state.into(),
        };
        let contexts = [
            run(1, "test", "FAILURE", "GitHub Actions", Some(("CI", "push"))),
            run(
                2,
                "queue",
                "FAILURE",
                "GitHub Actions",
                Some(("CI", "merge_group")),
            ),
            run(3, "bench", "FAILURE", "CodSpeed", None),
            run(4, "bench", "SUCCESS", "CodSpeed", None),
            run(5, "walltime", "CANCELLED", "CodSpeed", None),
            // #900: a green re-run supersedes a cancelled run.
            run(9, "deploy", "CANCELLED", "Vercel", None),
            run(10, "deploy", "SUCCESS", "Vercel", None),
            run(
                6,
                "triage",
                "FAILURE",
                "GitHub Actions",
                Some(("Triage", "schedule")),
            ),
            run(7, "lint", "TIMED_OUT", "Cirrus CI", None),
            run(8, "docs", "SKIPPED", "Cirrus CI", None),
            status("buildkite/bun", "FAILURE"),
            status("ci/circleci", "ERROR"),
            status("netlify", "SUCCESS"),
            status("codecov", "PENDING"),
        ];
        let got: Vec<(String, u32, Option<u32>)> = failing_checks(&contexts)
            .into_iter()
            .map(|c| (c.name, c.failed, c.cancelled))
            .collect();
        let want = [
            ("Cirrus CI", 1, 0),
            ("CodSpeed", 0, 1),
            ("Triage", 1, 0),
            ("buildkite/bun", 1, 0),
            ("ci/circleci", 1, 0),
        ];
        assert_eq!(
            got,
            want.map(|(n, f, c)| (n.to_owned(), f, Some(c))),
            "the re-run bench passed"
        );
    }

    /// #905: the checks outside the push runs that passed, by group, with
    /// the checks of each that ran and passed. A group passed when each
    /// of its checks passed or was skipped and one passed: a re-run that
    /// passed counts, one that failed, was cancelled or still runs does
    /// not, and a group that was only skipped did not run. Push runs are
    /// left out, as `failing_checks` leaves them out (review of #922).
    #[test]
    fn passing_checks_name_what_ran_and_passed() {
        let run =
            |id: u64, name: &str, conclusion: Option<&str>, app: &str, wf: Option<(&str, &str)>| {
                RollupContext::Run {
                    app_id: None,
                    id,
                    name: name.into(),
                    conclusion: conclusion.map(Into::into),
                    app: Some(app.into()),
                    workflow: wf.map(|(w, _)| w.into()),
                    event: wf.map(|(_, e)| e.into()),
                }
            };
        let status = |context: &str, state: &str| RollupContext::Status {
            context: context.into(),
            state: state.into(),
        };
        let nightly = Some(("CI", "schedule"));
        let contexts = [
            run(1, "test", Some("SUCCESS"), "GitHub Actions", nightly),
            run(2, "docs", Some("SKIPPED"), "GitHub Actions", nightly),
            run(3, "bench", Some("FAILURE"), "CodSpeed", None),
            run(4, "bench", Some("SUCCESS"), "CodSpeed", None),
            run(5, "deploy", Some("SUCCESS"), "Vercel", None),
            run(6, "deploy", Some("CANCELLED"), "Vercel", None),
            run(7, "lint", Some("SUCCESS"), "Cirrus CI", None),
            run(8, "e2e", None, "Cirrus CI", None),
            run(9, "docs", Some("SKIPPED"), "Netlify", None),
            run(10, "audit", Some("NEUTRAL"), "Socket", None),
            run(
                11,
                "build",
                Some("SUCCESS"),
                "GitHub Actions",
                Some(("Release", "push")),
            ),
            run(
                12,
                "queue",
                Some("SUCCESS"),
                "GitHub Actions",
                Some(("CI", "merge_group")),
            ),
            status("buildkite/bun", "SUCCESS"),
            status("codecov", "PENDING"),
            status("ci/circleci", "FAILURE"),
        ];
        let passed = |name: &str, checks: &[&str]| PassedCheck {
            name: name.into(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
        };
        assert_eq!(
            passing_checks(&contexts),
            [
                passed("CI", &["test"]),
                passed("CodSpeed", &["bench"]),
                passed("Socket", &["audit"]),
                passed("buildkite/bun", &["buildkite/bun"]),
            ]
        );
    }

    /// #905, review of #922: a later rollup clears a red where its group
    /// passed and each check that failed ran there and passed. A list
    /// stored before #905, or a push workflow's red, is cleared by none.
    #[test]
    fn a_red_clears_only_where_its_failed_checks_passed() {
        let check = |name: &str, failed: u32, checks: Option<&[&str]>| RollupCheck {
            name: name.into(),
            failed,
            cancelled: Some(0),
            checks: checks.map(|c| c.iter().map(|c| c.to_string()).collect()),
        };
        let passed = |name: &str, checks: &[&str]| PassedCheck {
            name: name.into(),
            checks: checks.iter().map(|c| c.to_string()).collect(),
        };
        let reds = FailedGroup::of(
            &[
                check("Vercel", 1, Some(&["web"])),
                check("Old", 1, None),
                check("CI", 1, Some(&["nightly"])),
                check("Lint", 0, Some(&[])),
            ],
            &[check("CI", 1, Some(&["test"]))],
        );
        let names: Vec<&str> = reds.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Vercel", "Old", "CI"]);
        let [vercel, old, ci] = [&reds[0], &reds[1], &reds[2]];
        assert!(vercel.passed_in(&[passed("Vercel", &["docs", "web"])]));
        assert!(
            !vercel.passed_in(&[passed("Vercel", &["docs"])]),
            "web skipped"
        );
        assert!(!vercel.passed_in(&[passed("Netlify", &["web"])]));
        assert!(
            !old.passed_in(&[passed("Old", &["x"])]),
            "stored before #905"
        );
        // Failed in a scheduled run and a push run: no rollup clears it.
        assert!(!ci.passed_in(&[passed("CI", &["nightly", "test"])]));
    }

    /// #905: the landings due for their passed checks. Per red of a
    /// check, up to its next red: the later landings with a settled
    /// rollup whose passed checks are not read, oldest first, at most
    /// `PASSED_PER_CHECK`, until one between clears it. The newest red
    /// first; each landing once. Review of #922: a red that the check's
    /// next red follows is due too.
    #[test]
    fn passed_checks_are_due_after_a_red_until_one_clears_it() {
        let land = |c: char, rollup: Rollup, failed: &[&str], passed: Option<&[&str]>| {
            let x = || vec!["x".to_owned()];
            ChainRollup {
                oid: c.to_string(),
                rollup,
                failed: (rollup == Rollup::Failure).then(|| {
                    (failed.iter())
                        .map(|n| FailedGroup {
                            name: n.to_string(),
                            checks: Some(x()),
                        })
                        .collect()
                }),
                passed: passed.map(|p| {
                    (p.iter())
                        .map(|n| PassedCheck {
                            name: n.to_string(),
                            checks: x(),
                        })
                        .collect()
                }),
            }
        };
        let pass = |n: &str| {
            Some(vec![PassedCheck {
                name: n.into(),
                checks: vec!["x".into()],
            }])
        };
        let (ok, red) = (Rollup::Success, Rollup::Failure);
        let mut chain = vec![
            land('a', red, &["CodSpeed"], None),
            land('b', red, &["Buildkite"], Some(&[])),
            land('c', ok, &[], None),
            land('d', Rollup::Pending, &[], None),
            land('e', ok, &[], Some(&["Lint"])),
        ];
        chain.extend("fghijk".chars().map(|c| land(c, ok, &[], None)));
        let due = |chain: &[ChainRollup]| passed_due(chain).concat();
        // Buildkite's red is newer: its landings first; CodSpeed's are the
        // same (`b` and `e` are read, `d` is not settled).
        assert_eq!(due(&chain), "cfghi");
        // `c` clears Buildkite: settled. CodSpeed reads on.
        chain[2].passed = pass("Buildkite");
        assert_eq!(due(&chain), "fghij");
        // `b` clears CodSpeed: nothing is due.
        chain[1].passed = pass("CodSpeed");
        assert_eq!(due(&chain), "");
        // A failure of a not-known kind names no red (#900); a red stored
        // before #905 no pass can clear.
        let old = [
            ChainRollup {
                failed: None,
                ..land('a', red, &[], None)
            },
            ChainRollup {
                failed: Some(vec![FailedGroup {
                    name: "CodSpeed".into(),
                    checks: None,
                }]),
                ..land('b', red, &[], Some(&[]))
            },
            land('c', ok, &[], None),
        ];
        assert_eq!(due(&old), "");
        // Red on `a`, passes or not on `b` and `c`, red again on `d`: the
        // landings between are due for `a`'s red, after `d`'s.
        let mut again = vec![
            land('a', red, &["CodSpeed"], None),
            land('b', ok, &[], None),
            land('c', ok, &[], None),
            land('d', red, &["CodSpeed"], Some(&[])),
            land('e', ok, &[], None),
        ];
        assert_eq!(due(&again), "ebc");
        again[1].passed = pass("CodSpeed");
        assert_eq!(due(&again), "e");
    }

    /// #900: what the stored check lists say. A cancelled check is no
    /// failure (founder, 2026-11-30 (#900)); a list stored before #900
    /// cannot tell one from the other, unless a known failure is there.
    /// The push list counts only when no run of the commit is stored.
    #[test]
    fn the_stored_checks_tell_a_cancelled_check_from_a_failed_one() {
        let check = |name: &str, failed: u32, cancelled: Option<u32>| RollupCheck {
            name: name.into(),
            failed,
            cancelled,
            checks: None,
        };
        let failed = [check("buildkite/bun", 1, Some(0))];
        let cancelled = [check("CodSpeed", 0, Some(1))];
        let mixed = [check("CodSpeed", 1, Some(1))];
        let old = [check("CodSpeed", 1, None)];
        let read = |failed, cancelled| Checks::Read { failed, cancelled };
        // (others, push, runs stored, what they say)
        type List<'a> = Option<&'a [RollupCheck]>;
        let cases: [(List, List, bool, Checks); 13] = [
            (None, Some(&[]), true, Checks::NotKnown),
            (Some(&[]), None, true, read(false, false)),
            (Some(&[]), None, false, Checks::NotKnown),
            (Some(&failed), Some(&[]), true, read(true, false)),
            (Some(&cancelled), Some(&[]), true, read(false, true)),
            (Some(&mixed), Some(&[]), true, read(true, true)),
            (Some(&old), Some(&[]), true, Checks::NotKnown),
            (Some(&[]), Some(&old), true, read(false, false)),
            (Some(&[]), Some(&old), false, Checks::NotKnown),
            (Some(&[]), Some(&cancelled), false, read(false, true)),
            (Some(&[]), Some(&cancelled), true, read(false, false)),
            (Some(&[]), Some(&failed), false, read(true, false)),
            (Some(&[]), Some(&[]), false, read(false, false)),
        ];
        for (others, push, runs, want) in cases {
            assert_eq!(
                Checks::of(others, push, runs, None),
                want,
                "{others:?} {push:?} {runs}"
            );
            // Rule 120: the counts tell what the lists do not.
            for (counted, says) in [
                (Counted::of(3, 0), Checks::CountedFailed),
                (Counted::of(0, 2), read(false, true)),
                (Counted::of(1, 1), Checks::NotKnown),
                (Counted::of(0, 0), Checks::NotKnown),
            ] {
                let not_read = others.is_none() || (push.is_none() && !runs);
                assert_eq!(
                    Checks::of(others, push, runs, Some(counted)),
                    if not_read { says } else { want },
                    "{others:?} {push:?} {runs} {counted:?}"
                );
            }
        }
        // Shown: only known failures; the cancelled names apart.
        let all = [failed[0].clone(), cancelled[0].clone(), old[0].clone()];
        assert_eq!(
            shown_checks(all.to_vec(), mixed.to_vec(), false),
            [
                FailedCheck {
                    name: "buildkite/bun".into(),
                    failed: 1
                },
                FailedCheck {
                    name: "CodSpeed".into(),
                    failed: 1
                },
            ]
        );
        assert_eq!(
            cancelled_checks(&all, &mixed, true),
            ["CodSpeed".to_owned()]
        );
        // Stored as read: an old list's entry has no `cancelled` key.
        let json = serde_json::to_string(&[cancelled[0].clone(), old[0].clone()]).unwrap();
        assert_eq!(
            json,
            r#"[{"name":"CodSpeed","failed":0,"cancelled":1},{"name":"CodSpeed","failed":1}]"#
        );
        let back: Vec<RollupCheck> = serde_json::from_str(&json).unwrap();
        assert_eq!(back, [cancelled[0].clone(), old[0].clone()]);
    }

    fn stored(name: &str, at: i64, base: Option<i64>, moving: bool) -> StoredTag {
        StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: "c".repeat(40),
                at_ms: at,
                prerelease: name.contains("rc"),
                latest: false,
            },
            moving,
            base_seq: base,
            branch_point: None,
        }
    }

    fn tagged(name: &str, prerelease: bool) -> Release {
        Release::Tag {
            name: name.into(),
            prerelease,
        }
    }

    /// #904: a prerelease by its name. Names from the 22 repos of the
    /// issue's research: SemVer parts with and without GitHub's flag,
    /// PEP 440 parts, and stable names that only look like them. The
    /// founder's rule of 2026-12-05 (review of #924): only a known word,
    /// or a PEP 440 letter with a number, makes one. ImageMagick's stable
    /// `7.1.2-36` and tmux's `3.7a` are real release names (read with
    /// `gh api`, 2026-12-05).
    #[test]
    fn a_prerelease_is_known_by_its_name() {
        let pre = [
            ("v4.2.0-rc.1", "rc.1"),
            ("v15.0.0-canary.4", "canary.4"),
            ("v0.30.0-alpha", "alpha"),
            ("v0.30.0-alpha.1", "alpha.1"),
            ("tauri-v2.0.0-rc.12", "rc.12"),
            ("@tauri-apps/api-v2.0.0-beta.4", "beta.4"),
            ("v6.18-rc7", "rc7"),
            ("v1.0.0-rc.1+build.5", "rc.1"),
            ("1.2.0b3", "b3"),
            ("1.2.0rc1", "rc1"),
            ("2.0.0a1", "a1"),
            ("1.0.dev3", "dev3"),
            ("v3.1.0.RC2", "RC2"),
            ("go1.22rc1", "rc1"),
            ("v1.0.0-beta2", "beta2"),
            ("v2.0.0-next.3", "next.3"),
            ("v1.0-SNAPSHOT", "SNAPSHOT"),
            ("v1.95.0-insiders", "insiders"),
            ("v0.1.0-experimental", "experimental"),
            ("v1.0.0-preview.1", "preview.1"),
            ("v1.0.0-pre.2", "pre.2"),
            ("v20.0.0-nightly20240101", "nightly20240101"),
            ("3.7a1", "a1"),
            ("1.2.0c2", "c2"),
            ("python3.12-1.0.0-rc1", "rc1"),
        ];
        for (name, part) in pre {
            assert_eq!(pre_part(name), Some(part), "{name}");
        }
        let stable = [
            "v4.2.0",
            "tauri-v2.0.0",
            "@tauri-apps/api-v2.0.0",
            "1.2.0",
            "v1.0.0+build.5",
            "1.0.post1",
            "v2024.01.15",
            "release-2024-01-15",
            "nightly",
            "v1",
            "1.2.3x",
            "v1.2.3-",
            "7.1.2-36",
            "3.7a",
            "3.7c",
            "jdk-17.0.9-ga",
            "v16.4.0-ee",
            "v16.4.0-ce",
            "v5.4.0-lts",
            "v1.0.0-stable",
            "v8.0.0-1",
            "python3.12-1.0.0",
            "next-auth@4.24.5",
            "v1.0.0-linux-x86_64",
            "v1.2.3-devel",
        ];
        for name in stable {
            assert_eq!(pre_part(name), None, "{name}");
        }
        let tag = |name: &str, prerelease, latest| Tag {
            name: name.into(),
            commit_oid: "a".repeat(40),
            at_ms: 1,
            prerelease,
            latest,
        };
        // GitHub's flag alone is enough, and so is the name alone.
        assert!(is_prerelease(&tag("v1.0.0", true, false)));
        assert!(is_prerelease(&tag("v1.0.0-rc.1", false, false)));
        assert!(!is_prerelease(&tag("v1.0.0", false, false)));
        // The release GitHub marks Latest is stable, whatever its name.
        assert!(!is_prerelease(&tag("v1.0.0-rc.1", false, true)));
        assert!(!is_prerelease(&tag("v2.0.0-next", false, true)));
    }

    /// #904: a repo has only ever published prereleases when its whole
    /// list is read and each release with a version is one. A moving name
    /// says nothing; a cut list or an empty one says no.
    #[test]
    fn only_prereleases_needs_the_whole_list() {
        let tag = |name: &str, prerelease| Tag {
            name: name.into(),
            commit_oid: "a".repeat(40),
            at_ms: 1,
            prerelease,
            latest: false,
        };
        let list = |tags: Vec<Tag>, whole| TagList {
            bare: None,
            source: TagSource::Releases,
            tags,
            complete_from_ms: 0,
            whole,
        };
        let pres = || {
            vec![
                tag("nightly", false),
                tag("v0.2.0-beta.1", false),
                tag("v0.1.0", true),
            ]
        };
        assert!(list(pres(), true).only_prereleases());
        assert!(!list(pres(), false).only_prereleases(), "cut");
        let mut stable = pres();
        stable.push(tag("v0.0.1", false));
        assert!(!list(stable, true).only_prereleases());
        assert!(!list(vec![tag("nightly", true)], true).only_prereleases());
        assert!(!list(Vec::new(), true).only_prereleases());
        // A release GitHub marks Latest is stable, whatever its name.
        let mut latest = pres();
        latest[1].latest = true;
        assert!(!list(latest, true).only_prereleases());
    }

    /// #1016: rust-random/rand (2026-12-30) has Releases up to `0.10.4`,
    /// and `0.10.5` is a tag alone. A commit it may hold is not known,
    /// never "not released"; a commit above it is not released.
    #[test]
    fn a_plain_tag_named_like_a_release_ends_not_released() {
        let at = |name: &str, at_ms, c: char| Tag {
            name: name.into(),
            commit_oid: c.to_string().repeat(40),
            at_ms,
            prerelease: false,
            latest: false,
        };
        let releases = [at("0.10.4", 40, 'a'), at("nightly", 60, 'b')];
        let newest = |tags: &[Tag]| bare_tag(&releases, tags, 10).map(|t| t.name);
        let bare = at("0.10.5", 50, 'c');
        assert_eq!(
            newest(&[bare.clone(), at("0.10.4", 40, 'a')]),
            Some("0.10.5".into())
        );
        for no in [
            at("0.11.0-dev.1", 50, 'c'),
            at("rand_core-0.10.5", 50, 'c'),
            at("nightly-2", 50, 'c'),
            at("v1", 50, 'c'),
            at("0.10", 50, 'a'),
            at("0.9.9", 9, 'c'),
        ] {
            assert_eq!(newest(std::slice::from_ref(&no)), None, "{}", no.name);
        }
        assert_eq!(newest(&[at("v0.10.5", 50, 'c')]), Some("v0.10.5".into()));

        const H: i64 = 3_600_000;
        let state = |seq| TagState {
            source: Some(TagSource::Releases),
            synced_ms: Some(9 * H),
            complete_from_ms: Some(0),
            only_prereleases: false,
            bare: Some(BareTag {
                name: "0.10.5".into(),
                at_ms: 5 * H,
                seq,
            }),
        };
        let tags = [stored("0.10.4", 4 * H, Some(4), false)];
        let first = |seq, at, bare| first_release(Some(seq), at, at, &tags, &state(bare));
        // On the chain at 6.
        assert_eq!(first(4, H, Some(6)), tagged("0.10.4", false));
        assert_eq!(first(6, 5 * H, Some(6)), Release::Unknown);
        assert_eq!(first(7, 5 * H, Some(6)), Release::NotYet);
        // Not on the stored chain (a release branch): by its commit's time.
        assert_eq!(first(6, 5 * H + 60_000, None), Release::Unknown);
        assert_eq!(first(7, 6 * H, None), Release::NotYet);
        // Nothing to say "N commits wait since 0.10.4" from.
        let waits = |bare| {
            unreleased(
                &tags,
                &state(bare),
                Some(7),
                Some((Some(7), H)),
                Some(5 * H),
            )
        };
        assert_eq!(
            waits(Some(6)),
            Unreleased::Unknown(NotKnown::Unplaced("0.10.5".into()))
        );
        assert!(matches!(waits(Some(4)), Unreleased::Known(_)));
    }

    /// A kept release holds a change whose revert landed after it
    /// was published. One that landed before can be in it too.
    #[test]
    fn a_kept_release_answers_only_for_later_reverts() {
        let oid = "a".repeat(40);
        let kept = Kept {
            first: KeptRelease {
                name: "v1".into(),
                commit_oid: "b".repeat(40),
                at_ms: 100,
                prerelease: false,
                published: true,
            },
            stable: None,
            reverted_by: RevertLink::None,
        };
        let by = RevertLink::Commit {
            oid: "c".repeat(40),
            pr: PrLink::Pr(7),
        };
        let place = |landed_ms, published| {
            let mut repo = RepoReverts::default();
            let r = Reverts {
                undone: false,
                first: None,
                landed_ms,
                off: true,
                by: ("c".repeat(40), PrLink::Pr(7)),
            };
            repo.of.insert(oid.clone(), r);
            let state = TagState::default();
            let live = repo.place(&oid, None, 10, 10, &[], &state);
            let release = KeptRelease {
                published,
                ..kept.first.clone()
            };
            repo.place_kept(&oid, None, &live, &kept, &release)
        };
        let after = place(Some(100), true).unwrap();
        assert_eq!(after.revert, RevertState::AfterRelease);
        assert_eq!(after.by, by);
        assert_eq!(place(Some(99), true), None);
        assert_eq!(place(None, true), None, "when it landed is not known");
        assert_eq!(place(Some(100), false), None, "a tag's commit time");
    }

    /// What a new list of releases leaves of a kept release.
    #[test]
    fn a_kept_release_ends_when_the_list_says_so() {
        let listed = |name: &str, c: char, at_ms, prerelease, moving| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: c.to_string().repeat(40),
                at_ms,
                prerelease,
                latest: false,
            },
            moving,
            base_seq: None,
            branch_point: None,
        };
        let kept = |name: &str, c: char, at_ms, prerelease| KeptRelease {
            name: name.into(),
            commit_oid: c.to_string().repeat(40),
            at_ms,
            prerelease,
            published: true,
        };
        let state = |from| TagState {
            source: Some(TagSource::Releases),
            complete_from_ms: Some(from),
            ..TagState::default()
        };
        let both = Kept {
            first: kept("v2-rc", 'a', 10, true),
            stable: Some(kept("v2", 'b', 20, false)),
            reverted_by: RevertLink::None,
        };
        let v2 = Kept {
            first: kept("v2", 'b', 20, false),
            stable: None,
            reverted_by: RevertLink::None,
        };
        let rc = || listed("v2-rc", 'a', 10, true, false);
        let stable = || listed("v2", 'b', 20, false, false);
        let after = |tags: &[StoredTag], from| both.clone().after_read(tags, &state(from));
        // Listed as before, or older than a cut list.
        assert_eq!(after(&[rc(), stable()], 0), Some(both.clone()));
        assert_eq!(after(&[], 21), Some(both.clone()));
        // The prerelease was deleted, or its tag moved: v2 holds it.
        assert_eq!(after(&[stable()], 0), Some(v2.clone()));
        assert_eq!(after(&[stable()], 15), Some(both.clone()), "cut below v2");
        let moved = listed("v2-rc", 'c', 10, true, false);
        assert_eq!(after(&[moved, stable()], 0), Some(v2.clone()));
        let moving = listed("v2-rc", 'a', 10, true, true);
        assert_eq!(after(&[moving, stable()], 0), Some(v2));
        // The prerelease became the release.
        let now = Kept {
            first: kept("v2-rc", 'a', 10, false),
            stable: None,
            reverted_by: RevertLink::None,
        };
        let promoted = listed("v2-rc", 'a', 10, false, false);
        assert_eq!(after(&[promoted, stable()], 0), Some(now));
        // Both gone.
        assert_eq!(after(&[], 0), None);
    }

    /// The earliest tag whose base is at or above the commit holds it; a
    /// moving tag never does; "not yet" needs a list read after the
    /// landing that reaches back to it.
    #[test]
    fn the_first_release_is_the_earliest_that_holds_the_commit() {
        let state = TagState {
            bare: None,
            source: Some(TagSource::Releases),
            synced_ms: Some(100),
            complete_from_ms: Some(0),
            only_prereleases: false,
        };
        let tags = [
            stored("v1.0.0", 10, Some(5), false),
            stored("nightly", 20, Some(99), true),
            stored("v1.1.0-rc1", 30, Some(8), false),
            stored("v1.1.0", 40, Some(9), false),
            // A patch on a release branch: its base is older than the chain.
            stored("v1.0.1", 50, Some(0), false),
        ];
        let first = |seq, at| first_release(Some(seq), at, at, &tags, &state);
        assert_eq!(first(5, 5), tagged("v1.0.0", false));
        assert_eq!(first(6, 12), tagged("v1.1.0-rc1", true));
        assert_eq!(first(9, 35), tagged("v1.1.0", false));
        assert_eq!(first(10, 60), Release::NotYet, "only nightly holds it");
        // Landed after the last read: a newer release may hold it.
        assert_eq!(first(10, 120), Release::Unknown);
        // Review of #472: GitHub's clock 20 ahead of gic's. The event was
        // fetched at 90, before the read at 100, though GitHub dates it
        // 110: the read saw every release up to it.
        assert_eq!(
            first_release(Some(10), 110, 90, &tags, &state),
            Release::NotYet
        );
        assert_eq!(
            first_release(Some(10), 90, 110, &tags, &state),
            Release::Unknown,
            "fetched after the read"
        );
        // Not on the stored chain.
        assert_eq!(first_release(None, 60, 60, &tags, &state), Release::Unknown);
        // A cut list: tags older than its end are missing.
        let cut = TagState {
            complete_from_ms: Some(40),
            ..state.clone()
        };
        assert_eq!(
            first_release(Some(6), 12, 12, &tags, &cut),
            Release::Unknown
        );
        assert_eq!(
            first_release(Some(10), 60, 60, &tags, &cut),
            Release::NotYet
        );
        // A tag not placed yet, published after the landing, may hold it.
        let mut unplaced = tags.to_vec();
        unplaced[2].base_seq = None;
        assert_eq!(
            first_release(Some(6), 12, 12, &unplaced, &state),
            Release::Unknown
        );
        // One published before the landing cannot.
        assert_eq!(
            first_release(Some(9), 35, 35, &unplaced, &state),
            tagged("v1.1.0", false)
        );
        // Never read, or a repo with nothing to release.
        let never = TagState {
            bare: None,
            source: None,
            synced_ms: None,
            complete_from_ms: None,
            only_prereleases: false,
        };
        assert_eq!(
            first_release(Some(5), 5, 5, &tags, &never),
            Release::Unknown
        );
        let none = TagState {
            source: Some(TagSource::None),
            ..state
        };
        assert_eq!(first_release(None, 5, 5, &[], &none), Release::NoReleases);
    }

    /// A list of releases cut from a real read (NEX-313), and, for cli/cli,
    /// the real first-parent chain from the tip: `(oid, landed_at_ms)`,
    /// newest first, with the commit time as the landing time.
    struct Real {
        state: TagState,
        tags: Vec<Tag>,
        chain: Vec<(String, i64)>,
    }

    fn real(name: &str) -> Real {
        let path = format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"));
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let text = |v: &serde_json::Value| v.as_str().unwrap().to_owned();
        let num = |v: &serde_json::Value| v.as_i64().unwrap();
        Real {
            state: TagState {
                bare: None,
                source: TagSource::parse(v["source"].as_str().unwrap()),
                synced_ms: Some(num(&v["read_ms"])),
                complete_from_ms: Some(num(&v["complete_from_ms"])),
                only_prereleases: false,
            },
            tags: v["tags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| Tag {
                    name: text(&t["name"]),
                    commit_oid: text(&t["commit_oid"]),
                    at_ms: num(&t["at_ms"]),
                    prerelease: t["prerelease"].as_bool().unwrap(),
                    latest: false,
                })
                .collect(),
            chain: v["chain"].as_array().map_or_else(Vec::new, |c| {
                c.iter()
                    .map(|c| (text(&c["oid"]), num(&c["landed_at_ms"])))
                    .collect()
            }),
        }
    }

    impl Real {
        /// The tags as stored, each at the place `base` gives by name
        /// (`None`: not placed), moving by name as the sync marks them.
        fn stored(&self, base: impl Fn(&str) -> Option<i64>) -> Vec<StoredTag> {
            self.tags
                .iter()
                .map(|t| StoredTag {
                    moving: moving_name(&t.name),
                    base_seq: base(&t.name).filter(|_| !moving_name(&t.name)),
                    branch_point: None,
                    tag: t.clone(),
                })
                .collect()
        }

        /// The chain number of `oid` on the fixture's chain, numbered from
        /// 1 at its oldest commit.
        fn seq(&self, oid: &str) -> Option<i64> {
            let i = self.chain.iter().position(|(o, _)| o == oid)?;
            Some((self.chain.len() - i) as i64)
        }

        fn landed(&self, seq: i64) -> Option<i64> {
            let i = self.chain.len().checked_sub(usize::try_from(seq).ok()?)?;
            self.chain.get(i).map(|(_, at)| *at)
        }
    }

    fn waiting(r: &Unreleased) -> Option<(&str, bool, u64)> {
        match r {
            Unreleased::Known(w) => Some((w.tag.as_str(), w.prerelease, w.commits)),
            _ => None,
        }
    }

    /// cli/cli on 2026-11-08: every release is on trunk's first-parent
    /// chain. 18 first-parent commits lie above v2.103.3, as the walk from
    /// trunk's tip finds (GitHub's compare counts 71: it also counts the
    /// commits inside each merged PR). v2.102.1 is not placed, but it was
    /// published before the oldest of them landed: it cannot hold one.
    #[test]
    fn cli_waits_eighteen_commits_since_its_newest_release() {
        let r = real("releases_cli_cli.json");
        let top = r.chain.len() as i64;
        let tags = r.stored(|name| {
            let t = r.tags.iter().find(|t| t.name == name)?;
            r.seq(&t.commit_oid)
        });
        assert_eq!(tags.iter().filter(|t| t.base_seq.is_none()).count(), 1);
        let base = newest_holding(&tags).unwrap().base_seq.unwrap();
        let got = unreleased(
            &tags,
            &r.state,
            Some(top),
            Some((Some(top), 0)),
            r.landed(base + 1),
        );
        let Unreleased::Known(w) = &got else {
            panic!("{got:?}");
        };
        assert_eq!(
            (w.tag.as_str(), w.prerelease, w.commits),
            ("v2.103.3", false, 18)
        );
        assert_eq!(w.oldest_landed_ms, Some(r.chain[17].1));
        let published = r.tags.iter().find(|t| t.name == "v2.103.3").unwrap().at_ms;
        assert_eq!(w.released_at_ms, Some(published));

        // Not placed yet, v2.103.3 may hold more than v2.103.2 does: it
        // was published after the oldest commit above v2.103.2 landed.
        let unplaced = r.stored(|name| {
            let t = r
                .tags
                .iter()
                .find(|t| t.name == name && name != "v2.103.3")?;
            r.seq(&t.commit_oid)
        });
        let base = newest_holding(&unplaced).unwrap().base_seq.unwrap();
        assert_eq!(
            unreleased(
                &unplaced,
                &r.state,
                Some(top),
                Some((Some(top), 0)),
                r.landed(base + 1)
            ),
            Unreleased::Unknown(NotKnown::Unplaced("v2.103.3".into()))
        );
        // The oldest landing above it is not stored: any unplaced release
        // may hold it.
        assert_eq!(
            unreleased(&tags, &r.state, Some(top), Some((Some(top), 0)), None),
            Unreleased::Unknown(NotKnown::Unplaced("v2.102.1".into()))
        );
    }

    /// neovim/neovim: `nightly` (a pre-release) and `stable` are
    /// re-published at new commits; both have no digit, so neither counts.
    /// v0.12.6 is on the release-0.12 line and holds no commit of the
    /// stored chain (0). No release in reach holds one: not known, never
    /// "0 since nightly".
    #[test]
    fn a_moving_newest_release_never_counts() {
        let r = real("releases_neovim_neovim.json");
        assert!(r.tags[0].name == "nightly" && r.tags[0].prerelease);
        let tags = r.stored(|name| Some(if name == "nightly" { 40 } else { 0 }));
        assert!(tags.iter().all(|t| t.moving == (t.tag.name != "v0.12.6")));
        assert_eq!(
            unreleased(&tags, &r.state, Some(40), Some((Some(40), 0)), Some(1)),
            Unreleased::Unknown(NotKnown::NoneInReach)
        );
    }

    /// #1028: the last release is from before the reach and keeps its
    /// place. When the landing after it is stored no more, no release in
    /// reach holds a commit: the list of releases is not the cause.
    #[test]
    fn an_old_release_that_kept_its_place_is_not_a_cut_list() {
        const DAY: i64 = 86_400_000;
        let read = 100 * DAY;
        let of = |age: i64, landed: Option<i64>| {
            let tag = Tag {
                name: "v1".into(),
                commit_oid: "a".repeat(40),
                at_ms: read - age * DAY,
                prerelease: false,
                latest: true,
            };
            let tags = [StoredTag {
                tag,
                moving: false,
                base_seq: Some(5),
                branch_point: None,
            }];
            let state = TagState {
                bare: None,
                source: Some(TagSource::Releases),
                synced_ms: Some(read),
                complete_from_ms: Some(0),
                only_prereleases: false,
            };
            unreleased(&tags, &state, Some(12), Some((Some(12), 0)), landed)
        };
        let unknown = Unreleased::Unknown;
        assert_eq!(of(45, None), unknown(NotKnown::NoneInReach));
        assert_eq!(of(20, None), unknown(NotKnown::Cut));
        let Unreleased::Known(w) = of(45, Some(read - 44 * DAY)) else {
            panic!("the landing after it is stored");
        };
        assert_eq!((w.tag.as_str(), w.commits), ("v1", 7));
    }

    /// vercel/next.js: the newest release by place is a pre-release from
    /// the default branch; the stable patches published the same day sit
    /// on release lines (0) and hold none of it.
    #[test]
    fn a_pre_release_can_be_the_newest() {
        let r = real("releases_vercel_next_js.json");
        let tags = r.stored(|name| {
            let n: i64 = name.strip_prefix("v16.5.0-canary.")?.parse().ok()?;
            Some(n * 10)
        });
        let tags: Vec<StoredTag> = tags
            .into_iter()
            .map(|mut t| {
                t.base_seq = t.base_seq.or(Some(0));
                t
            })
            .collect();
        let oldest = r.tags[0].at_ms + 60_000;
        let got = unreleased(
            &tags,
            &r.state,
            Some(443),
            Some((Some(443), 0)),
            Some(oldest),
        );
        assert_eq!(waiting(&got), Some(("v16.5.0-canary.44", true, 3)));

        // Read at 19:00 on 2026-11-03, the newest by date is v16.4.5, a
        // patch whose line left the default branch below canary.38: it
        // holds less, so the count is since canary.38.
        let at = |name: &str| r.tags.iter().find(|t| t.name == name).unwrap().at_ms;
        let then = at("v16.4.5") + 21 * 60_000;
        let earlier: Vec<StoredTag> = tags
            .into_iter()
            .filter(|t| t.tag.at_ms <= then)
            .map(|mut t| {
                if t.tag.name == "v16.4.5" {
                    t.base_seq = Some(300);
                }
                t
            })
            .collect();
        assert_eq!(
            earlier.iter().max_by_key(|t| t.tag.at_ms).unwrap().tag.name,
            "v16.4.5"
        );
        let state = TagState {
            synced_ms: Some(then),
            ..r.state.clone()
        };
        let got = unreleased(
            &earlier,
            &state,
            Some(385),
            Some((Some(385), 0)),
            Some(oldest),
        );
        assert_eq!(waiting(&got), Some(("v16.5.0-canary.38", true, 5)));
    }

    /// renovatebot/renovate releases several times a day: gic's 200
    /// releases reach back only to 2026-10-13, so the list is complete from
    /// then. A release missing from it cannot hold a commit that landed
    /// later, so the count stands; one that landed before the cut may be
    /// in a missing release: not known.
    #[test]
    fn a_cut_list_counts_only_commits_that_landed_after_its_end() {
        let r = real("releases_renovatebot_renovate.json");
        let from = r.state.complete_from_ms.unwrap();
        assert!(
            from > tags_from(r.state.synced_ms.unwrap()),
            "the list is cut"
        );
        // Each release cut the tip of its time: newest highest.
        let tags = r.stored(|name| {
            let i = r.tags.iter().position(|t| t.name == name)? as i64;
            Some(100 - i)
        });
        let got = unreleased(
            &tags,
            &r.state,
            Some(103),
            Some((Some(103), 0)),
            Some(from + 1),
        );
        assert_eq!(waiting(&got), Some((r.tags[0].name.as_str(), false, 3)));
        assert_eq!(
            unreleased(
                &tags,
                &r.state,
                Some(103),
                Some((Some(103), 0)),
                Some(from - 1)
            ),
            Unreleased::Unknown(NotKnown::Cut)
        );
        // The oldest commit above is not stored: when it landed is not
        // known, so the cut may hide its release.
        assert_eq!(
            unreleased(&tags, &r.state, Some(103), Some((Some(103), 0)), None),
            Unreleased::Unknown(NotKnown::Cut)
        );
    }

    /// git/git has no GitHub Release: gic uses its tags, whose time is a
    /// commit time, not a release time. The count stands; the time goes.
    #[test]
    fn a_repo_with_tags_only_has_no_release_time() {
        let r = real("tags_git_git.json");
        assert_eq!(r.state.source, Some(TagSource::Tags));
        // v2.56.0 tops the rc tags of its line.
        let tags = r.stored(|name| match name {
            "v2.56.0" => Some(30),
            "v2.56.0-rc2" => Some(25),
            "v2.56.0-rc1" => Some(20),
            _ => Some(15),
        });
        let oldest = r.tags[0].at_ms + 60_000;
        let got = unreleased(&tags, &r.state, Some(37), Some((Some(37), 0)), Some(oldest));
        let Unreleased::Known(w) = &got else {
            panic!("{got:?}");
        };
        assert_eq!(
            (w.tag.as_str(), w.commits, w.released_at_ms),
            ("v2.56.0", 7, None)
        );
        let release = Release::Tag {
            name: "v2.56.0".into(),
            prerelease: false,
        };
        assert_eq!(released_after(&release, 0, &tags, &r.state), None);
        let releases = TagState {
            source: Some(TagSource::Releases),
            ..r.state.clone()
        };
        let at = tags[0].tag.at_ms;
        assert_eq!(released_after(&release, at - 5, &tags, &releases), Some(5));
        // Published before it landed (cut on another line): no time.
        assert_eq!(released_after(&release, at + 5, &tags, &releases), None);
    }

    /// Before any read, with nothing to release, with nothing landed, and
    /// with a chain behind the newest landing, no count shows; a release
    /// at the tip gives 0, whatever is unplaced.
    #[test]
    fn unreleased_says_why_it_is_not_known() {
        let r = real("releases_cli_cli.json");
        let tags = r.stored(|_| Some(5));
        let never = TagState {
            bare: None,
            source: None,
            synced_ms: None,
            complete_from_ms: None,
            only_prereleases: false,
        };
        let some = Some((Some(9), 0));
        assert_eq!(
            unreleased(&tags, &never, Some(9), some, None),
            Unreleased::Unknown(NotKnown::NotRead)
        );
        let none = TagState {
            source: Some(TagSource::None),
            ..r.state.clone()
        };
        assert_eq!(
            unreleased(&[], &none, Some(9), some, None),
            Unreleased::NoReleases
        );
        assert_eq!(
            unreleased(&tags, &r.state, Some(9), None, None),
            Unreleased::Unknown(NotKnown::Quiet)
        );
        assert_eq!(
            unreleased(&tags, &r.state, Some(9), Some((None, 0)), None),
            Unreleased::Unknown(NotKnown::Behind)
        );
        assert_eq!(
            unreleased(&tags, &r.state, None, some, None),
            Unreleased::Unknown(NotKnown::Behind)
        );
        // Review of #472: a walk below the chain (NEX-175) put the tip on
        // it after the last read of releases: a release since may hold it.
        let read = r.state.synced_ms.unwrap();
        let landed = |at| Some((Some(9), at));
        let oldest = Some(read - 60_000);
        assert_eq!(
            unreleased(&tags, &r.state, Some(9), landed(read + 1), oldest),
            Unreleased::Unknown(NotKnown::Behind)
        );
        assert_eq!(
            waiting(&unreleased(&tags, &r.state, Some(9), landed(read), oldest)),
            Some(("v2.103.3", false, 4))
        );
        // The oldest waiting commit's landing is not stored (pruned, or
        // never listed): a release older than the list may hold it.
        assert_eq!(
            unreleased(&tags, &r.state, Some(9), landed(read), None),
            Unreleased::Unknown(NotKnown::Cut)
        );
        let mut at_tip = r.stored(|_| None);
        at_tip[0].base_seq = Some(9);
        assert_eq!(
            waiting(&unreleased(&at_tip, &r.state, Some(9), some, None)),
            Some(("v2.103.3", false, 0))
        );
    }

    #[test]
    fn names_without_a_digit_move() {
        for name in ["nightly", "stable", "latest", "canary", "edge"] {
            assert!(moving_name(name), "{name}");
        }
        for name in ["v1.2.3", "2026-09-26", "release-7", "next@15.0.0-canary.3"] {
            assert!(!moving_name(name), "{name}");
        }
    }

    /// New commits are numbered above the commit where the read meets the
    /// stored chain; a force push cuts the rows above that commit; a read
    /// that meets nothing replaces the chain.
    #[test]
    fn the_chain_grows_from_the_commit_where_the_read_meets_it() {
        let stored: HashMap<String, i64> = [
            ("a".repeat(40), 1),
            ("b".repeat(40), 2),
            ("c".repeat(40), 3),
        ]
        .into_iter()
        .collect();
        let o = |c: char| c.to_string().repeat(40);
        let read =
            |oids: &str| -> Vec<MainCommit> { oids.chars().map(|x| c(&o(x), None)).collect() };
        // Two commits on top of c.
        let u = extend_chain(&stored, Some(3), &read("edc"));
        assert_eq!(
            (u.reset, u.cut_above, u.rows),
            (false, None, vec![(o('e'), 5), (o('d'), 4)])
        );
        // A force push from b: c goes.
        let u = extend_chain(&stored, Some(3), &read("xb"));
        assert_eq!(
            (u.reset, u.cut_above, u.rows),
            (false, Some(2), vec![(o('x'), 3)])
        );
        // Nothing new.
        let u = extend_chain(&stored, Some(3), &read("cb"));
        assert_eq!(u, ChainUpdate::default());
        // No stored commit in the read: start again from 1.
        let u = extend_chain(&stored, Some(3), &read("zy"));
        assert_eq!(
            (u.reset, u.cut_above, u.rows),
            (true, None, vec![(o('z'), 2), (o('y'), 1)])
        );
        let u = extend_chain(&HashMap::new(), None, &read("zy"));
        assert!(!u.reset);
        assert_eq!(u.rows, vec![(o('z'), 2), (o('y'), 1)]);
    }

    fn results(line: &str) -> std::collections::BTreeMap<i64, Finished> {
        // One char per chain number from 1: `+` green, `r` green on a
        // re-run after a failed attempt, `x` red, `.` no run.
        line.chars()
            .enumerate()
            .filter(|(_, c)| *c != '.')
            .map(|(i, c)| {
                (
                    i as i64 + 1,
                    Finished {
                        green: c == '+' || c == 'r',
                        retried: c == 'r',
                        created_at_ms: 100 + i as i64,
                    },
                )
            })
            .collect()
    }

    /// NEX-68: the range runs from the last green run to the first red
    /// one; commits without a run join it; the walk back stops where the
    /// stored runs stop being complete; "green again" is the first green
    /// run after.
    #[test]
    fn a_streak_reaches_back_to_the_last_green_run() {
        let r = results("++.x.xx+x");
        // 1 2 3 4 5 6 7 8 9
        assert_eq!(
            streak(&r, 4, 0),
            Streak {
                first_red: 4,
                last_green: Some(2),
                green_again: Some(8),
                green_on_retry: None,
                still_red: false,
                newest: 8,
            },
            "first failure at 4, the commit without a run joins the range"
        );
        assert_eq!(
            streak(&r, 7, 0),
            Streak {
                first_red: 4,
                last_green: Some(2),
                green_again: Some(8),
                green_on_retry: None,
                still_red: false,
                newest: 8,
            },
            "red since 4"
        );
        assert_eq!(
            streak(&r, 9, 0),
            Streak {
                first_red: 9,
                last_green: Some(8),
                green_again: None,
                green_on_retry: None,
                still_red: false,
                newest: 9,
            },
            "no newer run: neither green again nor still red"
        );
        // Runs created before 105 may miss others: 4 is the oldest
        // trusted, so no green run is known.
        assert_eq!(
            streak(&r, 7, 105),
            Streak {
                first_red: 6,
                last_green: None,
                green_again: Some(8),
                green_on_retry: None,
                still_red: false,
                newest: 8,
            }
        );
        let r = results("+xxx");
        assert!(streak(&r, 2, 0).still_red);
        assert_eq!(streak(&results("xx"), 2, 0).last_green, None, "never green");
    }

    /// NEX-335 (astral-sh/uv da84b72aa): a run that passed only on a
    /// re-run is not "green again": the same code failed first. The
    /// streak names it apart, and "green again" waits for a run that
    /// passed at once.
    #[test]
    fn a_pass_on_a_rerun_is_not_green_again() {
        let r = results("+xrx+");
        let s = streak(&r, 2, 0);
        assert_eq!(
            (s.green_on_retry, s.green_again, s.still_red),
            (Some(3), Some(5), false)
        );
        let s = streak(&results("+xxr"), 2, 0);
        assert_eq!(
            (s.green_on_retry, s.green_again, s.still_red),
            (Some(4), None, false),
            "green on its re-run, so not still red"
        );
    }

    /// Review of #707: a reverted change whose place is not known can be a
    /// later published release's own, also when one published before holds
    /// more of the chain: that head's list is not whole.
    #[test]
    fn a_reverted_change_not_placed_leaves_no_head_whole() {
        let tag = |name: &str, at_ms, base| StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: "a".repeat(40),
                at_ms,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(base),
            branch_point: None,
        };
        let tags = [tag("v0", 1, 1), tag("n1", 2, 4), tag("v1", 3, 2)];
        let chain = |placed: Placement| {
            let own = |seq, name: &str| ChainCommit {
                seq,
                pr: Some(PrLink::None),
                placed: Some(Placement::Release(Release::Tag {
                    name: name.into(),
                    prerelease: false,
                })),
            };
            let mut at_2 = own(2, "n1");
            at_2.placed = Some(placed);
            [own(1, "v0"), at_2, own(3, "n1"), own(4, "n1")]
        };
        let n1 = Placement::Release(Release::Tag {
            name: "n1".into(),
            prerelease: false,
        });
        for (placed, whole) in [
            (n1, true),
            (Placement::Reverted, true),
            (Placement::RevertReverted, false),
            (Placement::RevertUndoneNotKnown, false),
            (Placement::RevertReleaseNotKnown, false),
            (Placement::RevertNotKnown, false),
        ] {
            let fixed = release_fixes(
                &tags[2..],
                &tags,
                &chain(placed.clone()),
                &HashMap::new(),
                &HashSet::new(),
            );
            assert_eq!(fixed[0].whole, whole, "{placed:?}");
        }
    }

    /// A chain commit as the fixtures below give it: its number and its
    /// landing.
    type Raw = (i64, Option<(PrLink, i64, i64)>);

    fn placed_chain(chain: &[Raw], tags: &[StoredTag], state: &TagState) -> Vec<ChainCommit> {
        let none = RepoReverts::default();
        chain
            .iter()
            .map(|(seq, l)| ChainCommit::new(&format!("{seq:040x}"), *seq, *l, tags, state, &none))
            .collect()
    }

    fn fixes_of(
        placed: &[StoredTag],
        tags: &[StoredTag],
        state: &TagState,
        chain: &[Raw],
        closes: &HashMap<u64, Vec<(String, u64)>>,
        read: &HashSet<u64>,
    ) -> Vec<ReleaseFixes> {
        let chain = placed_chain(chain, tags, state);
        release_fixes(placed, tags, &chain, closes, read)
    }

    /// NEX-426: the issues each release fixed, from the PRs of its own
    /// commits (the rows' first-release rule). Whole only when the
    /// release below bounds it, every commit between is a stored landing
    /// with a known PR link and first release, and every PR's closing
    /// links are read; else the issues known, and "not whole".
    #[test]
    fn a_release_lists_the_issues_its_own_prs_close() {
        use std::collections::{HashMap, HashSet};
        let state = TagState {
            bare: None,
            source: Some(TagSource::Releases),
            synced_ms: Some(1_000),
            complete_from_ms: Some(0),
            only_prereleases: false,
        };
        let tags = vec![
            stored("v0.9.0", 5, Some(0), false),
            stored("v1.0.0", 10, Some(4), false),
            stored("v1.1.0", 20, Some(8), false),
        ];
        let placed: Vec<StoredTag> = tags[1..].to_vec();
        // Seqs 1 to 10, newest first: PR n+100 at seq n; seq 6 a push.
        let chain = |skip: &[i64], unknown: &[i64]| -> Vec<Raw> {
            (1..=10)
                .rev()
                .filter(|s| !skip.contains(s))
                .map(|s| {
                    let pr = match s {
                        6 => PrLink::None,
                        s if unknown.contains(&s) => PrLink::Unknown,
                        s => PrLink::Pr(100 + s as u64),
                    };
                    (s, Some((pr, s, 50)))
                })
                .collect()
        };
        let closes: HashMap<u64, Vec<(String, u64)>> = [
            (105, vec![("o/r".to_owned(), 1)]),
            (107, vec![("o/r".to_owned(), 2), ("O/R".to_owned(), 1)]),
            (103, vec![("x/y".to_owned(), 9)]),
        ]
        .into();
        let all: HashSet<u64> = (101..=110).collect();
        let fixed = fixes_of(&placed, &tags, &state, &chain(&[], &[]), &closes, &all);
        // v1.0.0 (seqs 1 to 4): v0.9.0 holds none of the chain, so it
        // bounds nothing: older commits may be v1.0.0's.
        assert_eq!(fixed[0].issues, vec![("x/y".to_owned(), 9)]);
        assert!(!fixed[0].whole);
        // v1.1.0 (seqs 5 to 8): bounded by v1.0.0, each PR read; #1 once,
        // as the newest commit names it.
        assert_eq!(
            fixed[1].issues,
            vec![("o/r".to_owned(), 2), ("O/R".to_owned(), 1)]
        );
        assert!(fixed[1].whole);
        // A PR whose links were not read: the issues known, not whole.
        let mut some: HashSet<u64> = all.clone();
        some.remove(&108);
        let fixed = fixes_of(&placed, &tags, &state, &chain(&[], &[]), &closes, &some);
        assert_eq!(fixed[1].issues.len(), 2);
        assert!(!fixed[1].whole);
        // A commit not stored on the chain, a landing with no stored
        // link, or one whose PR is not known: not whole.
        for (skip, unknown) in [(&[7][..], &[][..]), (&[][..], &[7][..])] {
            let fixed = fixes_of(&placed, &tags, &state, &chain(skip, unknown), &closes, &all);
            assert!(!fixed[1].whole, "skip {skip:?}, unknown {unknown:?}");
        }
        let mut no_landing = chain(&[], &[]);
        no_landing[3].1 = None;
        let fixed = fixes_of(&placed, &tags, &state, &no_landing, &closes, &all);
        assert!(!fixed[1].whole, "a chain commit with no landing");
        // A tag not placed yet, published after a commit landed, may hold
        // it: its first release is not known.
        let mut later = tags.clone();
        // The store lists tags by publish time.
        later.insert(1, stored("v1.0.1", 7, None, false));
        let fixed = fixes_of(&placed, &later, &state, &chain(&[], &[]), &closes, &all);
        assert!(!fixed[1].whole);
        // None known and not whole: an empty, not-whole list, never 0.
        let fixed = fixes_of(
            &placed,
            &tags,
            &state,
            &chain(&[], &[]),
            &HashMap::new(),
            &HashSet::new(),
        );
        assert!(fixed[1].issues.is_empty() && !fixed[1].whole);
    }

    /// #613 (live, cli/cli): the stored chain starts at the oldest
    /// landing, not at 1 (the prune drops the rows below it). A release
    /// before it that holds the chain's lowest row bounds it; one whose
    /// base is below that row does not. Every PR read: whole.
    #[test]
    fn a_pruned_chain_still_bounds_a_release() {
        use std::collections::{HashMap, HashSet};
        let state = TagState {
            bare: None,
            source: Some(TagSource::Releases),
            synced_ms: Some(1_000),
            complete_from_ms: Some(0),
            only_prereleases: false,
        };
        // Seqs 1 to 3 were pruned.
        let chain: Vec<Raw> = (4..=10)
            .rev()
            .map(|s| (s, Some((PrLink::Pr(100 + s as u64), s, 50))))
            .collect();
        let closes: HashMap<u64, Vec<(String, u64)>> = [(106, vec![("o/r".to_owned(), 6)])].into();
        let all: HashSet<u64> = (101..=110).collect();
        let tags = vec![
            stored("v1.0.0", 5, Some(4), false),
            stored("v1.1.0", 10, Some(8), false),
        ];
        let fixed = fixes_of(&tags[1..], &tags, &state, &chain, &closes, &all);
        assert_eq!(fixed[0].issues, vec![("o/r".to_owned(), 6)]);
        assert!(fixed[0].whole, "v1.0.0 holds the lowest stored row");
        let below = vec![
            stored("v1.0.0", 5, Some(3), false),
            stored("v1.1.0", 10, Some(8), false),
        ];
        let fixed = fixes_of(&below[1..], &below, &state, &chain, &closes, &all);
        assert!(!fixed[0].whole, "seq 4 may be v1.1.0's");
        let mut gap = chain.clone();
        gap.retain(|c| c.0 != 6);
        let fixed = fixes_of(&tags[1..], &tags, &state, &gap, &closes, &all);
        assert!(!fixed[0].whole, "a gap in the stored chain");
        // A chain commit with no stored landing that a release published
        // before holds is that release's: it says nothing of v1.1.0
        // (cli/cli seq 47 under v2.104.0). One above that release's base
        // may be v1.1.0's.
        for (seq, whole) in [(4, true), (5, false)] {
            let mut no_landing = chain.clone();
            no_landing.iter_mut().find(|c| c.0 == seq).unwrap().1 = None;
            let fixed = fixes_of(&tags[1..], &tags, &state, &no_landing, &closes, &all);
            assert_eq!(fixed[0].whole, whole, "no landing at {seq}");
        }
    }

    /// Review of NEX-426: a release's commits are those whose first
    /// release it is, by publish order, as the rows say. v2.0.0 was
    /// published before the patch v1.9.1, which tags an older commit
    /// (base 4): commits 3 and 4 first shipped in v2.0.0, so its list has
    /// their issues and stays whole; v1.9.1 shipped nothing first. And
    /// only the PRs of the releases asked for are read.
    #[test]
    fn a_later_patch_release_takes_no_commit_from_the_release_before() {
        use std::collections::{HashMap, HashSet};
        let state = TagState {
            bare: None,
            source: Some(TagSource::Releases),
            synced_ms: Some(1_000),
            complete_from_ms: Some(0),
            only_prereleases: false,
        };
        let tags = vec![
            stored("v1.0.0", 5, Some(2), false),
            stored("v2.0.0", 10, Some(8), false),
            stored("v1.9.1", 20, Some(4), false),
        ];
        let chain: Vec<Raw> = (1..=8)
            .rev()
            .map(|s| (s, Some((PrLink::Pr(100 + s as u64), s, 50))))
            .collect();
        let closes: HashMap<u64, Vec<(String, u64)>> = [
            (103, vec![("o/r".to_owned(), 3)]),
            (104, vec![("o/r".to_owned(), 4)]),
            (106, vec![("o/r".to_owned(), 6)]),
        ]
        .into();
        let read: HashSet<u64> = (101..=108).collect();
        let placed = vec![tags[1].clone(), tags[2].clone()];
        let fixed = fixes_of(&placed, &tags, &state, &chain, &closes, &read);
        assert_eq!(
            fixed[0].issues,
            vec![
                ("o/r".to_owned(), 6),
                ("o/r".to_owned(), 4),
                ("o/r".to_owned(), 3)
            ]
        );
        assert!(fixed[0].whole);
        assert!(fixed[1].issues.is_empty() && fixed[1].whole);
        let prs: Vec<u64> = release_prs(&placed[..1], &placed_chain(&chain, &tags, &state))
            .into_iter()
            .collect();
        assert_eq!(prs, [103, 104, 105, 106, 107, 108]);
    }
}
