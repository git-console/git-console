//! `ngt status` (NEX-440, `docs/specs/follow.md` section 5, doc 72): one
//! line for tmux, herdr or a statusline, from the cache only. Three parts:
//! what I follow that is off track (the Following tab's count), my PRs
//! that wait on me, and my merged PRs not seen in a release (both from the
//! stored Shipped census). Then the age of the oldest part:
//! `2 off track · 6+ wait on you · 4 not released · 3m ago`.
//!
//! The marks are the receipt's (#911, founder 2026-12-05): `?` for a count
//! not known, never 0; `+` for a floor (a search not read whole, or rows
//! whose part is not known). The age is always there: every view says how
//! old its data is. It is the oldest read from the host that a count rests
//! on, never the time of the cache read: "age not known" when no host time
//! is stored.

use crate::followed::FollowedView;
use crate::records::{self as r, OrUnknown, StatusRecord, value};
use crate::shipped::{self, Kind, Stored, Word};

/// One part of the line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Followed changes off track: a fact says so.
    OffTrack,
    /// My open PRs that wait on me, of the census's window and from
    /// before it (`waiting_on_you` and `waiting_on_you_before`).
    WaitingOnYou,
    /// My merged PRs of the census's window that no release holds
    /// (`not_seen_in_release`: the md's "Merged, not released").
    NotReleased,
}

impl Part {
    pub const ALL: [Self; 3] = [Self::OffTrack, Self::WaitingOnYou, Self::NotReleased];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OffTrack => "off_track",
            Self::WaitingOnYou => "waiting_on_you",
            Self::NotReleased => "not_released",
        }
    }

    /// The words after the count.
    pub fn words(self) -> &'static str {
        match self {
            Self::OffTrack => "off track",
            Self::WaitingOnYou => "wait on you",
            Self::NotReleased => "not released",
        }
    }
}

/// Why a count is a floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Floor {
    /// The follow file could not be read: my PRs alone are counted.
    FollowFile,
    /// The limit of what is followed held some changes out.
    HeldOut,
    /// A search of the census did not read every row.
    Search,
    /// Some rows' part is not known: a track, a wait or a release.
    NotKnown,
}

impl Floor {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::FollowFile => "follow_file",
            Self::HeldOut => "held_out",
            Self::Search => "search",
            Self::NotKnown => "not_known",
        }
    }

    /// Why, in words, for human output.
    fn words(self) -> &'static str {
        match self {
            Self::FollowFile => "the follow file could not be read: my PRs alone count",
            Self::HeldOut => "the limit of what is followed held some out",
            Self::Search => "a search of the census did not read every row",
            Self::NotKnown => "some rows are not known",
        }
    }
}

/// Why a count is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotKnown {
    /// Nothing followed was read: no change is chosen, and `:next`'s
    /// search for my PRs never read whole. A 0 would be a guess.
    NotRead,
    /// No census of my PRs is stored.
    NoCensus,
}

impl NotKnown {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotRead => "not_read",
            Self::NoCensus => "no_census",
        }
    }

    /// Why, in words, for human output.
    fn words(self) -> &'static str {
        match self {
            Self::NotRead => "my PRs were never read; run `ngt next --sync`",
            Self::NoCensus => "no census of my PRs is stored; run `ngt shipped --sync`",
        }
    }
}

/// One part's count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Count {
    pub part: Part,
    /// `Err`: not known, and why.
    pub count: Result<u64, NotKnown>,
    /// Why the count is a floor; empty: it is whole.
    pub floor: Vec<Floor>,
    /// When the oldest read it rests on was made. `None`: not known.
    pub as_of_ms: Option<i64>,
}

impl Count {
    /// `6`, `6+` or `?`.
    pub fn shown(&self) -> String {
        match self.count {
            Err(_) => "?".into(),
            Ok(n) if self.floor.is_empty() => n.to_string(),
            Ok(n) => format!("{n}+"),
        }
    }
}

/// The three parts, and what they were read from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub parts: [Count; 3],
    /// The census's window in days; `None`: no census is stored.
    pub census_days: Option<u32>,
    pub census_read_at_ms: Option<i64>,
}

