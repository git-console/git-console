//! Messages and freshness (NEX-157), both in the app's header row. The
//! view's freshness line sits at the right end, in a room of fixed width.
//! A message about the last key or write takes the room of the key hints
//! for a short time. Both are static: no spinner, no motion, and nothing
//! moves the layout.

use std::cell::Cell;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::Ctx;
use super::text::{clean, fit, line_width, span_width, width};
use crate::format::{age, ago, duration};
use crate::theme::Theme;

/// The words for a failed read in the freshness line: one list, so every
/// view says the same (NEX-231). The view says why.
/// A read from the host failed: a sync, a PR's detail, a diff, files.
pub const SYNC_FAILED: &str = "sync failed";
/// The session cannot reach the account: no token, the host refused it,
/// or the network is down. The view's banner says which (NEX-224).
pub const NOT_CONNECTED: &str = "not connected";
/// A read of the cache failed.
pub const READ_FAILED: &str = "read failed";

/// What a write key says when writes are off: read-only mode's words
/// (NEX-82), or the demo's (ADR 0038).
pub fn no_write(demo: bool) -> String {
    if demo {
        gic_core::demo::NO_WRITE.to_owned()
    } else {
        gic_core::Error::ReadOnly.to_string()
    }
}

/// `Reading the checks…`: the one word for data on its way (NEX-231),
/// from the cache or from the host.
pub fn reading(what: &str, ellipsis: &str) -> String {
    format!(" Reading {what}{ellipsis}")
}

/// How long a wait stays blank (NEX-255): a read that answers sooner
/// never flashes a label.
pub const QUIET_MS: i64 = 300;

/// A wait the user started: a view that reads its data (NEX-255). The
/// first frame that draws it starts the clock. Nothing shows for 300 ms,
/// then `Reading the checks…`, and from 1 s on the whole seconds so far.
/// The label is static between two seconds: no spinner.
#[derive(Debug, Default)]
pub struct Wait(Cell<Option<i64>>);

impl Wait {
    /// The label for this frame; empty while the wait is quiet, so the
    /// row is there and nothing moves when the words appear.
    pub fn label(&self, what: &str, ellipsis: &str, now_ms: i64) -> String {
        let since = self.0.get().unwrap_or(now_ms);
        self.0.set(Some(since));
        match now_ms - since {
            w if w < QUIET_MS => String::new(),
            w if w < 1_000 => reading(what, ellipsis),
            w => format!("{} {}", reading(what, ellipsis), duration(w)),
        }
    }

    /// Which label shows now: -1 while quiet (or before the first
    /// frame), else the whole seconds so far. A view that keeps its rows
    /// keys them on this.
    pub fn step(&self, now_ms: i64) -> i64 {
        match self.0.get().map(|since| now_ms - since) {
            Some(w) if w >= QUIET_MS => w / 1_000,
            _ => -1,
        }
    }

    /// When the label next changes. `None` before a frame drew it. The
    /// view asks only while it still waits.
    pub fn next_frame_ms(&self, now_ms: i64) -> Option<i64> {
        let since = self.0.get()?;
        Some(match now_ms - since {
            w if w < QUIET_MS => since + QUIET_MS,
            w => since + (w / 1_000 + 1) * 1_000,
        })
    }

    /// The data came: the next wait starts its own clock.
    pub fn end(&self) {
        self.0.set(None);
    }
}

/// Why a feed shows no rows, when its data is not complete: never
/// "nothing happened" then (NEX-231). `None`: the feed is complete.
pub fn partial_empty(unsynced: bool, failed: bool) -> Option<&'static str> {
    if unsynced {
        Some("Nothing stored for this window yet: not all repos are synced")
    } else if failed {
        Some("Nothing stored for this window: some repos failed to sync")
    } else {
        None
    }
}

/// How long an info or success message stays. A failure stays until the
/// next key: an error the user did not see is a silent failure.
pub const MESSAGE_MS: i64 = 5_000;

/// What a message reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Dim: what a key did or why it did nothing.
    Info,
    /// Green with the ok glyph: a copy or a write went through.
    Success,
    /// Red with the bad glyph: something failed.
    Failure,
}

/// One message for the header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub text: String,
    pub tone: Tone,
}

