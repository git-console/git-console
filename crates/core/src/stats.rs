//! One way to say a number (NEX-440, doc 72 section 5): `Measure`.
//!
//! gic had three percentile rules and four time formats. A `Measure` is
//! the one rule: the median and the 25th, 75th and 90th percentiles by
//! nearest rank, of one repo's samples, each only from its own count of
//! samples ("too few" below it, never a guess). It has no mean: one slow
//! run moves a mean, and a mean of times is never what a user waits.
//! It carries what it rests on: how many samples, how many were not known
//! or left out and why, its window and from when the data covers it, its
//! source and its rule. It refuses samples of two repos: the usual time
//! of one repo is no guide to another's.

use std::collections::BTreeMap;

/// The counts a measure needs before it says each value. Below a count
/// the value is `None`: too few.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// A short fixed name, for logs and records.
    pub name: &'static str,
    /// Samples the median (`value`) needs.
    pub value_from: u64,
    /// Samples the 25th and 75th percentiles need.
    pub spread_from: u64,
    /// Samples the 90th percentile needs.
    pub p90_from: u64,
}

/// The time span a measure was asked for, both ends included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Window {
    pub from_ms: i64,
    pub to_ms: i64,
}

/// One sample: a value of one repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub repo_db_id: u64,
    pub value: i64,
}

/// Samples of more than one repo: a measure is of one repo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixedRepos {
    pub first: u64,
    pub other: u64,
}

impl std::fmt::Display for MixedRepos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "a measure is of one repo: samples of repos {} and {}",
            self.first, self.other
        )
    }
}

/// A number with what it rests on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Measure {
    /// The repo of every sample. `None`: no sample.
    pub repo_db_id: Option<u64>,
    /// The median by nearest rank. `None`: fewer samples than
    /// `rule.value_from`.
    pub value: Option<i64>,
    pub p25: Option<i64>,
    pub p75: Option<i64>,
    pub p90: Option<i64>,
    /// Samples that count.
    pub n: u64,
    /// Cases whose value is not known (not read, or gone). They are not
    /// in `n`, and never counted as a value.
    pub unknown: u64,
    /// Cases left out on purpose, by reason (a failed run, a re-run).
    pub excluded: BTreeMap<&'static str, u64>,
    /// The span asked for. `None`: not given.
    pub window: Option<Window>,
    /// From when the data covers the window: its start, or later. `None`:
    /// not known.
    pub coverage: Option<i64>,
    /// Where the samples come from, as a fixed name.
    pub source: &'static str,
    pub rule: Rule,
}

impl Measure {
    /// A measure of one repo's values, in any order.
    pub fn of_repo(
        rule: Rule,
        source: &'static str,
        repo_db_id: u64,
        values: impl IntoIterator<Item = i64>,
    ) -> Self {
        let mut v: Vec<i64> = values.into_iter().collect();
        v.sort_unstable();
        let n = v.len() as u64;
        // Nearest rank: the smallest value with at least p of them at or
        // below it.
        let rank = |p: u64, from: u64| {
            (n >= from.max(1)).then(|| {
                let at = usize::try_from((p * n).div_ceil(100)).unwrap_or(usize::MAX);
                v[at.clamp(1, v.len()) - 1]
            })
        };
        Self {
            repo_db_id: (n > 0).then_some(repo_db_id),
            value: rank(50, rule.value_from),
            p25: rank(25, rule.spread_from),
            p75: rank(75, rule.spread_from),
            p90: rank(90, rule.p90_from),
            n,
            unknown: 0,
            excluded: BTreeMap::new(),
            window: None,
            coverage: None,
            source,
            rule,
        }
    }

