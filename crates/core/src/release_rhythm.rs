//! Release rhythm beside "not released" (#669 item 2, doc 70 part 1, doc
//! 72 section 3): how often the repo publishes a release that holds
//! commits of its default branch. It answers "when does it ship?". A
//! number about one repo, never about a person.
//!
//! The rule, in one place for the views and the records:
//! - The samples are the gaps between the repo's published GitHub
//!   Releases in the stored list (`release_tags`), by publish time, by
//!   `stats::Measure` with `RULE`. Only the part of the list that ngt read
//!   whole counts: from `tags_complete_from_ms` (about 31 days before the
//!   read, or later when GitHub's pages ran out) to the read. Nothing
//!   older counts, and a list that was never read gives no number, never
//!   "no releases".
//! - Only stable releases count. A prerelease is left out and counted
//!   apart (`prerelease`). ngt never stores a draft. A moving tag
//!   (nightly, latest) is left out (`moving`), and so is a release that
//!   holds no commit of the stored default branch (`off_main`): a patch
//!   of an older line does not ship a new change.
//! - Releases published within `BATCH_MS` of the one before are one
//!   batch (`same_hour`): a repo that publishes several packages or lines
//!   at once releases once (doc 70: grafana's "16 m" was patch batches).
//! - A repo that has no release and no tag says nothing. A repo with
//!   only git tags has no release times (a tag's time is its commit's):
//!   no number. A release in the window that is not placed on the branch
//!   yet can be on it or not: no number.
//! - Under 5 releases (`RULE.value_from` gaps: doc 72 section 3, n ≥ 5,
//!   and the mockup's "last gaps 7 7 6 7 d"), or with a 75th percentile
//!   over `SPREAD_MAX` times the 25th (the gaps are not even: doc 70,
//!   "about every" only with even gaps), no number.
//! - The time since the last release is as of the read, never a guess
//!   about now: a release can have come since.

use std::collections::BTreeMap;

use crate::landed::{StoredTag, TagSource, TagState};
use crate::stats::{Measure, Rule, Sample, Window};

/// The rule of a repo's release gap: the median and the spread from 4
/// gaps, so 5 releases (doc 72 section 3: n ≥ 5). The list holds about
/// 31 days: at 5 gaps a repo that releases each week would never have a
/// number. The 90th percentile is not shown.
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

/// Where the samples come from: the stored list of the repo's published
/// GitHub Releases.
pub const SOURCE: &str = "releases";

/// The words for `SOURCE`.
pub const SOURCE_WORDS: &str = "GitHub Releases";

const DAY_MS: i64 = 86_400_000;

/// What ngt can say about how often a repo releases.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rhythm {
    /// The list of releases was never read.
    NotRead,
    /// The repo has no release and no tag: it says nothing.
    NoReleases,
    /// The repo has only git tags: no release times.
    TagsOnly,
    /// A release in the window is not placed on the branch yet.
    Unplaced,
    /// Releases of more than one repo: a rhythm is of one repo.
    MixedRepos,
    /// Under `RULE.value_from` gaps.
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
            Self::MixedRepos => Some("mixed_repos"),
            Self::TooFew => Some("too_few"),
            Self::Uneven => Some("uneven"),
        }
    }
}