impl Message {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Info,
        }
    }

    pub fn success(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Success,
        }
    }

    pub fn failure(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            tone: Tone::Failure,
        }
    }

    /// The message in `room` cells, as the header draws it. Its text can
    /// hold host text (an error), so it is cleaned.
    pub fn span(&self, ctx: &Ctx<'_>, room: usize) -> Span<'static> {
        let t = ctx.theme;
        let text = clean(&self.text);
        let (text, style) = match self.tone {
            Tone::Info => (format!(" {text}"), t.muted),
            Tone::Success => (format!(" {} {text}", t.icons.ok), t.good),
            Tone::Failure => (format!(" {} {text}", t.icons.bad), t.alert),
        };
        Span::styled(
            fit(&text, room, t.icons.ellipsis).trim_end().to_owned(),
            style,
        )
    }
}

/// The top line's badge (NEX-292): the default branches of my world that
/// are red now, in every view. Built when the session says they changed;
/// a frame only picks a form. It is no freshness: the app draws it apart
/// from the view's `status` line, whose `alert` spans mean a failed read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedBadge {
    /// `org/api-gateway`, or `3 repos` for more than one.
    what: String,
    /// When the one red branch turned red, if the stored runs say so.
    since_ms: Option<i64>,
    /// The stalest sync of the red repos. `None`: one never had a good
    /// sync, so nothing says the red is current.
    synced_at_ms: Option<i64>,
    /// More than one red branch: `what` is their count.
    counted: bool,
}

impl RedBadge {
    /// `None`: no branch is red, or none is known to be.
    pub fn of(red: &[gic_core::ci::RedMain]) -> Option<Self> {
        let synced = red.iter().map(|r| r.synced_at_ms);
        let synced_at_ms = synced.reduce(|a, b| a.zip(b).map(|(a, b)| a.min(b)))?;
        match red {
            [] => None,
            [one] => Some(Self {
                what: clean(&one.repo),
                since_ms: one.since_ms,
                synced_at_ms,
                counted: false,
            }),
            many => Some(Self {
                what: count(many.len() as u64, "repo", "repos"),
                since_ms: None,
                synced_at_ms,
                counted: true,
            }),
        }
    }

    /// The data is past due, by `Fresh::stale` and the `:ci` board's
    /// limit. A running read does not count: a repo that fails every sync
    /// would drop the state during each read.
    pub fn stale(&self, now_ms: i64) -> bool {
        self.synced_at_ms.is_none_or(|at| {
            Fresh {
                at_ms: Some(at),
                reading: false,
                connecting: false,
                failed: None,
                stale_after_ms: super::pr_list::STALE_AFTER_MS,
                ended_ms: None,
                no_age: None,
                no_age_short: None,
            }
            .stale(now_ms)
        })
    }

    /// The longest form that fits, whole: with what is red in `whole`
    /// cells, else the bare words in `short` cells. `None`: not even that
    /// fits. Never a cut name or number. Each form is measured as it
    /// shows, so stale words take their own room. Stale data is `warn`,
    /// and keeps `alert`'s bold, which alone marks it without colour.
    pub fn span(&self, ctx: &Ctx<'_>, whole: usize, short: usize) -> Option<Span<'static>> {
        let t = ctx.theme;
        let style = if self.stale(ctx.now_ms) {
            t.warn.add_modifier(t.alert.add_modifier)
        } else {
            t.alert
        };
        let [named, bare] = self.forms(ctx.now_ms, t);
        [(named, whole), (bare, short)]
            .into_iter()
            .find(|(form, room)| width(form) <= *room)
            .map(|(form, _)| Span::styled(form, style))
    }

    /// Its forms: with what is red, and the bare words.
    pub fn forms(&self, now_ms: i64, t: &crate::theme::Theme) -> [String; 2] {
        let stale = self.stale(now_ms);
        let words = if stale { stale_words() } else { "main red" };
        let bare = format!("{} {words}", t.icons.bad);
        let mut named = format!("{bare} · {}", self.what);
        if let Some(time) = self.time(now_ms, stale) {
            named = format!("{named} {time}");
        }
        [named, bare]
    }

    /// The time after the repo. Current: how long it is red, `2h`. Stale:
    /// when gic last saw it red, `14h ago`. A count names no repo, so it
    /// has no time.
    fn time(&self, now_ms: i64, stale: bool) -> Option<String> {
        match (self.counted, stale) {
            (true, _) => None,
            (false, true) => self.synced_at_ms.map(|at| ago(now_ms, at)),
            (false, false) => self.since_ms.map(|at| age(now_ms, at)),
        }
    }
}

/// What a badge of stale data says (NEX-292, founder 2026-11-05).
fn stale_words() -> &'static str {
    "main was red"
}