    /// A measure of samples, which must all be of one repo.
    pub fn of(
        rule: Rule,
        source: &'static str,
        samples: impl IntoIterator<Item = Sample>,
    ) -> Result<Self, MixedRepos> {
        let samples: Vec<Sample> = samples.into_iter().collect();
        let Some(first) = samples.first().map(|s| s.repo_db_id) else {
            return Ok(Self::of_repo(rule, source, 0, []));
        };
        if let Some(other) = samples.iter().find(|s| s.repo_db_id != first) {
            return Err(MixedRepos {
                first,
                other: other.repo_db_id,
            });
        }
        Ok(Self::of_repo(
            rule,
            source,
            first,
            samples.into_iter().map(|s| s.value),
        ))
    }

    /// Too few samples for the median: say so, never a number.
    pub fn too_few(&self) -> bool {
        self.value.is_none()
    }

    pub fn with_unknown(mut self, unknown: u64) -> Self {
        self.unknown = unknown;
        self
    }

    pub fn with_excluded(mut self, excluded: BTreeMap<&'static str, u64>) -> Self {
        self.excluded = excluded;
        self
    }

    pub fn in_window(mut self, window: Window, coverage: Option<i64>) -> Self {
        self.window = Some(window);
        self.coverage = coverage;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: Rule = Rule {
        name: "test",
        value_from: 3,
        spread_from: 4,
        p90_from: 10,
    };

    /// Nearest rank on 1..=n, each value from its own count; below the
    /// median's count the measure is "too few", never a value.
    #[test]
    fn values_by_nearest_rank_from_their_counts() {
        let m = |n: i64| Measure::of_repo(RULE, "t", 7, 1..=n);
        let two = m(2);
        assert!(two.too_few());
        assert_eq!((two.n, two.value, two.p25, two.p90), (2, None, None, None));
        assert_eq!(two.repo_db_id, Some(7));
        let three = m(3);
        assert_eq!(
            (three.value, three.p25, three.p75, three.p90),
            (Some(2), None, None, None)
        );
        let four = m(4);
        assert_eq!(
            (four.value, four.p25, four.p75),
            (Some(2), Some(1), Some(3))
        );
        let ten = m(10);
        assert_eq!(
            (ten.value, ten.p25, ten.p75, ten.p90),
            (Some(5), Some(3), Some(8), Some(9))
        );
        let eleven = m(11);
        assert_eq!((eleven.value, eleven.p90), (Some(6), Some(10)));
        // Order does not matter, and one slow value does not move the
        // median (there is no mean).
        let slow = Measure::of_repo(RULE, "t", 7, [9, 1, 5, 3, 1_000_000]);
        assert_eq!(slow.value, Some(5));
        let none = Measure::of_repo(RULE, "t", 7, []);
        assert_eq!((none.n, none.repo_db_id, none.too_few()), (0, None, true));
    }

    /// Samples of two repos are refused; one repo's are measured.
    #[test]
    fn samples_of_two_repos_are_refused() {
        let s = |repo, value| Sample {
            repo_db_id: repo,
            value,
        };
        assert_eq!(
            Measure::of(RULE, "t", [s(1, 5), s(1, 6), s(2, 7)]),
            Err(MixedRepos { first: 1, other: 2 })
        );
        let one = Measure::of(RULE, "t", [s(1, 5), s(1, 6), s(1, 7)]).unwrap();
        assert_eq!((one.repo_db_id, one.value), (Some(1), Some(6)));
        assert_eq!(Measure::of(RULE, "t", []).unwrap().n, 0);
    }

    /// What it rests on travels with it.
    #[test]
    fn it_carries_its_window_coverage_and_counts() {
        let m = Measure::of_repo(RULE, "landed_ci", 1, [1, 2, 3])
            .with_unknown(2)
            .with_excluded(BTreeMap::from([("failed", 1)]))
            .in_window(
                Window {
                    from_ms: 10,
                    to_ms: 20,
                },
                Some(12),
            );
        assert_eq!(
            (m.unknown, m.excluded["failed"], m.coverage),
            (2, 1, Some(12))
        );
        assert_eq!(
            m.window,
            Some(Window {
                from_ms: 10,
                to_ms: 20
            })
        );
        assert_eq!((m.source, m.rule.name), ("landed_ci", "test"));
    }
}