/// A repo's usual gap between stable releases, as of a read of its list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usual {
    /// The median gap, and the 25th and 75th percentiles.
    pub p50_ms: i64,
    pub p25_ms: i64,
    pub p75_ms: i64,
    /// The measure they come from: its count, what was left out, its
    /// window (from `tags_complete_from_ms` to the read).
    pub measure: Measure,
    /// The newest stable release in the window, and its publish time.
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

    /// From the last release to the read; never below 0.
    pub fn since_last_ms(&self) -> i64 {
        (self.read_ms - self.last_at_ms).max(0)
    }

    /// Releases left out for `why` (`prerelease`, `moving`, `off_main`,
    /// `same_hour`).
    pub fn left_out(&self, why: &str) -> u64 {
        self.measure.excluded.get(why).copied().unwrap_or(0)
    }

    /// `stable releases about every 7d · last one 4d before the read (6
    /// gaps, 31 days, GitHub Releases)`. Times are cut, never rounded up.
    pub fn words(&self, fit: Fit) -> String {
        let gaps = self.gaps();
        let mut text = format!(
            "stable releases about every {} · last one {} before the read",
            crate::time::age(self.p50_ms, 0),
            crate::time::age(self.since_last_ms(), 0),
        );
        let gaps = format!("{gaps} {}", if gaps == 1 { "gap" } else { "gaps" });
        let span = self.read_ms - self.from_ms();
        let window = match span / DAY_MS {
            0 => crate::time::age(span, 0),
            1 => "1 day".to_owned(),
            d => format!("{d} days"),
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

/// The rhythm of one repo's stored releases. `tags`: each stored release
/// with the repo it is of (`release_tags`, any order); `state`: what the
/// store knows of the repo's list (`tag_state`).
pub fn of<'a>(tags: impl IntoIterator<Item = (u64, &'a StoredTag)>, state: &TagState) -> Rhythm {
    let Some(read_ms) = state.synced_ms else {
        return Rhythm::NotRead;
    };
    match state.source {
        None => return Rhythm::NotRead,
        Some(TagSource::None) => return Rhythm::NoReleases,
        Some(TagSource::Tags) => return Rhythm::TagsOnly,
        Some(TagSource::Releases) => {}
    }
    let Some(from_ms) = state.complete_from_ms else {
        return Rhythm::NotRead;
    };
    let mut excluded: BTreeMap<&'static str, u64> = BTreeMap::new();
    let mut left_out = |why| *excluded.entry(why).or_default() += 1;
    let mut stable: Vec<(u64, &StoredTag)> = Vec::new();
    // Only the part of the list read whole.
    for (repo, t) in tags.into_iter().filter(|(_, t)| t.tag.at_ms >= from_ms) {
        match (t.tag.prerelease, t.moving, t.base_seq) {
            (true, _, _) => left_out("prerelease"),
            (_, true, _) => left_out("moving"),
            (_, _, None) => return Rhythm::Unplaced,
            (_, _, Some(0)) => left_out("off_main"),
            (_, _, Some(_)) => stable.push((repo, t)),
        }
    }
    stable.sort_by(|a, b| (a.1.tag.at_ms, &a.1.tag.name).cmp(&(b.1.tag.at_ms, &b.1.tag.name)));
    // The first release of each batch, and the gaps between batches.
    let mut samples = Vec::new();
    let mut batch: Option<i64> = None;
    let mut prev: Option<i64> = None;
    for (repo, t) in &stable {
        let at = t.tag.at_ms;
        if prev.is_some_and(|p| at - p < BATCH_MS) {
            left_out("same_hour");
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
        (measure.value, measure.p25, measure.p75, stable.last())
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
    use crate::landed::Tag;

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
        }
    }

    fn state(source: TagSource) -> TagState {
        TagState {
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
            "stable releases about every 7d · last one 2d before the read (4 gaps, 31 days, GitHub Releases)"
        );
        assert_eq!(
            u.words(Fit::NoSource),
            "stable releases about every 7d · last one 2d before the read (4 gaps, 31 days)"
        );
        assert_eq!(
            u.words(Fit::CountOnly),
            "stable releases about every 7d · last one 2d before the read (4 gaps)"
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
            "stable releases about every 1d · last one 1h before the read (8 gaps, 9 days)"
        );
    }

    /// #669: prereleases are left out and counted apart; so are moving
    /// tags and releases that hold no commit of the branch.
    #[test]
    fn prereleases_are_left_out_and_counted_apart() {
        let s = state(TagSource::Releases);
        let mut tags = every(5, 7 * DAY_MS, DAY_MS);
        let mut rc = tag("v1.6.0-rc.1", READ - HOUR * 2);
        rc.tag.prerelease = true;
        let mut nightly = tag("nightly", READ - 3 * HOUR);
        (nightly.moving, nightly.base_seq) = (true, None);
        let mut lts = tag("v0.9.9", READ - 3 * DAY_MS);
        lts.base_seq = Some(0);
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
                u.left_out("off_main")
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
    /// gaps and a release not placed yet give no number.
    #[test]
    fn batches_uneven_gaps_and_unplaced_releases() {
        let s = state(TagSource::Releases);
        // Each week three packages at once: one batch a week.
        let mut tags = Vec::new();
        for (i, t) in every(5, 7 * DAY_MS, DAY_MS).into_iter().enumerate() {
            for p in 0..3 {
                tags.push(tag(&format!("pkg{p}@1.{i}.0"), t.tag.at_ms + p * 60_000));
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
            .map(|(i, &at)| tag(&format!("v{i}"), at))
            .collect();
        assert_eq!(rhythm(&uneven, &s), Rhythm::Uneven);
        let mut unplaced = every(5, 7 * DAY_MS, DAY_MS);
        unplaced[4].base_seq = None;
        assert_eq!(rhythm(&unplaced, &s), Rhythm::Unplaced);
    }
}