impl Status {
    /// The parts from what is followed (as `Cache::followed_for_status`
    /// read it; its `problem` says the follow file could not be read),
    /// when `:next`'s search for my PRs last read (`mine_read_ms`), and
    /// the stored census, whatever its window: one census is stored at a
    /// time.
    pub fn of(followed: &FollowedView, mine_read_ms: Option<i64>, census: Option<&Stored>) -> Self {
        let rows: Vec<_> = followed.followed().collect();
        let mut floor = Vec::new();
        if followed.problem.is_some() {
            floor.push(Floor::FollowFile);
        }
        if followed.held_out != Some(0) {
            floor.push(Floor::HeldOut);
        }
        if rows.iter().any(|r| r.not_known()) {
            floor.push(Floor::NotKnown);
        }
        // With no row and no read of my PRs, nothing says the count is 0;
        // a count not known is no floor either.
        let count = if rows.is_empty() && mine_read_ms.is_none() {
            floor.clear();
            Err(NotKnown::NotRead)
        } else {
            Ok(rows.iter().filter(|r| r.off()).count() as u64)
        };
        let off = Count {
            part: Part::OffTrack,
            count,
            floor,
            // The oldest read it rests on: every row's, old ones too (they
            // count as much), and the search that says which PRs are mine.
            // An issue with no standing rests on the read of its closing
            // PRs (#900). Never the cache read's time: that is no read
            // from the host.
            as_of_ms: (rows.iter())
                .filter_map(|r| match &r.standing {
                    Some(s) => s.as_of_ms,
                    None => r.fixes_as_of(),
                })
                .chain(mine_read_ms)
                .min(),
        };
        let census_part = |part, words: &[Word], not_known: &[Word], kinds: &[Kind]| {
            let Some(stored) = census else {
                return Count {
                    part,
                    count: Err(NotKnown::NoCensus),
                    floor: Vec::new(),
                    as_of_ms: None,
                };
            };
            let view = shipped::View::of(stored, &shipped::Filter::default());
            let counts = view.counts();
            let sum = |of: &[Word]| -> u64 {
                (counts.iter())
                    .filter(|(w, _)| of.contains(w))
                    .map(|(_, rows)| rows.len() as u64)
                    .sum()
            };
            let mut floor = Vec::new();
            if !kinds.iter().all(|k| view.complete(*k)) {
                floor.push(Floor::Search);
            }
            if sum(not_known) > 0 {
                floor.push(Floor::NotKnown);
            }
            Count {
                part,
                count: Ok(sum(words)),
                floor,
                as_of_ms: Some(stored.read_at_ms),
            }
        };
        let waits = census_part(
            Part::WaitingOnYou,
            &[Word::WaitingOnYou, Word::WaitingOnYouBefore],
            &[Word::WaitingNotKnown, Word::WaitingNotKnownBefore],
            &[Kind::Created, Kind::OpenBefore],
        );
        let not_released = census_part(
            Part::NotReleased,
            &[Word::NotSeenInRelease],
            &[Word::ReleaseNotKnown],
            &[Kind::Merged],
        );
        Self {
            parts: [off, waits, not_released],
            census_days: census.map(|s| s.days),
            census_read_at_ms: census.map(|s| s.read_at_ms),
        }
    }

    /// When the oldest part was read. `None`: not known: no part's age is
    /// known, or a part with a count has none. A `?` part needs no age.
    pub fn as_of_ms(&self) -> Option<i64> {
        let ages: Option<Vec<i64>> = (self.parts.iter())
            .filter(|c| c.count.is_ok())
            .map(|c| c.as_of_ms)
            .collect();
        ages?.into_iter().min()
    }

    /// `2 off track · 6+ wait on you · 4 not released · 3m ago`.
    pub fn line(&self, now_ms: i64) -> String {
        let mut parts: Vec<String> = (self.parts.iter())
            .map(|c| format!("{} {}", c.shown(), c.part.words()))
            .collect();
        parts.push(match self.as_of_ms() {
            Some(at) => crate::time::ago(now_ms, at),
            None => "age not known".into(),
        });
        parts.join(" \u{b7} ")
    }

    /// Human output: the line, then why each part is `?` or a floor.
    pub fn human(&self, now_ms: i64) -> String {
        let mut lines = vec![self.line(now_ms)];
        for c in &self.parts {
            if let Err(why) = c.count {
                lines.push(format!("{}: not known: {}", c.part.words(), why.words()));
            }
            for f in &c.floor {
                lines.push(format!("{}: at least: {}", c.part.words(), f.words()));
            }
        }
        if let (Some(days), Some(at)) = (self.census_days, self.census_read_at_ms) {
            lines.push(format!(
                "census: my PRs of the last {days} days, read {}",
                crate::time::ago(now_ms, at)
            ));
        }
        lines.join("\n")
    }
}

/// The records of `ngt status`: meta, a `part` record for each part, end.
/// Counts and ngt's words only: no host text.
pub fn records(
    status: &Status,
    account: &str,
    now_ms: i64,
    follows_error: Option<&str>,
    trust: r::Trust,
) -> Vec<serde_json::Value> {
    let mut out = vec![value(StatusRecord::Meta(r::StatusMeta {
        schema: crate::agent::SCHEMA,
        command: "status",
        account: account.to_owned(),
        read_at_ms: now_ms,
        census_days: status.census_days,
        census_read_at_ms: status.census_read_at_ms,
        follows_error: follows_error.map(crate::text::clean),
        untrusted_fields: &[],
        trust,
    }))];
    for c in &status.parts {
        out.push(value(StatusRecord::Part(r::StatusPart {
            part: c.part.as_str(),
            count: match c.count {
                Ok(n) => OrUnknown::Known(n),
                Err(_) => OrUnknown::UNKNOWN,
            },
            count_unknown: c.count.err().map(NotKnown::as_str),
            complete: c.count.is_ok() && c.floor.is_empty(),
            floor: c.floor.iter().map(|f| f.as_str()).collect(),
            as_of_ms: c.as_of_ms,
        })));
    }
    out.push(value(StatusRecord::End(r::StatusEnd {
        as_of_ms: status.as_of_ms(),
        line: status.line(now_ms),
    })));
    out
}

#[cfg(test)]
mod tests;
