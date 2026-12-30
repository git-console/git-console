//! Release rhythm beside "not released" (#669 item 2, doc 70 part 1, doc
//! 72 section 3): how often the repo starts a new line of stable
//! releases. It answers "when does it ship?". A number about one repo,
//! never about a person.
//!
//! The rule, in one place for the views and the records (#879, founder
//! 2026-12-08):
//! - The samples are the gaps between the starts of the repo's release
//!   lines, by publish time, in the stored list of its published GitHub
//!   Releases (`release_tags`), by `stats::Measure` with `RULE`. The read
//!   goes on past the reach until the list holds `READ_LINES` batches of
//!   releases that can start a line (`read_enough`), whatever their age,
//!   at most 4 pages: the window comes from the data, not from the
//!   calendar. Only the part of the list that ngt read whole counts: from
//!   `tags_complete_from_ms` to the read. A list that was never read gives
//!   no number, never "no releases".
//! - Only stable releases count. A prerelease is left out and counted
//!   apart (`prerelease`). ngt never stores a draft. A moving tag
//!   (nightly, latest) is left out (`moving`).
//! - A line, by one rule for the whole repo (`by_version`, re-review of
//!   #979): when every stable release in the whole part that does not
//!   move has a name that parses as semver (`semver`: `v1.35.8`,
//!   `1.35.8`), each belongs to the line of its `major.minor`. Else each
//!   belongs to the line of its branch point, where it left the default
//!   branch, whatever its name: yt-dlp's `2025.09.26` is not semver and
//!   its `2025.10.14` is, but each is cut from the branch. The branch
//!   point is GitHub's count of the branch commits the release holds
//!   (`landed::BranchPoint`: the tip's count less `aheadBy`, which stays
//!   the same when the tip moves), for every release, in the reach and
//!   before it (final review of #979). The stored chain is never a line
//!   key: its prune removes rows while a release on them is still in the
//!   window, and its places are not GitHub's counts. Rows stay keyed on
//!   stable IDs: the name only decides the line.
//! - A line starts at its first stable release in the whole part. A later
//!   release of the line is left out (`patch`). A line whose first release
//!   may be before the whole part is not known, and is left out, never
//!   guessed (`unknown_line`): a semver line whose first release there is
//!   not its `.0`; a branch point dated up to the start of the whole part
//!   (GitHub's `history(until:)`, `BranchPoint::known`).
//! - A semver line first seen at a patch, with a higher version than the
//!   lowest line start, started in the window at a time not known (its
//!   `.0` is only a prerelease, or was deleted): no number
//!   (`UnknownLineInside`), never a gap stretched over it. A line with a
//!   lower version (a backport: kubernetes 1.31 to 1.33 beside 1.34)
//!   started before the window.
//! - Line starts published within `BATCH_MS` of the one before are one
//!   batch (`same_hour`): a repo that starts several packages or lines at
//!   once releases once (doc 70: grafana's "16 m" was patch batches).
//! - A repo that has no release and no tag says nothing. A repo with
//!   only git tags has no release times (a tag's time is its commit's):
//!   no number. A release in the window whose branch point is not read
//!   yet can start a line or not: no number.
//! - Under 5 line starts (`RULE.value_from` gaps: doc 72 section 3, n ≥ 5,
//!   and the mockup's "last gaps 7 7 6 7 d"), or with a 75th percentile
//!   over `SPREAD_MAX` times the 25th (the gaps are not even: doc 70,
//!   "about every" only with even gaps), no number.
//! - The time since the last line start is as of the read, never a guess
//!   about now: a release can have come since.

use std::collections::{BTreeMap, HashSet};

use crate::landed::{StoredTag, Tag, TagSource, TagState, is_prerelease, moving_name};
use crate::stats::{Measure, Rule, Sample, Window};

/// The rule of a repo's release gap: the median and the spread from 4
/// gaps, so 5 line starts (doc 72 section 3: n ≥ 5). The 90th percentile
/// is not shown.
pub const RULE: Rule = Rule {
    name: "release_gap",
    value_from: 4,
    spread_from: 4,
    p90_from: 10,
};

/// A 75th percentile over this many times the 25th: the gaps are too
/// uneven to say "about every".
pub const SPREAD_MAX: i64 = 3;

/// Releases this close to the one before are one batch.
pub const BATCH_MS: i64 = 3_600_000;

/// A read of releases goes on past the reach until its list holds this
/// many batches of releases that can start a line (`read_enough`, #879):
/// 6 line starts give 5 gaps, one more than `RULE` needs. It stops at the
/// page cap first.
pub const READ_LINES: usize = 6;

/// The most branch points that one query reads (#879): 1 point and about
/// 1.6 to 1.8 s for 25 on kubernetes/kubernetes (2026-12-08).
pub const COMPARE_MAX: usize = 25;

/// Where the samples come from: the stored list of the repo's published
/// GitHub Releases.
pub const SOURCE: &str = "releases";

/// The words for `SOURCE`.
pub const SOURCE_WORDS: &str = "GitHub Releases";

const DAY_MS: i64 = 86_400_000;

/// A tag name that parses as semver (#879): `1.35.8` or `v1.35.8`, each
/// number without a leading zero, then the end or a part after `-` or
/// `+`. `(major, minor, patch)`. A name with another prefix (`pkg@1.2.3`,
/// `jq-1.8.1`) is not semver: ngt reads no package from a name.
pub fn semver(name: &str) -> Option<(u64, u64, u64)> {
    let rest = name.strip_prefix('v').unwrap_or(name);
    let end = rest.find(['-', '+']).unwrap_or(rest.len());
    let mut parts = rest[..end].split('.');
    let mut number = || -> Option<u64> {
        let p = parts.next()?;
        let digits = !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
        if !digits || (p.len() > 1 && p.starts_with('0')) {
            return None;
        }
        p.parse().ok()
    };
    let version = (number()?, number()?, number()?);
    parts.next().is_none().then_some(version)
}

/// The lines of a repo go by version (re-review of #979): every release
/// in `stable` has a semver name. `stable`: the stable releases in the
/// whole part that do not move. Else every release goes to the line of
/// its branch point, whatever its name: one repo, one rule.
pub fn by_version<'a>(stable: impl IntoIterator<Item = &'a Tag>) -> bool {
    stable.into_iter().all(|t| semver(&t.name).is_some())
}

/// A release moves (#879): its name has no digit, or it is in `moved`, the
/// names that the stored list holds as moving (`landed`'s rule for a
/// stored row). The read and the rows use the same rule.
pub fn moves(t: &Tag, moved: &HashSet<String>) -> bool {
    moving_name(&t.name) || moved.contains(&t.name)
}

/// A stable release that does not move can start a line (#879): when the
/// lines go by version (`by_version`), only a `.0`; else any.
fn can_start(t: &Tag, version: bool) -> bool {
    !version || semver(&t.name).is_some_and(|(_, _, patch)| patch == 0)
}

/// The read of releases, newest created first, can stop after `last`
/// (#879): it can start a line, and the list `tags` holds `READ_LINES`
/// batches of such releases. One more when the lines go by branch point:
/// the line of the oldest one read is not known. `moved`: as in `moves`.
pub fn read_enough(tags: &[Tag], last: &Tag, moved: &HashSet<String>) -> bool {
    let stable: Vec<&Tag> = (tags.iter())
        .filter(|t| !is_prerelease(t) && !moves(t, moved))
        .collect();
    let version = by_version(stable.iter().copied());
    if is_prerelease(last) || moves(last, moved) || !can_start(last, version) {
        return false;
    }
    let need = READ_LINES + usize::from(!version);
    let mut at: Vec<i64> = (stable.iter())
        .filter(|t| can_start(t, version))
        .map(|t| t.at_ms)
        .collect();
    at.sort_unstable();
    let mut batches = 0;
    let mut prev: Option<i64> = None;
    for a in at {
        if prev.is_none_or(|p| a - p >= BATCH_MS) {
            batches += 1;
        }
        prev = Some(a);
    }
    batches >= need
}

