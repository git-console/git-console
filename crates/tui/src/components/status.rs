//! Messages and freshness (NEX-157), both in the app's header row. The
//! view's freshness line sits at the right end, in a room of fixed width.
//! A message about the last key or write takes the room of the key hints
//! for a short time. Both are static: no spinner, no motion, and nothing
//! moves the layout.

use std::cell::Cell;

use ratatui::style::Style;
use ratatui::text::{Line, Span};

use super::Ctx;
use super::text::{clean, fit};
use crate::format::{ago, duration};

/// The words for a failed read in the freshness line: one list, so every
/// view says the same (NEX-231). The view says why.
/// A read from the host failed: a sync, a PR's detail, a diff, files.
pub const SYNC_FAILED: &str = "sync failed";
/// A read of the cache failed.
pub const READ_FAILED: &str = "read failed";

/// `Reading the checks…`: the one word for data on its way (NEX-231),
/// from the cache or from the host.
fn reading(what: &str, ellipsis: &str) -> String {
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
        Some("   Nothing stored for this window yet; not all repos synced.")
    } else if failed {
        Some("   Nothing stored for this window; some repos failed to sync.")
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
    /// from there, so a long healthy read is never STALE (NEX-103).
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
    pub fn stale(&self, now_ms: i64) -> bool {
        !self.reading
            && !self.connecting
            && self
                .ended_ms
                .or(self.at_ms)
                .is_some_and(|at| now_ms.saturating_sub(at) > self.stale_after_ms)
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
        let data = match (self.at_ms, ctx.narrow) {
            (Some(at), false) => Some(format!("data from {}", ago(now, at))),
            (Some(at), true) => Some(ago(now, at)),
            (None, false) => Some(self.no_age.unwrap_or("no data yet").to_owned()),
            (None, true) => None,
        };
        let then = |state: &str| match &data {
            Some(d) => format!(" {state} · {d}"),
            None => format!(" {state}"),
        };
        if let Some(why) = self.failed {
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

/// `line` in `room` cells: cut at the end, never wrapped.
pub fn fit_line(line: Line<'static>, room: usize, ellipsis: &str) -> Line<'static> {
    if line.width() <= room {
        return line;
    }
    let mut used = 0;
    let mut spans = Vec::new();
    for span in line.spans {
        let w = span.width();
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
/// run every 15 seconds while the user is here (`events::interval`).
pub fn feeds_stale_after_ms() -> i64 {
    let every = ngt_core::events::interval(ngt_core::session::schedule::Presence::Here)
        .unwrap_or(ngt_core::session::schedule::FOCUSED);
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

/// The default branches for the context block (NEX-262, NEX-291): `1
/// red, 2 green, 1 ?`, of `read` branches, `unknown` of them without
/// settled CI. Before one is read: not known. `?` as for unknown CI:
/// the block's values have 20 cells.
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
