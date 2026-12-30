//! When the thing a change waits on usually comes (#669 items 1 and 2,
//! #891 item 5, doc 72 section 3): the muted row under the Path. The PR
//! view and the Following tab's preview draw it through this one
//! function, so the words are the same in both.

use gic_core::main_ci_time::{self as main_ci, Expected};
use gic_core::release_rhythm::{self as rhythm, Rhythm};
use gic_core::review_wait::{self as review, Wait};
use gic_core::standing::Stage;
use ratatui::text::Span;

use super::text::{clean, width};
use crate::theme::Theme;

/// The numbers a read gave a change. `None`: not read, or not known.
#[derive(Debug, Clone, Copy, Default)]
pub struct Usual<'a> {
    /// How long CI on main usually takes, with `done_by_ms` of the
    /// change's own commit.
    pub main_ci: Option<&'a Expected>,
    /// The branch it landed on, as stored. Host text.
    pub branch: Option<&'a str>,
    /// How often the repo releases.
    pub rhythm: Option<&'a Rhythm>,
    /// How long the repo's merged PRs waited for a first review, filled
    /// only while the change waits for review (`review_wait::waits`).
    pub review: Option<&'a Wait>,
}

/// The row for a change at `stage`: in review, how long the repo's merged
/// PRs waited for a first review, when the read filled it; at `main_ci`,
/// when CI on main is usually done, as a clock time in `tz`; while
/// unreleased, how often the repo releases. Muted, with its count, window and source: in `room`
/// the source goes first, then the window; the count stays. No number,
/// no commit that waits, or another stage: `None`. Nothing is read here.
/// In parts, which the views join with ` · `: a row breaks between two,
/// never inside one that fits (#983).
pub fn line(
    stage: Stage,
    usual: Usual<'_>,
    room: usize,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
    t: &Theme,
) -> Option<Vec<Vec<Span<'static>>>> {
    let words: Vec<String> = match stage {
        Stage::Review => {
            let Some(Wait::Usual(u)) = usual.review else {
                return None;
            };
            review::Fit::ALL.iter().map(|fit| u.words(*fit)).collect()
        }
        Stage::MainCi => {
            let Some(Expected::Usual(u)) = usual.main_ci else {
                return None;
            };
            // A clock time, from the waiting commit's first run, as doc 72
            // measured it. No commit waits: nothing to say.
            let by = clock(u.done_by_ms?, now_ms, tz)?;
            let ci = match usual.branch {
                Some(branch) => format!("CI on {}", clean(branch)),
                None => "main CI".to_owned(),
            };
            [
                main_ci::Fit::Whole,
                main_ci::Fit::NoSource,
                main_ci::Fit::CountOnly,
            ]
            .map(|fit| format!("{ci} usually done by {by} {}", u.basis(fit)))
            .into()
        }
        Stage::Unreleased => {
            let Some(Rhythm::Usual(u)) = usual.rhythm else {
                return None;
            };
            [
                rhythm::Fit::Whole,
                rhythm::Fit::NoSource,
                rhythm::Fit::CountOnly,
            ]
            .map(|fit| u.words(fit))
            .into()
        }
        _ => return None,
    };
    // The widest that fits; the last, the count, always.
    let last = words.len().saturating_sub(1);
    let text = words
        .iter()
        .take(last)
        .find(|w| width(w) <= room)
        .or(words.last())?
        .clone();
    let parts = text
        .split(SEP)
        .map(|p| vec![Span::styled(p.to_owned(), t.muted)]);
    Some(parts.collect())
}

/// What joins the parts of core's words.
const SEP: &str = " · ";

/// A time "by" in `tz`, up to the next whole minute so it stays true (as
/// `main_ci_time` rounds a duration): `14:32` today, else with its day
/// (`Tue 1 Dec 00:15`), as the feeds name days.
fn clock(at_ms: i64, now_ms: i64, tz: &jiff::tz::TimeZone) -> Option<String> {
    let at_ms = at_ms.checked_add(59_999)?.div_euclid(60_000) * 60_000;
    let at = jiff::Timestamp::from_millisecond(at_ms)
        .ok()?
        .to_zoned_datetime(tz.clone());
    let today = jiff::Timestamp::from_millisecond(now_ms)
        .ok()
        .map(|t| t.to_zoned_datetime(tz.clone()).date());
    let time = at.strftime("%H:%M").to_string();
    Some(match today {
        Some(d) if d == at.date() => time,
        _ => format!("{} {time}", super::feed::day(at.date(), now_ms, tz)),
    })
}