/// The kind of a line (#879): a semver `major.minor`, or the branch
/// commits a release holds.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Version,
    Point,
}

/// A line as a key: its kind and its numbers.
type Line = (Kind, u64, u64);

/// The line of stable release `t` and whether a first release of it in
/// the whole part starts it. `version`: the repo's lines go by version
/// (`by_version`); else by GitHub's branch point, in the reach and before
/// it alike (final review of #979). `None`: its branch point is not read
/// yet, so whether it can start a line is not known.
fn line_of(t: &StoredTag, version: bool) -> Option<(Line, bool)> {
    if version && let Some((major, minor, patch)) = semver(&t.tag.name) {
        return Some(((Kind::Version, major, minor), patch == 0));
    }
    let p = t.branch_point?;
    let commits = u64::try_from(p.commits).ok()?;
    Some(((Kind::Point, commits, 0), p.known?))
}

/// What ngt can say about how often a repo releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rhythm {
    /// The list of releases was never read.
    NotRead,
    /// The repo has no release and no tag: it says nothing.
    NoReleases,
    /// The repo has only git tags: no release times.
    TagsOnly,
    /// A release in the window of a repo whose lines go by branch point
    /// has no branch point read yet (#879): whether it starts a line is
    /// not known.
    Unplaced,
    /// A semver line first seen at a patch, with a higher version than
    /// the lowest line start (re-review of #979): it started in the window
    /// at a time not known, so a gap would stretch over it.
    UnknownLineInside,
    /// Releases of more than one repo: a rhythm is of one repo.
    MixedRepos,
    /// Under `RULE.value_from` gaps between line starts.
    TooFew,
    /// The 75th percentile is over `SPREAD_MAX` times the 25th.
    Uneven,
    Usual(Box<Usual>),
}

impl Rhythm {
    /// The record's word for why there is no number. `None` for a number,
    /// and for a repo with no releases: it says nothing.
    pub fn unknown_code(&self) -> Option<&'static str> {
        match self {
            Self::NoReleases | Self::Usual(_) => None,
            Self::NotRead => Some("not_read"),
            Self::TagsOnly => Some("tags_only"),
            Self::Unplaced => Some("unplaced"),
            Self::UnknownLineInside => Some("unknown_line_inside"),
            Self::MixedRepos => Some("mixed_repos"),
            Self::TooFew => Some("too_few"),
            Self::Uneven => Some("uneven"),
        }
    }
}

/// A repo's usual gap between the starts of its release lines, as of a
/// read of its list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usual {
    /// The median gap, and the 25th and 75th percentiles.
    pub p50_ms: i64,
    pub p25_ms: i64,
    pub p75_ms: i64,
    /// The measure they come from: its count, what was left out, its
    /// window (from `tags_complete_from_ms` to the read, #879: as far
    /// back as the read went for `READ_LINES` line starts).
    pub measure: Measure,
    /// The newest line start in the window, and its publish time.
    pub last_tag: String,
    pub last_at_ms: i64,
    /// When ngt read the list: every time here is as of it.
    pub read_ms: i64,
}

impl Usual {
    /// The gaps measured.
    pub fn gaps(&self) -> u64 {
        self.measure.n
    }

    /// The window's start: from here on the list is whole.
    pub fn from_ms(&self) -> i64 {
        self.measure.window.map_or(self.read_ms, |w| w.from_ms)
    }

    /// From the last line start to the read; never below 0.
    pub fn since_last_ms(&self) -> i64 {
        (self.read_ms - self.last_at_ms).max(0)
    }

    /// Releases left out for `why` (`prerelease`, `moving`, `patch`,
    /// `unknown_line`, `same_hour`). `off_main` is always 0 since the
    /// final review of #979: no line comes from the stored chain.
    pub fn left_out(&self, why: &str) -> u64 {
        self.measure.excluded.get(why).copied().unwrap_or(0)
    }

    /// `new release lines about every 7d · last one 4d before the read (6
    /// gaps, 31 days, GitHub Releases)` (founder, 2026-12-08: the number is
    /// the gap between line starts); from 60 days the window is in months,
    /// from 365 in years. Times are cut, never rounded up.
    pub fn words(&self, fit: Fit) -> String {
        let gaps = self.gaps();
        let mut text = format!(
            "new release lines about every {} · last one {} before the read",
            crate::time::age(self.p50_ms, 0),
            crate::time::age(self.since_last_ms(), 0),
        );
        let gaps = format!("{gaps} {}", if gaps == 1 { "gap" } else { "gaps" });
        let span = self.read_ms - self.from_ms();
        let window = match span / DAY_MS {
            0 => crate::time::age(span, 0),
            1 => "1 day".to_owned(),
            d if d < 60 => format!("{d} days"),
            d if d < 365 => format!("{} months", d / 30),
            d if d < 730 => "1 year".to_owned(),
            d => format!("{} years", d / 365),
        };
        match fit {
            Fit::Whole => text.push_str(&format!(" ({gaps}, {window}, {SOURCE_WORDS})")),
            Fit::NoSource => text.push_str(&format!(" ({gaps}, {window})")),
            Fit::CountOnly => text.push_str(&format!(" ({gaps})")),
        }
        text
    }
}

/// How much of the sentence fits (doc 70: at 80 columns the source goes
/// first, then the window; the count stays).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    Whole,
    NoSource,
    CountOnly,
}

/// The line starts of one repo's stored releases (#879), and what was
/// left out on the way.
struct Lines<'a> {
    /// Earliest first.
    starts: Vec<(u64, &'a StoredTag)>,
    excluded: BTreeMap<&'static str, u64>,
    from_ms: i64,
    read_ms: i64,
}

/// The line starts in the part of the list read whole, or why there is
/// no number.
fn lines<'a>(
    tags: impl IntoIterator<Item = (u64, &'a StoredTag)>,
    state: &TagState,
) -> Result<Lines<'a>, Rhythm> {
    let Some(read_ms) = state.synced_ms else {
        return Err(Rhythm::NotRead);
    };
    match state.source {
        None => return Err(Rhythm::NotRead),
        Some(TagSource::None) => return Err(Rhythm::NoReleases),
        Some(TagSource::Tags) => return Err(Rhythm::TagsOnly),
        Some(TagSource::Releases) => {}
    }
    let Some(from_ms) = state.complete_from_ms else {
        return Err(Rhythm::NotRead);
    };
    let mut excluded: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut stable: Vec<(u64, &StoredTag)> = Vec::new();
    // Only the part of the list read whole.
    for (repo, t) in tags.into_iter().filter(|(_, t)| t.tag.at_ms >= from_ms) {
        if is_prerelease(&t.tag) {
            *excluded.entry("prerelease").or_default() += 1;
        } else if t.moving {
            *excluded.entry("moving").or_default() += 1;
        } else {
            stable.push((repo, t));
        }
    }
    stable.sort_by(|a, b| (a.1.tag.at_ms, &a.1.tag.name).cmp(&(b.1.tag.at_ms, &b.1.tag.name)));
    let version = by_version(stable.iter().map(|(_, t)| &t.tag));
    // The first release of each line starts it, if the line is known.
    let mut seen: HashSet<Line> = HashSet::new();
    let mut starts: Vec<(u64, &StoredTag)> = Vec::new();
    let mut unknown: Vec<Line> = Vec::new();
    for (repo, t) in stable {
        let Some((line, known)) = line_of(t, version) else {
            return Err(Rhythm::Unplaced);
        };
        let why = if !seen.insert(line) {
            "patch"
        } else if !known {
            unknown.push(line);
            "unknown_line"
        } else {
            starts.push((repo, t));
            continue;
        };
        *excluded.entry(why).or_default() += 1;
    }
    // A semver line first seen at a patch, above the lowest line start:
    // it started in the window, at a time not known.
    let lowest = (starts.iter())
        .filter_map(|(_, t)| semver(&t.tag.name))
        .map(|(major, minor, _)| (major, minor))
        .min();
    if let Some(lowest) = lowest
        && version
        && (unknown.iter()).any(|&(_, major, minor)| (major, minor) > lowest)
    {
        return Err(Rhythm::UnknownLineInside);
    }
    Ok(Lines {
        starts,
        excluded,
        from_ms,
        read_ms,
    })
}

