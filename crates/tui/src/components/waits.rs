//! When the thing a change waits on usually comes (#669 items 1 and 2,
//! doc 72 section 3): the muted row under the Path. The PR view and the
//! Following tab's preview draw it through this one function, so the
//! words are the same in both.

use ngt_core::main_ci_time::{self as main_ci, Expected};
use ngt_core::release_rhythm::{self as rhythm, Rhythm};
use ngt_core::standing::Stage;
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
}

/// The row for a change at `stage`: at `main_ci`, when CI on main is
/// usually done, as a clock time in `tz`; while unreleased, how often the
/// repo releases. Muted, with its count, window and source: in `room`
/// the source goes first, then the window; the count stays. No number,
/// no commit that waits, or another stage: `None`. Nothing is read here.
pub fn line(
    stage: Stage,
    usual: Usual<'_>,
    room: usize,
    now_ms: i64,
    tz: &jiff::tz::TimeZone,
    t: &Theme,
) -> Option<Vec<Span<'static>>> {
    let words: [String; 3] = match stage {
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
        }
        _ => return None,
    };
    let [whole, no_source, count] = words;
    let text = [whole, no_source]
        .into_iter()
        .find(|w| width(w) <= room)
        .unwrap_or(count);
    Some(vec![Span::styled(text, t.muted)])
}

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