/// How fresh a view's data is: the same words in every view.
#[derive(Debug, Clone, Copy)]
pub struct Fresh<'a> {
    /// When the data on screen was read from the host; `None`: not yet.
    pub at_ms: Option<i64>,
    /// A read for this view's data runs now.
    pub reading: bool,
    /// The session connects (reads the token): it says so instead of
    /// "updating" (NEX-182).
    pub connecting: bool,
    /// Why the last read failed, if it did.
    pub failed: Option<&'a str>,
    /// Older than this, with no read running, the data is STALE.
    pub stale_after_ms: i64,
    /// When the last good read ended, if it is known: its age counts
    /// from there, so a long healthy read is never STALE (NEX-103). The
    /// later of it and `at_ms` counts: another process's read can be
    /// newer than this process's last end (NEX-338).
    pub ended_ms: Option<i64>,
    /// Why there is no age, when the view knows more than "not read yet":
    /// a feed with repos that never synced.
    pub no_age: Option<&'a str>,
    /// The words of `no_age` in a narrow header (at most 20 cells);
    /// `None`: the feeds' " not all synced" (NEX-228).
    pub no_age_short: Option<&'a str>,
}

impl Fresh<'_> {
    /// The data is past due and no read runs: it may be out of date.
    /// Data whose age reads "just now" is never STALE (NEX-338): the
    /// words would contradict each other, and ages repaint by the minute.
    pub fn stale(&self, now_ms: i64) -> bool {
        !self.reading && !self.connecting && self.past_due(now_ms)
    }

    /// The data is older than its limit, also while a read runs: the
    /// facts are as old as before until the read ends. Each of them then
    /// says its age (`ViewAge::each`).
    pub fn past_due(&self, now_ms: i64) -> bool {
        self.ended_ms
            .max(self.at_ms)
            .is_some_and(|at| now_ms.saturating_sub(at) > self.stale_after_ms)
            && self
                .at_ms
                .is_none_or(|at| now_ms.saturating_sub(at) >= gic_core::time::NOW_MS)
    }

    /// `synced 3m ago`; `updating · data from 3m ago` (dim) while a read
    /// runs; `STALE · data from 3h ago` (warn) when past due; red only
    /// when the last read failed, with why. The age comes before why, so
    /// a narrow header that cuts the line keeps it.
    pub fn spans(&self, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        // A narrow header has room for short words only. With no age it
        // says only the state: "no data" was untrue above rows from the
        // cache, and a reason after the state did not fit (NEX-278).
        // Wide, "not synced yet": a first sync shows the rows of its
        // first pages before it ends (NEX-224).
        let data = match (self.at_ms, ctx.narrow) {
            (Some(at), false) => Some(format!("data from {}", ago(now, at))),
            (Some(at), true) => Some(ago(now, at)),
            (None, false) => Some(self.no_age.unwrap_or("not synced yet").to_owned()),
            (None, true) => None,
        };
        let then = |state: &str| match &data {
            Some(d) => format!(" {state} · {d}"),
            None => format!(" {state}"),
        };
        // Nothing is read while the session cannot reach the account.
        let failed = ctx.blocked.map(|b| b.header()).or(self.failed);
        if let Some(why) = failed {
            // Narrow: no room for why; the view says it.
            let text = match &data {
                Some(d) if !ctx.narrow => format!(" {} {d} · {}", t.icons.bad, clean(why)),
                _ => then(&format!("{} failed", t.icons.bad)),
            };
            // Red until a read works, also while the next one runs.
            return vec![Span::styled(text, t.alert)];
        }
        let (text, style): (String, Style) = match (self.at_ms, &data) {
            // Narrow: the age first, as the room cuts the end.
            (_, Some(d)) if self.connecting && ctx.narrow => {
                (format!(" {d} · connecting"), t.muted)
            }
            _ if self.connecting => (then("connecting"), t.muted),
            _ if self.reading => (then("updating"), t.muted),
            (Some(_), Some(d)) if self.stale(now) => (format!(" STALE · {d}"), t.warn),
            (Some(at), _) => (format!(" synced {}", ago(now, at)), t.muted),
            // The short form of `no_age`: the view's own, else the feeds'.
            (None, _) if ctx.narrow && self.no_age.is_some() => (
                format!(" {}", self.no_age_short.unwrap_or("not all synced")),
                t.muted,
            ),
            (None, _) if ctx.narrow => (" not read yet".to_owned(), t.muted),
            (None, _) => (
                format!(" {}", self.no_age.unwrap_or("not read yet")),
                t.muted,
            ),
        };
        vec![Span::styled(text, style)]
    }

    pub fn line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        Line::from(self.spans(ctx))
    }
}