/// The names of the line starts, earliest first, for tests of the store.
#[cfg(test)]
pub(crate) fn line_starts<'a>(
    tags: impl IntoIterator<Item = (u64, &'a StoredTag)>,
    state: &TagState,
) -> Result<Vec<String>, Rhythm> {
    let l = lines(tags, state)?;
    Ok(l.starts.iter().map(|(_, t)| t.tag.name.clone()).collect())
}

/// The rhythm of one repo's stored releases. `tags`: each stored release
/// with the repo it is of (`release_tags`, any order); `state`: what the
/// store knows of the repo's list (`tag_state`).
pub fn of<'a>(tags: impl IntoIterator<Item = (u64, &'a StoredTag)>, state: &TagState) -> Rhythm {
    let Lines {
        starts,
        mut excluded,
        from_ms,
        read_ms,
    } = match lines(tags, state) {
        Ok(lines) => lines,
        Err(no_number) => return no_number,
    };
    // The first line start of each batch, and the gaps between batches.
    let mut samples = Vec::new();
    let mut batch: Option<i64> = None;
    let mut prev: Option<i64> = None;
    for (repo, t) in &starts {
        let at = t.tag.at_ms;
        if prev.is_some_and(|p| at - p < BATCH_MS) {
            *excluded.entry("same_hour").or_default() += 1;
        } else {
            if let Some(start) = batch {
                samples.push(Sample {
                    repo_db_id: *repo,
                    value: at - start,
                });
            }
            batch = Some(at);
        }
        prev = Some(at);
    }
    let Ok(measure) = Measure::of(RULE, SOURCE, samples) else {
        return Rhythm::MixedRepos;
    };
    let measure = measure.with_excluded(excluded).in_window(
        Window {
            from_ms,
            to_ms: read_ms,
        },
        Some(from_ms),
    );
    let (Some(p50_ms), Some(p25_ms), Some(p75_ms), Some(last)) =
        (measure.value, measure.p25, measure.p75, starts.last())
    else {
        return Rhythm::TooFew;
    };
    if p75_ms > p25_ms.saturating_mul(SPREAD_MAX) {
        return Rhythm::Uneven;
    }
    Rhythm::Usual(Box::new(Usual {
        p50_ms,
        p25_ms,
        p75_ms,
        measure,
        last_tag: last.1.tag.name.clone(),
        last_at_ms: last.1.tag.at_ms,
        read_ms,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: i64 = 1_800_000_000_000;
    const FROM: i64 = READ - 31 * DAY_MS;
    const HOUR: i64 = 3_600_000;

    fn tag(name: &str, at_ms: i64) -> StoredTag {
        StoredTag {
            tag: Tag {
                name: name.into(),
                commit_oid: "a".repeat(40),
                at_ms,
                prerelease: false,
                latest: false,
            },
            moving: false,
            base_seq: Some(10),
            branch_point: None,
        }
    }

    /// `t` with GitHub's branch point: `commits` of the branch, its line
    /// started in the whole part (`known`).
    fn at_point(mut t: StoredTag, commits: i64, known: bool) -> StoredTag {
        t.branch_point = Some(crate::landed::BranchPoint {
            commits,
            known: Some(known),
        });
        t
    }

    fn state(source: TagSource) -> TagState {
        TagState {
            bare: None,
            source: Some(source),
            synced_ms: Some(READ),
            complete_from_ms: Some(FROM),
            only_prereleases: false,
        }
    }

    /// A release every `every` ms back from `newest` before the read.
    fn every(n: usize, every: i64, newest: i64) -> Vec<StoredTag> {
        (0..n)
            .map(|i| {
                tag(
                    &format!("v1.{i}.0"),
                    READ - newest - every * (n - 1 - i) as i64,
                )
            })
            .collect()
    }

    fn rhythm(tags: &[StoredTag], s: &TagState) -> Rhythm {
        of(tags.iter().map(|t| (7, t)), s)
    }

    fn usual(r: Rhythm) -> Usual {
        match r {
            Rhythm::Usual(u) => *u,
            other => panic!("{other:?}"),
        }
    }

    /// #669: five weekly releases give four gaps: about every 7d, as of
    /// the read, with the count, window and source.
    #[test]
    fn weekly_releases_say_about_every_week() {
        let tags = every(5, 7 * DAY_MS, 2 * DAY_MS + HOUR);
        let u = usual(rhythm(&tags, &state(TagSource::Releases)));
        assert_eq!(
            (u.p50_ms, u.gaps(), u.last_tag.as_str()),
            (7 * DAY_MS, 4, "v1.4.0")
        );
        assert_eq!(u.since_last_ms(), 2 * DAY_MS + HOUR);
        assert_eq!((u.from_ms(), u.read_ms), (FROM, READ));
        assert_eq!(
            (u.measure.source, u.measure.rule.name),
            ("releases", "release_gap")
        );
        assert_eq!(u.measure.repo_db_id, Some(7));
        assert_eq!(
            u.words(Fit::Whole),
            "new release lines about every 7d · last one 2d before the read (4 gaps, 31 days, GitHub Releases)"
        );
        assert_eq!(
            u.words(Fit::NoSource),
            "new release lines about every 7d · last one 2d before the read (4 gaps, 31 days)"
        );
        assert_eq!(
            u.words(Fit::CountOnly),
            "new release lines about every 7d · last one 2d before the read (4 gaps)"
        );
    }

    /// #669: under 5 releases there is no number, also with none at all.
    #[test]
    fn too_few_releases_give_no_number() {
        let s = state(TagSource::Releases);
        let four = every(4, 7 * DAY_MS, DAY_MS);
        assert_eq!(rhythm(&four, &s), Rhythm::TooFew);
        assert_eq!(rhythm(&four[..1], &s), Rhythm::TooFew);
        assert_eq!(rhythm(&[], &s), Rhythm::TooFew);
        assert_eq!(Rhythm::TooFew.unknown_code(), Some("too_few"));
        // Releases older than the part read whole do not count.
        let mut old = every(5, 7 * DAY_MS, DAY_MS);
        old[0].tag.at_ms = FROM - 1;
        assert_eq!(rhythm(&old, &s), Rhythm::TooFew);
    }

    /// #669: a repo with no release and no tag says nothing; a list never
    /// read is not "no releases".
    #[test]
    fn no_releases_and_no_read_say_nothing() {
        let tags = every(5, 7 * DAY_MS, DAY_MS);
        assert_eq!(rhythm(&[], &state(TagSource::None)), Rhythm::NoReleases);
        assert_eq!(Rhythm::NoReleases.unknown_code(), None);
        let never = TagState {
            bare: None,
            source: None,
            synced_ms: None,
            complete_from_ms: None,
            only_prereleases: false,
        };
        assert_eq!(rhythm(&tags, &never), Rhythm::NotRead);
        assert_eq!(Rhythm::NotRead.unknown_code(), Some("not_read"));
        // A failed first read stores no source and no time.
        let failed = TagState {
            synced_ms: None,
            ..state(TagSource::Releases)
        };
        assert_eq!(rhythm(&tags, &failed), Rhythm::NotRead);
    }

    /// #669: a list read only in part (GitHub's pages ran out) counts
    /// only from where it is whole, and the window says so.
    #[test]
    fn a_list_read_in_part_measures_only_its_part() {
        let cut = TagState {
            complete_from_ms: Some(READ - 9 * DAY_MS),
            ..state(TagSource::Releases)
        };
        // Weekly releases: only one gap in the part read.
        let weekly = every(5, 7 * DAY_MS, DAY_MS);
        assert_eq!(rhythm(&weekly, &cut), Rhythm::TooFew);
        // Daily releases: the window is 9 days, not 31.
        let daily = every(9, DAY_MS, HOUR);
        let u = usual(rhythm(&daily, &cut));
        assert_eq!((u.gaps(), u.from_ms()), (8, READ - 9 * DAY_MS));
        assert_eq!(
            u.words(Fit::NoSource),
            "new release lines about every 1d · last one 1h before the read (8 gaps, 9 days)"
        );
    }

    /// #669: prereleases are left out and counted apart; so are moving
    /// tags, and (#879) a patch whose line started before the window.
    #[test]
    fn prereleases_are_left_out_and_counted_apart() {
        let s = state(TagSource::Releases);
        let mut tags = every(5, 7 * DAY_MS, DAY_MS);
        let mut rc = tag("v1.6.0-rc.1", READ - HOUR * 2);
        rc.tag.prerelease = true;
        let mut nightly = tag("nightly", READ - 3 * HOUR);
        (nightly.moving, nightly.base_seq) = (true, None);
        let lts = tag("v0.9.9", READ - 3 * DAY_MS);
        tags.extend([rc, nightly, lts]);
        let u = usual(rhythm(&tags, &s));
        assert_eq!(
            (u.p50_ms, u.gaps(), u.last_tag.as_str()),
            (7 * DAY_MS, 4, "v1.4.0")
        );
        assert_eq!(
            (
                u.left_out("prerelease"),
                u.left_out("moving"),
                u.left_out("unknown_line")
            ),
            (1, 1, 1)
        );
        // Only prereleases: too few, never a rhythm of prereleases.
        let pre: Vec<StoredTag> = every(8, DAY_MS, HOUR)
            .into_iter()
            .map(|mut t| {
                t.tag.prerelease = true;
                t
            })
            .collect();
        assert_eq!(rhythm(&pre, &s), Rhythm::TooFew);
    }

    /// #669: releases of two repos are refused, never measured as one.
    #[test]
    fn releases_of_two_repos_are_refused() {
        let s = state(TagSource::Releases);
        let tags = every(8, 3 * DAY_MS, DAY_MS);
        let mixed = tags
            .iter()
            .enumerate()
            .map(|(i, t)| (1 + (i % 2) as u64, t));
        assert_eq!(of(mixed, &s), Rhythm::MixedRepos);
        assert_eq!(Rhythm::MixedRepos.unknown_code(), Some("mixed_repos"));
    }

    /// #669: a repo with only git tags has no release times (a tag's time
    /// is its commit's): no number.
    #[test]
    fn tags_only_give_no_number() {
        let tags = every(8, DAY_MS, HOUR);
        assert_eq!(rhythm(&tags, &state(TagSource::Tags)), Rhythm::TagsOnly);
        assert_eq!(Rhythm::TagsOnly.unknown_code(), Some("tags_only"));
    }

    /// #669: releases published within an hour are one batch; uneven
    /// gaps and a release whose branch point is not read yet give no
    /// number.
    #[test]
    fn batches_uneven_gaps_and_unplaced_releases() {
        let s = state(TagSource::Releases);
        // Each week three packages at once: one batch a week. A name with
        // a package is not semver: each is its own line, by branch point.
        let mut tags = Vec::new();
        for (i, t) in every(5, 7 * DAY_MS, DAY_MS).into_iter().enumerate() {
            for p in 0..3 {
                let t = tag(&format!("pkg{p}@1.{i}.0"), t.tag.at_ms + p * 60_000);
                tags.push(at_point(t, 10 + 3 * i as i64 + p, true));
            }
        }
        let u = usual(rhythm(&tags, &s));
        assert_eq!(
            (u.p50_ms, u.gaps(), u.left_out("same_hour")),
            (7 * DAY_MS, 4, 10)
        );
        assert_eq!(u.last_tag, "pkg2@1.4.0");
        // Gaps of 1, 1, 1, 9 and 9 days: not even.
        let at = [0, 1, 2, 3, 12, 21].map(|d| READ - 25 * DAY_MS + d * DAY_MS);
        let uneven: Vec<StoredTag> = at
            .iter()
            .enumerate()
            .map(|(i, &at)| at_point(tag(&format!("v{i}"), at), 10 + i as i64, true))
            .collect();
        assert_eq!(rhythm(&uneven, &s), Rhythm::Uneven);
        // A name that is not semver and no branch point read yet: its line
        // is not known. A place on the stored chain does not decide it.
        let mut unplaced = uneven.clone();
        unplaced[4].branch_point = None;
        assert_eq!(rhythm(&unplaced, &s), Rhythm::Unplaced);
    }

    /// #879: a name parses as semver with or without a `v`; any other
    /// prefix, a missing part or a leading zero does not.
    #[test]
    fn semver_reads_names_with_and_without_v() {
        assert_eq!(semver("v1.35.8"), Some((1, 35, 8)));
        assert_eq!(semver("1.149.0"), Some((1, 149, 0)));
        assert_eq!(semver("v0.12.0"), Some((0, 12, 0)));
        assert_eq!(semver("v1.38.0-rc.0"), Some((1, 38, 0)));
        assert_eq!(semver("1.2.3+build.7"), Some((1, 2, 3)));
        for other in [
            "jq-1.8.1",
            "pkg@1.2.3",
            "3.7a",
            "3.8",
            "v1.2",
            "v1.02.3",
            "1.2.3.4",
            "V1.2.3",
            "nightly",
            "v",
            "",
        ] {
            assert_eq!(semver(other), None, "{other}");
        }
    }

    /// Releases as GitHub published them: name, publish time, and
    /// GitHub's prerelease flag. A name with no digit moves.
    fn live(releases: &[(&str, i64, bool)]) -> Vec<StoredTag> {
        releases
            .iter()
            .map(|&(name, at_ms, prerelease)| {
                let mut t = tag(name, at_ms);
                t.tag.prerelease = prerelease;
                t.moving = moving_name(name);
                t
            })
            .collect()
    }

    fn read_at(read_ms: i64, from_ms: i64) -> TagState {
        TagState {
            synced_ms: Some(read_ms),
            complete_from_ms: Some(from_ms),
            ..state(TagSource::Releases)
        }
    }

    fn start_names(tags: &[StoredTag], s: &TagState) -> Vec<String> {
        match lines(tags.iter().map(|t| (7, t)), s) {
            Ok(l) => l.starts.iter().map(|(_, t)| t.tag.name.clone()).collect(),
            Err(r) => panic!("{r:?}"),
        }
    }

    /// No patch ever starts a line: the list read at each release, whole
    /// from each older one. A start is always a semver `.0`.
    fn no_patch_starts_a_line(tags: &[StoredTag]) {
        let mut at: Vec<i64> = tags.iter().map(|t| t.tag.at_ms).collect();
        at.sort_unstable();
        for (i, &read) in at.iter().enumerate() {
            for &from in &at[..=i] {
                let seen: Vec<StoredTag> = (tags.iter())
                    .filter(|t| t.tag.at_ms <= read)
                    .cloned()
                    .collect();
                for name in start_names(&seen, &read_at(read + HOUR, from)) {
                    assert_eq!(semver(&name).map(|v| v.2), Some(0), "{name}");
                }
            }
        }
    }

    /// junegunn/fzf's releases since 2026-02-20, read 2026-12-08.
    const FZF: [(&str, i64, bool); 13] = [
        ("v0.75.0", 1_794_053_039_000, false),
        ("v0.74.5", 1_791_686_372_000, false),
        ("v0.74.4", 1_789_172_675_000, false),
        ("v0.74.3", 1_786_936_234_000, false),
        ("v0.74.2", 1_785_543_423_000, false),
        ("v0.74.1", 1_784_379_240_000, false),
        ("v0.74.0", 1_783_344_838_000, false),
        ("v0.73.1", 1_779_687_445_000, false),
        ("v0.73.0", 1_779_549_564_000, false),
        ("v0.72.0", 1_777_194_598_000, false),
        ("v0.71.0", 1_775_279_738_000, false),
        ("v0.70.0", 1_772_438_537_000, false),
        ("v0.68.0", 1_771_553_207_000, false),
    ];

    /// #879: a repo that starts a line about monthly gets a number, with
    /// the window its lines span. fzf counts its minors, not its patches
    /// (founder, 2026-12-08). The read stopped at v0.70.0, the 6th `.0`:
    /// the list is whole from there.
    #[test]
    fn fzf_counts_its_minors_not_its_patches() {
        const READ_AT: i64 = 1_796_747_374_000;
        let tags = live(&FZF);
        let s = read_at(READ_AT, FZF[11].1);
        assert_eq!(
            start_names(&tags, &s),
            [
                "v0.70.0", "v0.71.0", "v0.72.0", "v0.73.0", "v0.74.0", "v0.75.0"
            ]
        );
        let u = usual(rhythm(&tags, &s));
        // Gaps of 22, 27, 32, 43 and 123 days.
        assert_eq!((u.gaps(), u.p50_ms), (5, 2_841_201_000));
        assert_eq!((u.p25_ms, u.p75_ms), (2_354_966_000, 3_795_274_000));
        assert_eq!((u.left_out("patch"), u.left_out("unknown_line")), (6, 0));
        assert_eq!(u.last_tag, "v0.75.0");
        assert_eq!(
            u.words(Fit::Whole),
            "new release lines about every 4w · last one 4w before the read (5 gaps, 9 months, GitHub Releases)"
        );
        // Only the 31 days of the reach: no line starts there.
        let cut = read_at(READ_AT, crate::landed::tags_from(READ_AT));
        assert_eq!(rhythm(&tags, &cut), Rhythm::TooFew);
        no_patch_starts_a_line(&tags);
    }

    /// neovim/neovim's releases since v0.5.0, read 2026-12-08, with its
    /// moving `nightly` and `stable`.
    const NEOVIM: [(&str, i64, bool); 38] = [
        ("nightly", 1_796_707_123_000, true),
        ("v0.12.7", 1_796_131_770_000, false),
        ("stable", 1_796_131_765_000, false),
        ("v0.12.6", 1_791_560_605_000, false),
        ("v0.12.5", 1_787_509_633_000, false),
        ("v0.12.4", 1_783_258_900_000, false),
        ("v0.12.3", 1_781_132_259_000, false),
        ("v0.12.2", 1_776_870_239_000, false),
        ("v0.12.1", 1_775_485_816_000, false),
        ("v0.12.0", 1_774_804_617_000, false),
        ("v0.11.7", 1_774_721_643_000, false),
        ("v0.11.6", 1_769_446_955_000, false),
        ("v0.11.5", 1_762_103_071_000, false),
        ("v0.11.4", 1_756_670_910_000, false),
        ("v0.11.3", 1_752_353_975_000, false),
        ("v0.11.2", 1_748_598_728_000, false),
        ("v0.11.1", 1_745_680_487_000, false),
        ("v0.11.0", 1_743_000_260_000, false),
        ("v0.10.4", 1_738_146_684_000, false),
        ("v0.10.3", 1_734_802_019_000, false),
        ("v0.10.2", 1_727_946_138_000, false),
        ("v0.10.1", 1_721_806_347_000, false),
        ("v0.10.0", 1_715_863_354_000, false),
        ("v0.9.5", 1_703_943_107_000, false),
        ("v0.9.4", 1_696_884_679_000, false),
        ("v0.9.2", 1_694_082_956_000, false),
        ("v0.9.1", 1_685_360_217_000, false),
        ("v0.9.0", 1_680_867_958_000, false),
        ("v0.8.3", 1_675_345_805_000, false),
        ("v0.8.2", 1_672_331_375_000, false),
        ("v0.8.1", 1_668_418_163_000, false),
        ("v0.8.0", 1_664_552_673_000, false),
        ("v0.7.2", 1_656_257_504_000, false),
        ("v0.7.0", 1_650_024_383_000, false),
        ("v0.6.1", 1_640_971_440_000, false),
        ("v0.6.0", 1_638_297_666_000, false),
        ("v0.5.1", 1_632_698_149_000, false),
        ("v0.5.0", 1_625_242_690_000, false),
    ];

    /// #879: neovim counts v0.12.0, never v0.12.1, which came 8 days
    /// later from the release branch (founder, 2026-12-08). The read
    /// stopped at v0.7.0, the 6th `.0`. In every window slid over its
    /// releases, no patch starts a line.
    #[test]
    fn neovim_counts_v0_12_0_not_its_patches_in_every_window() {
        const READ_AT: i64 = 1_796_747_377_000;
        let tags = live(&NEOVIM);
        let s = read_at(READ_AT, NEOVIM[33].1);
        assert_eq!(
            start_names(&tags, &s),
            [
                "v0.7.0", "v0.8.0", "v0.9.0", "v0.10.0", "v0.11.0", "v0.12.0"
            ]
        );
        let u = usual(rhythm(&tags, &s));
        // Gaps of 168, 188, 314, 368 and 405 days.
        assert_eq!((u.gaps(), u.p50_ms), (5, 27_136_906_000));
        // `nightly` is a prerelease too; `stable` only moves.
        assert_eq!((u.left_out("moving"), u.left_out("prerelease")), (1, 1));
        // Whole only from just after v0.12.0: v0.12.1 is first there, but
        // its line started before. Not known, never a start.
        let after = read_at(READ_AT, NEOVIM[9].1 + 1);
        assert!(start_names(&tags, &after).is_empty());
        assert_eq!(rhythm(&tags, &after), Rhythm::TooFew);
        no_patch_starts_a_line(&tags);
    }

    /// kubernetes/kubernetes's releases since 2025-08-07, read
    /// 2026-12-08: patches of three or four lines a month, and
    /// alpha, beta and rc prereleases.
    const KUBERNETES: [(&str, i64, bool); 82] = [
        ("v1.38.0-rc.0", 1_796_401_144_000, true),
        ("v1.35.11", 1_795_618_669_000, false),
        ("v1.36.7", 1_795_618_626_000, false),
        ("v1.37.3", 1_795_618_541_000, false),
        ("v1.38.0-beta.0", 1_793_939_654_000, true),
        ("v1.38.0-alpha.3", 1_793_178_146_000, true),
        ("v1.34.13", 1_793_162_259_000, false),
        ("v1.36.6", 1_793_163_395_000, false),
        ("v1.35.10", 1_793_162_248_000, false),
        ("v1.37.2", 1_793_162_273_000, false),
        ("v1.38.0-alpha.2", 1_791_395_643_000, true),
        ("v1.38.0-alpha.1", 1_790_671_582_000, true),
        ("v1.34.12", 1_790_193_525_000, false),
        ("v1.35.9", 1_790_192_101_000, false),
        ("v1.36.5", 1_790_189_898_000, false),
        ("v1.37.1", 1_790_190_797_000, false),
        ("v1.37.0", 1_787_761_752_000, false),
        ("v1.35.8", 1_787_252_395_000, false),
        ("v1.34.11", 1_787_251_538_000, false),
        ("v1.36.4", 1_787_226_496_000, false),
        ("v1.37.0-rc.1", 1_787_193_841_000, true),
        ("v1.37.0-rc.0", 1_786_017_897_000, true),
        ("v1.36.3", 1_784_766_952_000, false),
        ("v1.35.7", 1_784_759_315_000, false),
        ("v1.34.10", 1_784_757_668_000, false),
        ("v1.37.0-beta.0", 1_784_589_678_000, true),
        ("v1.37.0-alpha.3", 1_783_534_266_000, true),
        ("v1.37.0-alpha.2", 1_782_355_251_000, true),
        ("v1.36.2", 1_781_264_096_000, false),
        ("v1.35.6", 1_781_263_960_000, false),
        ("v1.34.9", 1_781_263_842_000, false),
        ("v1.33.13", 1_781_263_810_000, false),
        ("v1.37.0-alpha.1", 1_781_148_352_000, true),
        ("v1.36.1", 1_778_603_965_000, false),
        ("v1.35.5", 1_778_600_245_000, false),
        ("v1.34.8", 1_778_600_114_000, false),
        ("v1.33.12", 1_778_594_985_000, false),
        ("v1.36.0", 1_776_880_634_000, false),
        ("v1.33.11", 1_776_290_124_000, false),
        ("v1.34.7", 1_776_290_079_000, false),
        ("v1.35.4", 1_776_290_041_000, false),
        ("v1.36.0-rc.1", 1_776_211_455_000, true),
        ("v1.36.0-rc.0", 1_775_686_508_000, true),
        ("v1.36.0-beta.0", 1_773_981_220_000, true),
        ("v1.34.6", 1_773_890_386_000, false),
        ("v1.35.3", 1_773_890_452_000, false),
        ("v1.33.10", 1_773_890_280_000, false),
        ("v1.32.13", 1_772_150_304_000, false),
        ("v1.33.9", 1_772_150_249_000, false),
        ("v1.34.5", 1_772_150_198_000, false),
        ("v1.35.2", 1_772_150_947_000, false),
        ("v1.36.0-alpha.2", 1_772_116_303_000, true),
        ("v1.32.12", 1_770_750_383_000, false),
        ("v1.33.8", 1_770_750_331_000, false),
        ("v1.34.4", 1_770_750_296_000, false),
        ("v1.35.1", 1_770_750_218_000, false),
        ("v1.36.0-alpha.1", 1_770_417_512_000, true),
        ("v1.35.0", 1_766_001_715_000, false),
        ("v1.32.11", 1_765_920_530_000, false),
        ("v1.34.3", 1_765_329_233_000, false),
        ("v1.33.7", 1_765_329_327_000, false),
        ("v1.35.0-rc.1", 1_765_307_580_000, true),
        ("v1.35.0-rc.0", 1_764_743_227_000, true),
        ("v1.35.0-beta.0", 1_763_584_344_000, true),
        ("v1.32.10", 1_762_948_862_000, false),
        ("v1.31.14", 1_762_947_204_000, false),
        ("v1.33.6", 1_762_940_928_000, false),
        ("v1.34.2", 1_762_939_568_000, false),
        ("v1.35.0-alpha.3", 1_762_365_161_000, true),
        ("v1.35.0-alpha.2", 1_761_170_634_000, true),
        ("v1.35.0-alpha.1", 1_759_933_353_000, true),
        ("v1.31.13", 1_757_477_029_000, false),
        ("v1.33.5", 1_757_468_330_000, false),
        ("v1.32.9", 1_757_463_563_000, false),
        ("v1.34.1", 1_757_474_889_000, false),
        ("v1.34.0", 1_756_315_157_000, false),
        ("v1.34.0-rc.2", 1_755_724_515_000, true),
        ("v1.31.12", 1_755_114_600_000, false),
        ("v1.32.8", 1_755_114_314_000, false),
        ("v1.33.4", 1_755_114_386_000, false),
        ("v1.34.0-rc.1", 1_754_725_291_000, true),
        ("v1.34.0-rc.0", 1_754_511_608_000, true),
    ];

    /// #879: kubernetes counts its minors (founder, 2026-12-08). Its
    /// patches of 1.31 to 1.33 in the window are lines that started
    /// before it: not known. In every window slid over its releases, no
    /// patch starts a line. These 16 months hold 4 minors: too few.
    #[test]
    fn kubernetes_counts_its_minors_in_every_window() {
        const READ_AT: i64 = 1_796_747_361_000;
        let tags = live(&KUBERNETES);
        // Whole from v1.34.0 on.
        let s = read_at(READ_AT, KUBERNETES[75].1);
        assert_eq!(
            start_names(&tags, &s),
            ["v1.34.0", "v1.35.0", "v1.36.0", "v1.37.0"]
        );
        let Ok(l) = lines(tags.iter().map(|t| (7, t)), &s) else {
            panic!("no lines");
        };
        assert_eq!(l.excluded.get("unknown_line"), Some(&3));
        assert_eq!(l.excluded.get("prerelease"), Some(&22));
        assert_eq!(l.excluded.get("patch"), Some(&47));
        assert_eq!(rhythm(&tags, &s), Rhythm::TooFew);
        no_patch_starts_a_line(&tags);
    }

    /// #879: a line whose first release in the whole part is not its
    /// `.0` may have started before: it is not known, and its later
    /// releases are patches. A line known from its `.0` counts.
    #[test]
    fn a_line_that_starts_before_the_whole_part_is_not_known() {
        let s = state(TagSource::Releases);
        let mut tags = every(5, 7 * DAY_MS, DAY_MS);
        tags.extend([
            tag("v0.9.2", FROM + HOUR),
            tag("v0.9.3", FROM + 9 * DAY_MS),
            tag("v1.4.1", READ - HOUR),
        ]);
        let u = usual(rhythm(&tags, &s));
        assert_eq!((u.gaps(), u.last_tag.as_str()), (4, "v1.4.0"));
        assert_eq!((u.left_out("unknown_line"), u.left_out("patch")), (1, 2));
    }

    /// #879, re-review of #979: a repo with semver tags and other tags
    /// puts every release on its branch point, semver or not: GitHub's
    /// count of the branch commits it holds, in the reach and before it
    /// (final review). A branch point dated before the whole part is not
    /// known. A branch point not read, also of a semver name, gives no
    /// number. The same repo with only its semver names goes by version.
    #[test]
    fn a_mixed_repo_puts_every_release_on_its_branch_point() {
        use crate::landed::BranchPoint;
        let s = TagState {
            complete_from_ms: Some(READ - 300 * DAY_MS),
            ..state(TagSource::Releases)
        };
        let point = |name: &str, days: i64, commits: i64, known: Option<bool>| {
            let mut t = tag(name, READ - days * DAY_MS);
            (t.base_seq, t.branch_point) = (Some(0), Some(BranchPoint { commits, known }));
            t
        };
        // In the reach: placed on the chain, which the line does not read.
        let placed = |name: &str, days: i64, seq: Option<i64>, commits: i64| {
            let mut t = point(name, days, commits, Some(true));
            t.base_seq = seq;
            t
        };
        let tags = vec![
            point("v2.0.0", 250, 800, Some(true)),
            point("r-2024a", 240, 900, Some(false)),
            point("r-2024b", 200, 1000, Some(true)),
            point("r-2024b-fix", 190, 1000, Some(true)),
            point("v2.1.0", 150, 1100, Some(true)),
            point("v2.0.3", 140, 800, Some(true)),
            point("r-2025", 100, 1200, Some(true)),
            point("v2.2.0", 50, 1300, Some(true)),
            placed("r-2025b", 20, Some(40), 1400),
            placed("r-2025b-fix", 10, Some(40), 1400),
            // Cut from r-2025's branch point; its place on the chain is 0.
            placed("r-2025-fix", 5, Some(0), 1200),
            // Not placed on the chain yet: its branch point decides.
            placed("r-2025b-fix2", 3, None, 1400),
        ];
        let u = usual(rhythm(&tags, &s));
        assert_eq!(
            start_names(&tags, &s),
            ["v2.0.0", "r-2024b", "v2.1.0", "r-2025", "v2.2.0", "r-2025b"]
        );
        assert_eq!(
            (u.gaps(), u.p50_ms, u.p25_ms),
            (5, 50 * DAY_MS, 50 * DAY_MS)
        );
        assert_eq!(
            (
                u.left_out("patch"),
                u.left_out("unknown_line"),
                u.left_out("off_main")
            ),
            (5, 1, 0)
        );
        // A branch point not read (of a semver name too, and in the
        // reach), a line not decided: no number.
        for i in [0, 2, 6, 8] {
            let mut unknown = tags.clone();
            match i {
                6 => unknown[i].branch_point.as_mut().unwrap().known = None,
                _ => unknown[i].branch_point = None,
            }
            assert_eq!(rhythm(&unknown, &s), Rhythm::Unplaced, "{i}");
        }
        // Only the semver names: by version, with no branch point.
        let semver_only: Vec<StoredTag> = (tags.iter())
            .filter(|t| semver(&t.tag.name).is_some())
            .map(|t| StoredTag {
                branch_point: None,
                ..t.clone()
            })
            .collect();
        assert_eq!(
            start_names(&semver_only, &s),
            ["v2.0.0", "v2.1.0", "v2.2.0"]
        );
    }

    /// Final review of #979, the NEX-175 frontier: a walk below the chain
    /// keeps the chain row that a patch in the reach is placed on, while
    /// its line's first release is before the reach. Both go by GitHub's
    /// branch point, so the patch is no start. A line start in the reach
    /// whose chain row was pruned (`base_seq` 1 below the chain) starts its
    /// line.
    #[test]
    fn a_patch_on_a_kept_chain_row_is_no_start() {
        let s = TagState {
            complete_from_ms: Some(READ - 300 * DAY_MS),
            ..state(TagSource::Releases)
        };
        let at = |name: &str, days: i64, seq: i64, commits: i64| {
            let mut t = at_point(tag(name, READ - days * DAY_MS), commits, true);
            t.base_seq = Some(seq);
            t
        };
        let tags = vec![
            at("r-a", 160, 0, 100),
            at("r-b", 130, 0, 200),
            at("r-c", 100, 0, 300),
            at("r-d", 70, 0, 400),
            at("r-e", 40, 0, 500),
            // Cut from r-e's branch point, placed on a kept chain row.
            at("r-e-fix", 10, 7, 500),
            at("r-f", 1, 9, 600),
        ];
        assert_eq!(
            start_names(&tags, &s),
            ["r-a", "r-b", "r-c", "r-d", "r-e", "r-f"]
        );
        let u = usual(rhythm(&tags, &s));
        assert_eq!((u.gaps(), u.left_out("patch")), (5, 1));
        // A line start in the reach, its chain row pruned.
        let mut pruned = tags.clone();
        pruned.remove(5);
        pruned[4] = at("r-e", 30, 1, 500);
        assert_eq!(
            start_names(&pruned, &s),
            ["r-a", "r-b", "r-c", "r-d", "r-e", "r-f"]
        );
    }

    /// Final review of #979: only the part of the list read whole decides
    /// how a repo's lines go. A name that is not semver published before
    /// that part does not count; one in it, before the reach, puts every
    /// release on its branch point. `landed::branch_points` decides the
    /// same (`old_releases_keep_their_branch_points` in the session).
    #[test]
    fn only_the_whole_part_decides_by_version_or_branch_point() {
        let s = TagState {
            complete_from_ms: Some(READ - 100 * DAY_MS),
            ..state(TagSource::Releases)
        };
        let mut tags = every(5, 7 * DAY_MS, DAY_MS);
        tags.insert(0, tag("r-2024", READ - 120 * DAY_MS));
        assert_eq!(
            start_names(&tags, &s),
            ["v1.0.0", "v1.1.0", "v1.2.0", "v1.3.0", "v1.4.0"]
        );
        // In the whole part, before the reach: by branch point, and the
        // semver names have none read yet.
        tags[0].tag.at_ms = READ - 60 * DAY_MS;
        assert_eq!(rhythm(&tags, &s), Rhythm::Unplaced);
        let points: Vec<StoredTag> = (tags.iter().enumerate())
            .map(|(i, t)| at_point(t.clone(), 100 * (i as i64 + 1), i > 0))
            .collect();
        assert_eq!(
            start_names(&points, &s),
            ["v1.0.0", "v1.1.0", "v1.2.0", "v1.3.0", "v1.4.0"]
        );
        let u = usual(rhythm(&points, &s));
        assert_eq!(u.left_out("unknown_line"), 1);
    }

    /// yt-dlp/yt-dlp's releases from 2025-09-23 to 2025-12-08, as GitHub
    /// published them (read 2026-12-08). `2025.09.26` is not semver (a
    /// leading zero); `2025.10.14` and `2025.10.22` are, in one
    /// `major.minor`. Each release is cut from the branch.
    const YT_DLP: [(&str, i64); 6] = [
        ("2025.09.23", 1_758_610_455_000),
        ("2025.09.26", 1_758_925_326_000),
        ("2025.10.14", 1_760_485_103_000),
        ("2025.10.22", 1_761_162_698_000),
        ("2025.11.12", 1_762_909_204_000),
        ("2025.12.08", 1_765_152_934_000),
    ];

    /// Re-review of #979: yt-dlp's calendar versions with and without a
    /// leading zero go by branch point, all of them: `2025.10.14` and
    /// `2025.10.22` each start a line, and `2025.11.12` is not taken for
    /// a patch of a line seen first. The branch points are made up, one
    /// per release, as yt-dlp cuts each from its branch.
    #[test]
    fn yt_dlp_calendar_versions_go_by_branch_point() {
        use crate::landed::BranchPoint;
        // 2025-12-10T00:00:00Z: the last two are in the reach.
        const READ_AT: i64 = 1_765_324_800_000;
        let tags: Vec<StoredTag> = (YT_DLP.iter().enumerate())
            .map(|(i, &(name, at_ms))| {
                let mut t = tag(name, at_ms);
                // In the reach: placed on the chain too.
                let old = at_ms < crate::landed::tags_from(READ_AT);
                t.base_seq = Some(if old { 0 } else { i as i64 });
                t.branch_point = Some(BranchPoint {
                    commits: 100 + 10 * i as i64,
                    known: Some(i > 0),
                });
                t
            })
            .collect();
        assert!(!by_version(tags.iter().map(|t| &t.tag)));
        let s = read_at(READ_AT, YT_DLP[0].1);
        assert_eq!(
            start_names(&tags, &s),
            [
                "2025.09.26",
                "2025.10.14",
                "2025.10.22",
                "2025.11.12",
                "2025.12.08"
            ]
        );
        let u = usual(rhythm(&tags, &s));
        // Gaps of 8, 18, 20 and 26 days.
        assert_eq!((u.gaps(), u.p50_ms), (4, 1_559_777_000));
        assert_eq!((u.p25_ms, u.p75_ms), (677_595_000, 1_746_506_000));
        assert_eq!((u.left_out("unknown_line"), u.left_out("patch")), (1, 0));
        assert_eq!(
            u.words(Fit::Whole),
            "new release lines about every 2w · last one 1d before the read (4 gaps, 2 months, GitHub Releases)"
        );
    }

    /// Re-review of #979: a semver line whose `.0` is only a prerelease
    /// (or was deleted) is first seen at a patch above the lowest line
    /// start: it started in the window at a time not known, so no
    /// number. A backport line below the lowest start keeps the number.
    #[test]
    fn a_line_first_seen_at_a_patch_inside_the_window_gives_no_number() {
        let s = state(TagSource::Releases);
        let at = |days: i64| READ - days * DAY_MS;
        let mut rc = tag("v1.5.0-rc", at(17));
        rc.tag.prerelease = true;
        let tags = vec![
            tag("v1.2.0", at(29)),
            tag("v1.3.0", at(25)),
            tag("v1.4.0", at(21)),
            rc,
            tag("v1.5.1", at(13)),
            tag("v1.6.0", at(9)),
            tag("v1.7.0", at(5)),
        ];
        assert_eq!(rhythm(&tags, &s), Rhythm::UnknownLineInside);
        assert_eq!(
            Rhythm::UnknownLineInside.unknown_code(),
            Some("unknown_line_inside")
        );
        // The `.0` deleted: the same.
        let deleted: Vec<StoredTag> = (tags.iter())
            .filter(|t| t.tag.name != "v1.5.0-rc")
            .cloned()
            .collect();
        assert_eq!(rhythm(&deleted, &s), Rhythm::UnknownLineInside);
        // With its `.0` stable, 1.5 is a line, and 1.5.1 a patch.
        let mut stable = tags.clone();
        stable[3] = tag("v1.5.0", at(17));
        let u = usual(rhythm(&stable, &s));
        assert_eq!((u.gaps(), u.left_out("patch")), (5, 1));
        // A backport below the lowest start keeps the number.
        stable.push(tag("v1.1.4", at(3)));
        let u = usual(rhythm(&stable, &s));
        assert_eq!(u.left_out("unknown_line"), 1);
    }

    /// #879: a repo with fewer than 5 line starts ever, read whole, gets
    /// no number; with 5 it gets one.
    #[test]
    fn fewer_than_five_lines_ever_give_no_number() {
        let whole = TagState {
            complete_from_ms: Some(READ - 300 * DAY_MS),
            ..state(TagSource::Releases)
        };
        let old = |n| every(n, 40 * DAY_MS, 35 * DAY_MS);
        assert_eq!(rhythm(&old(4), &whole), Rhythm::TooFew);
        let u = usual(rhythm(&old(5), &whole));
        assert_eq!((u.gaps(), u.p50_ms), (4, 40 * DAY_MS));
        assert_eq!(
            u.words(Fit::NoSource),
            "new release lines about every 5w · last one 5w before the read (4 gaps, 10 months)"
        );
    }

    /// #879: the read stops at a release that can start a line, once the
    /// list holds 6 batches of them: a semver `.0`, or any stable release
    /// when a name is not semver. Never at a patch or a prerelease. When
    /// the lines go by branch point, 7: the oldest line is not known.
    /// Publish times from vercel/next.js (v16.5.0, v16.4.0, canaries and
    /// patches) and tmux/tmux, 2026-12-08. A release stored as moving does
    /// not count, as in the rows (re-review of #979).
    #[test]
    fn the_read_stops_at_six_line_starts() {
        let none = HashSet::new();
        let t = |name: &str, at_ms: i64, prerelease: bool| Tag {
            name: name.into(),
            commit_oid: "a".repeat(40),
            at_ms,
            prerelease,
            latest: false,
        };
        let next = [
            t("v16.6.0-canary.9", 1_796_707_725_000, true),
            t("v16.5.0", 1_796_206_787_000, false),
            t("v16.4.6", 1_794_255_837_000, false),
            t("v16.4.0", 1_791_629_009_000, false),
        ];
        let mut list = next.to_vec();
        // Four more `.0`s, a day apart: six in all.
        for i in 0..4 {
            list.push(t(
                format!("v16.{}.0", 3 - i).as_str(),
                1_790_000_000_000 - i * DAY_MS,
                false,
            ));
        }
        assert!(read_enough(&list, &list[7], &none));
        assert!(!read_enough(&list[..7], &list[6], &none));
        // A prerelease or a patch never stops it.
        let mut late = list.clone();
        late.extend([next[0].clone(), next[2].clone()]);
        assert!(!read_enough(&late, &late[8], &none));
        assert!(!read_enough(&late, &late[9], &none));
        // A patch after them: the read already stopped at the `.0`.
        list.push(t("v15.5.29", 1_786_000_000_000, false));
        assert!(!read_enough(&list, &list[8], &none));
        // Two `.0`s within an hour are one batch.
        let mut close = list[..8].to_vec();
        close[7].at_ms = close[6].at_ms - 60_000;
        assert!(!read_enough(&close, &close[7], &none));
        // A major tag that moves (`v16`, re-pointed at each release): stored
        // as moving, it is no line, and the names stay semver.
        let mut major = list[..7].to_vec();
        major.push(t("v16", 1_796_300_000_000, false));
        let moved = HashSet::from(["v16".to_owned()]);
        assert!(!read_enough(&major, &major[6], &moved));
        // Not known to move, it is a name that is not semver: every
        // release then goes by branch point, and seven are there.
        assert!(read_enough(&major, &major[6], &none));
        // tmux: names that are not semver. Each can start a line.
        let tmux: Vec<Tag> = ["3.8", "3.7c", "3.7b", "3.7a", "3.7", "3.6b", "3.6a"]
            .iter()
            .enumerate()
            .map(|(i, n)| t(n, 1_796_000_000_000 - i as i64 * 30 * DAY_MS, false))
            .collect();
        assert!(!read_enough(&tmux[..6], &tmux[5], &none));
        assert!(read_enough(&tmux, &tmux[6], &none));
    }
}