/// The age of a view's data, which the view says once (NEX-449): the PR
/// view in its header, the preview in its foot. A fact says its own age
/// only when that is another one, as `ago` rounds it, so an older fact
/// always says it. The one rule for both views.
#[derive(Debug, Clone, Copy)]
pub struct ViewAge {
    now_ms: i64,
    at_ms: i64,
    /// The view's data is past due (also while a read runs), or its last
    /// read failed: each fact says its age.
    each: bool,
}

impl ViewAge {
    pub fn new(now_ms: i64, at_ms: i64) -> Self {
        Self {
            now_ms,
            at_ms,
            each: false,
        }
    }

    /// Each fact says its age when `each`.
    pub fn each(self, each: bool) -> Self {
        Self { each, ..self }
    }

    /// How old a fact read at `at_ms` is, when that is more than `most_ms`.
    pub fn past(&self, at_ms: i64, most_ms: i64) -> Option<String> {
        let old = self.now_ms.saturating_sub(at_ms) > most_ms;
        old.then(|| crate::format::age(self.now_ms, at_ms))
    }

    /// `as of 3m ago` for a fact read at `at_ms`; `None`: the view says it.
    pub fn of(&self, at_ms: i64) -> Option<String> {
        let own = ago(self.now_ms, at_ms);
        (self.each || own != ago(self.now_ms, self.at_ms)).then(|| format!("as of {own}"))
    }

    /// ` · as of 3m ago`, muted, after a fact.
    pub fn after(&self, at_ms: i64, t: &Theme) -> Option<Span<'static>> {
        let own = self.of(at_ms)?;
        Some(Span::styled(format!(" \u{b7} {own}"), t.muted))
    }

    /// ` (as of 3m ago)`, muted: for one part of a row of parts.
    pub fn within(&self, at_ms: i64, t: &Theme) -> Option<Span<'static>> {
        let own = self.of(at_ms)?;
        Some(Span::styled(format!(" ({own})"), t.muted))
    }
}

/// `line` in `room` cells: cut at the end, never wrapped.
pub fn fit_line(line: Line<'static>, room: usize, ellipsis: &str) -> Line<'static> {
    if line_width(&line) <= room {
        return line;
    }
    let mut used = 0;
    let mut spans = Vec::new();
    for span in line.spans {
        let w = span_width(&span);
        if used + w <= room {
            used += w;
            spans.push(span);
            continue;
        }
        let rest = room - used;
        if rest > 0 {
            spans.push(Span::styled(fit(&span.content, rest, ellipsis), span.style));
        }
        break;
    }
    Line::from(spans)
}

/// A feed (activity, landed) is stale after two missed world syncs: they
/// run every 15 seconds while the user is here (`events::interval`), and
/// the next starts at once when one takes longer. It counts from the end
/// of the last world sync (NEX-338): with 12 repos a healthy sync took
/// 30 s and more, so the stalest repo's read was older than the limit
/// when it ended.
pub fn feeds_stale_after_ms() -> i64 {
    let every = gic_core::events::interval(gic_core::session::schedule::Presence::Here)
        .unwrap_or(gic_core::session::schedule::FOCUSED);
    2 * i64::try_from(every.as_millis()).unwrap_or(i64::MAX / 2)
}

/// `1 repo`, `2 repos`.
pub fn count(n: impl Into<u64>, one: &str, many: &str) -> String {
    let n = n.into();
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A fact the view does not know, in the header's context block
/// (NEX-291): never a plausible default, never 0 for an unknown count.
pub const NOT_KNOWN: &str = "not known";

/// When a search was read, if its rows are all that match: a sync that saw
/// every match, with none hidden from the token.
pub fn whole(sync: Option<&gic_core::cache::SyncStatus>) -> Option<i64> {
    let s = sync.filter(|s| s.complete == Some(true) && s.hidden.is_none())?;
    s.last_synced_at_ms
}

/// The default branches for the context block (NEX-262, NEX-291): `1
/// red, 2 green, 1 ?`, of `read` branches, `unknown` of them without
/// settled CI. Before one is read: not known. `?` as for unknown CI:
/// the block's values have 19 cells.
pub fn mains(red: u64, read: u64, unknown: u64) -> String {
    if read == 0 {
        return NOT_KNOWN.to_owned();
    }
    let mut parts = Vec::new();
    if red > 0 {
        parts.push(format!("{red} red"));
    }
    let green = read.saturating_sub(red).saturating_sub(unknown);
    parts.push(format!("{green} green"));
    if unknown > 0 {
        parts.push(format!("{unknown} ?"));
    }
    parts.join(", ")
}

/// The `/` filter for the context block: its text, or `none`.
pub fn filter_fact(text: Option<&str>) -> String {
    text.map(str::trim)
        .filter(|t| !t.is_empty())
        .unwrap_or("none")
        .to_owned()
}
