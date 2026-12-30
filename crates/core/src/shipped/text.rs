//! `gic shipped --format md` and `--receipt` (NEX-440, slice 4 of doc 72):
//! text to share. Doc 72 section 2: "to share: text with counts, no
//! titles". Links are built from the host, the repo and the number, never
//! the host's own link; repo, release and label names are cleaned host
//! text, escaped for Markdown in the md. Both say when the census was
//! read and the filter it passed. A count whose search is not complete is a floor
//! (`41+`); a count of a search not read is `?`. Never 0 for a count not
//! read.
//!
//! The words were chosen in the review of the plan; review pending.

use std::collections::BTreeMap;

use super::{Kind, Row, View, Word};
use crate::standing::{Off, Track};
use crate::text::clean;
use gic_proto::Host;

/// Host text for Markdown: cleaned, and each character that Markdown
/// reads as markup inside a line escaped, so a name cannot make a
/// Markdown link, an image, an emphasis, code, HTML, an entity, a table or a mention
/// (`@team` pings a team where it is pasted). Host text never starts a
/// line. It does not stop GFM's `www.` autolink: a name that can hold a
/// dot after a space (a release tag) goes through `md_code` (#925).
fn md_text(s: &str) -> String {
    let mut out = String::new();
    for c in clean(s).chars() {
        if "\\`*_{}[]()<>#|~!&@".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Host text as a Markdown code span: cleaned, and fenced with one more
/// backtick than its longest run (with a space inside when it starts or
/// ends with one), so it shows as written and makes no link, not even
/// GFM's `www.` autolink, which `md_text` does not stop.
fn md_code(s: &str) -> String {
    let s = clean(s);
    let longest = (s.split(|c| c != '`')).map(str::len).max().unwrap_or(0);
    let fence = "`".repeat(longest + 1);
    let pad = if s.starts_with('`') || s.ends_with('`') {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{s}{pad}{fence}")
}

/// A PR's link, built from its parts (`web::url`): `?` when the repo name
/// does not pass the check.
fn link(row: &Row, host: &Host) -> String {
    let page = crate::web::Page::Pr {
        repo: row.pr.repo.full_name.clone(),
        number: row.pr.number,
        files: false,
    };
    crate::web::url(&page, host).unwrap_or_else(|| "?".into())
}

/// A PR's link with what is known of a revert: `(reverted)`, `(revert not
/// known)`.
fn marked(row: &Row, host: &Host) -> String {
    let words = super::words(row);
    let mark = if words.contains(&Word::Reverted) {
        " (reverted)"
    } else if words.contains(&Word::RevertNotKnown) {
        " (revert not known)"
    } else {
        ""
    };
    format!("{}{mark}", link(row, host))
}

/// `24 November 14:05` at an offset.
fn read_at(ms: i64, offset_s: i32) -> String {
    let (_, m, d) = date(ms, offset_s);
    let local = ms + i64::from(offset_s) * 1_000;
    let minute = local.div_euclid(60_000).rem_euclid(24 * 60);
    format!(
        "{d} {} {:02}:{:02}",
        MONTHS[m.clamp(1, 12) - 1],
        minute / 60,
        minute % 60
    )
}

/// The filter the rows passed, in words; `None`: no filter. Host text is
/// cleaned, and escaped with `esc`.
fn filter_words(view: &View<'_>, esc: fn(&str) -> String) -> Option<String> {
    let f = &view.filter;
    let mut parts = Vec::new();
    if f.public {
        parts.push("public repos only".to_owned());
    }
    if let Some(r) = &f.repo {
        parts.push(format!("repo {}", esc(r)));
    }
    if let Some(p) = &f.head_prefix {
        parts.push(format!("head prefix {}", esc(p)));
    }
    if let Some(l) = &f.label {
        parts.push(format!("label {}", esc(l)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The local UTC offsets of the window's two ends, in seconds east of UTC
/// (the CLI reads them from the system's zone). Core stays UTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    pub from_offset_s: i32,
    pub to_offset_s: i32,
}

impl Local {
    pub const UTC: Self = Self {
        from_offset_s: 0,
        to_offset_s: 0,
    };
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// `(year, month 1..=12, day)` of an instant at an offset.
fn date(ms: i64, offset_s: i32) -> (i64, usize, u32) {
    let (day, _) = crate::landed::utc_day(ms + i64::from(offset_s) * 1_000);
    let mut parts = day.split('-').map(|p| p.parse::<i64>().unwrap_or(0));
    let (y, m, d) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(1),
        parts.next().unwrap_or(1),
    );
    (
        y,
        usize::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// `UTC+1`, `UTC-3:30`, `UTC`.
fn offset_words(offset_s: i32) -> String {
    if offset_s == 0 {
        return "UTC".into();
    }
    let sign = if offset_s < 0 { '-' } else { '+' };
    let m = offset_s.unsigned_abs() / 60;
    match m % 60 {
        0 => format!("UTC{sign}{}", m / 60),
        r => format!("UTC{sign}{}:{r:02}", m / 60),
    }
}

/// "17 to 24 November (UTC+1)", "28 October to 4 November (UTC)", with the
/// years when they differ.
pub fn heading(from_ms: i64, to_ms: i64, local: Local) -> String {
    let (fy, fm, fd) = date(from_ms, local.from_offset_s);
    let (ty, tm, td) = date(to_ms, local.to_offset_s);
    let month = |m: usize| MONTHS[m.clamp(1, 12) - 1];
    let from = match (fy == ty, fm == tm) {
        (true, true) => format!("{fd}"),
        (true, false) => format!("{fd} {}", month(fm)),
        (false, _) => format!("{fd} {} {fy}", month(fm)),
    };
    let to = match fy == ty {
        true => format!("{td} {}", month(tm)),
        false => format!("{td} {} {ty}", month(tm)),
    };
    format!("{from} to {to} ({})", offset_words(local.to_offset_s))
}

/// A count as text: `?` when its search was not read, `41+` when it is a
/// floor.
fn shown(view: &View<'_>, n: usize, kind: Kind, floor: bool) -> String {
    match view.stored.search(kind) {
        None => "?".into(),
        Some(_) if floor || !view.complete(kind) => format!("{n}+"),
        Some(_) => n.to_string(),
    }
}

/// The counts the texts say, from one view.
struct Said<'a> {
    by: BTreeMap<&'static str, Vec<&'a Row>>,
}

impl<'a> Said<'a> {
    fn of(view: &View<'a>) -> Self {
        Self {
            by: (view.counts().into_iter())
                .map(|(w, rows)| (w.as_str(), rows))
                .collect(),
        }
    }

    fn rows(&self, w: Word) -> &[&'a Row] {
        self.by.get(w.as_str()).map_or(&[], Vec::as_slice)
    }

    fn n(&self, w: Word) -> usize {
        self.rows(w).len()
    }
}

/// The off reason a PR waits on me for, in words.
fn reason(row: &Row) -> Option<&'static str> {
    match row.standing.as_ref().map(|s| &s.track)? {
        Track::Off(Off::ChecksFail(_)) => Some("failing checks"),
        Track::Off(Off::ChangesRequested) => Some("changes requested"),
        Track::Off(Off::Conflict) => Some("conflict"),
        Track::Off(Off::LeftQueue(_)) => Some("left the merge queue"),
        _ => None,
    }
}

/// The counts in their order, as one line: "12 opened, 9 merged, 7
/// released, 0 reverted, 3 closed, 3 open (1 on me)". "Open" counts my
/// open PRs of the window and those from before it; so do "on me" and
/// "not known".
fn counts_line(view: &View<'_>, said: &Said<'_>) -> String {
    let m = Kind::Merged;
    let open_kinds_complete = view.complete(Kind::Created) && view.complete(Kind::OpenBefore);
    let both_read = view.stored.search(Kind::Created).is_some()
        && view.stored.search(Kind::OpenBefore).is_some();
    let open_shown = |n: usize| match (both_read, open_kinds_complete) {
        (false, _) => "?".to_owned(),
        (true, false) => format!("{n}+"),
        (true, true) => n.to_string(),
    };
    let open = said.n(Word::Open) + said.n(Word::OpenBefore);
    let on_me = said.n(Word::WaitingOnYou) + said.n(Word::WaitingOnYouBefore);
    let not_known = said.n(Word::WaitingNotKnown) + said.n(Word::WaitingNotKnownBefore);
    let waits = match not_known {
        0 => format!("{} on me", open_shown(on_me)),
        n => format!("{} on me, {n} not known", open_shown(on_me)),
    };
    format!(
        "{} opened, {} merged, {} released, {} reverted, {} closed, {} open ({waits})",
        shown(view, said.n(Word::Opened), Kind::Created, false),
        shown(view, said.n(Word::Merged), m, false),
        shown(
            view,
            said.n(Word::Released),
            m,
            said.n(Word::ReleaseNotKnown) > 0
        ),
        shown(
            view,
            said.n(Word::Reverted),
            m,
            said.n(Word::RevertNotKnown) > 0
        ),
        shown(view, said.n(Word::Closed), Kind::Closed, false),
        open_shown(open),
    )
}

/// The Shipped tab's first line (the founder's mockup, doc 72): `41
/// opened → 29 merged → 24 released · 1 reverted · 3 closed · 9 open, 6
/// wait on you`. The same counts and marks as the md: a floor is `41+`,
/// a search not read `?`. Open and wait on you count my open PRs of the
/// window and those from before it.
pub fn tab_counts(view: &View<'_>) -> String {
    let said = Said::of(view);
    let m = Kind::Merged;
    let open_kinds_complete = view.complete(Kind::Created) && view.complete(Kind::OpenBefore);
    let both_read = view.stored.search(Kind::Created).is_some()
        && view.stored.search(Kind::OpenBefore).is_some();
    let open_shown = |n: usize, floor: bool| match (both_read, open_kinds_complete && !floor) {
        (false, _) => "?".to_owned(),
        (true, false) => format!("{n}+"),
        (true, true) => n.to_string(),
    };
    let open = said.n(Word::Open) + said.n(Word::OpenBefore);
    let on_me = said.n(Word::WaitingOnYou) + said.n(Word::WaitingOnYouBefore);
    let not_known = said.n(Word::WaitingNotKnown) + said.n(Word::WaitingNotKnownBefore);
    format!(
        "{} opened \u{2192} {} merged \u{2192} {} released \u{b7} {} reverted \u{b7} {} closed \u{b7} {} open, {} wait on you",
        shown(view, said.n(Word::Opened), Kind::Created, false),
        shown(view, said.n(Word::Merged), m, false),
        shown(
            view,
            said.n(Word::Released),
            m,
            said.n(Word::ReleaseNotKnown) > 0
        ),
        shown(
            view,
            said.n(Word::Reverted),
            m,
            said.n(Word::RevertNotKnown) > 0
        ),
        shown(view, said.n(Word::Closed), Kind::Closed, false),
        open_shown(open, false),
        open_shown(on_me, not_known > 0),
    )
}

/// The Shipped tab's second line: how much of the census was read, and
/// for whom. `41 of 41 PRs read · what your token sees` when every search
/// read every row: then the stored rows are all the PRs, each once.
/// Else `900 of 1,016 search results read`: a PR opened and merged in
/// the window is in two searches, and GitHub's counts say nothing of how
/// many PRs that is (review of #938). Rows GitHub hid from the token are
/// counted. A search not stored counts as not read.
pub fn tab_read(view: &View<'_>) -> String {
    let s = view.stored;
    let searches: Vec<_> = Kind::ALL.iter().filter_map(|k| s.search(*k)).collect();
    let read: u64 = searches.iter().map(|x| x.read).sum();
    let total: u64 = searches.iter().map(|x| x.total).sum();
    let hidden: u64 = searches.iter().map(|x| x.hidden).sum();
    let whole = searches.len() == Kind::ALL.len() && searches.iter().all(|x| x.complete());
    let mut out = if whole {
        let prs = thousands(s.rows.len() as u64);
        let unit = if s.rows.len() == 1 { "PR" } else { "PRs" };
        format!("{prs} of {prs} {unit} read")
    } else {
        format!(
            "{} of {} search results read",
            thousands(read),
            thousands(total)
        )
    };
    if searches.len() < Kind::ALL.len() {
        out.push_str(" \u{b7} a search not read");
    }
    if hidden > 0 {
        out.push_str(&format!(
            " \u{b7} {} hidden from your token",
            thousands(hidden)
        ));
    }
    out.push_str(" \u{b7} what your token sees");
    if view.not_known > 0 {
        out.push_str(&format!(
            " \u{b7} {} not known to pass the filter",
            view.not_known
        ));
    }
    out
}

/// `1,016`.
fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `--format md`: the window, the counts, then Released (by repo and
/// release; `(pre)` after the prerelease of a repo that publishes only
/// prereleases, #949), In a prerelease (by repo and prerelease, #904),
/// Merged, not released, Release not known, and Waits, each PR as its
/// URL. No titles.
/// `host`: the account's host's domain; github.com when it does not parse.
pub fn md(view: &View<'_>, local: Local, host: &str) -> String {
    let host = &Host::parse(host).unwrap_or_else(|_| Host::github_com());
    let said = Said::of(view);
    let s = view.stored;
    let mut out = vec![format!("## {}", heading(s.from_ms, s.to_ms, local))];
    let mut read = format!("Read {}", read_at(s.read_at_ms, local.to_offset_s));
    if let Some(f) = filter_words(view, md_text) {
        read = format!("{read} · {f}");
    }
    out.extend([read, String::new(), counts_line(view, &said)]);
    let pre = said.n(Word::Prereleased);
    let unseen = said.n(Word::NotSeenInRelease);
    let elsewhere = said.n(Word::MergedElsewhere);
    let unknown = said.n(Word::ReleaseNotKnown);
    let revert_unknown = said.n(Word::RevertNotKnown);
    let notes: Vec<String> = [
        (pre, "in a prerelease, no stable yet"),
        (unseen, "not seen in a release"),
        (unknown, "release not known"),
        (revert_unknown, "revert not known"),
        (elsewhere, "merged into another branch"),
    ]
    .into_iter()
    .filter(|(n, _)| *n > 0)
    .map(|(n, w)| format!("{n} {w}"))
    .collect();
    if !notes.is_empty() {
        out.push(notes.join(" · "));
    }
    let urls = |rows: &[&Row]| rows.iter().map(|r| marked(r, host)).collect::<Vec<_>>();
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            out.push(String::new());
            out.push(format!("**{title}**"));
            out.extend(lines);
        }
    };
    // Released: one line per repo and release, the oldest repo name first.
    let mut released: BTreeMap<(String, String), Vec<&Row>> = BTreeMap::new();
    for row in said.rows(Word::Released) {
        // In a code span: a tag such as `www.example.com/x` is no
        // autolink there (#925); `md_code` keeps the span whole.
        let tag = (row.standing.as_ref())
            .and_then(|st| st.release.as_deref())
            .map_or_else(|| "?".to_owned(), md_code);
        // A repo of prereleases only: its prerelease is its release,
        // marked as such (#949).
        let tag = match row.standing.as_ref().is_some_and(|st| st.pre_release()) {
            true => format!("{tag} (pre)"),
            false => tag,
        };
        released
            .entry((md_text(&row.pr.repo.full_name), tag))
            .or_default()
            .push(row);
    }
    section(
        "Released",
        (released.iter())
            .map(|((repo, tag), rows)| format!("- {repo} {tag}: {}", urls(rows).join(", ")))
            .collect(),
    );
    // In a prerelease (#904): by repo and prerelease, as Released.
    let mut prereleased: BTreeMap<(String, String), Vec<&Row>> = BTreeMap::new();
    for row in said.rows(Word::Prereleased) {
        // A code span, as in Released (#925).
        let tag = (row.standing.as_ref())
            .and_then(|st| st.prerelease.as_ref())
            .map_or_else(|| "?".to_owned(), |p| md_code(&p.name));
        prereleased
            .entry((md_text(&row.pr.repo.full_name), tag))
            .or_default()
            .push(row);
    }
    section(
        "In a prerelease, no stable yet",
        (prereleased.iter())
            .map(|((repo, tag), rows)| format!("- {repo} {tag} (pre): {}", urls(rows).join(", ")))
            .collect(),
    );
    let by_repo = |rows: &[&Row]| {
        let mut m: BTreeMap<String, Vec<&Row>> = BTreeMap::new();
        for r in rows {
            m.entry(md_text(&r.pr.repo.full_name)).or_default().push(r);
        }
        (m.iter())
            .map(|(repo, rows)| format!("- {repo}: {}", urls(rows).join(", ")))
            .collect::<Vec<_>>()
    };
    section(
        "Merged, not released",
        by_repo(said.rows(Word::NotSeenInRelease)),
    );
    section(
        "Release not known",
        by_repo(said.rows(Word::ReleaseNotKnown)),
    );
    // Waits: the off reasons as counts, then each PR with its reason.
    let mut waiting: Vec<&Row> = said.rows(Word::WaitingOnYou).to_vec();
    waiting.extend(said.rows(Word::WaitingOnYouBefore));
    let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
    for r in &waiting {
        *reasons.entry(reason(r).unwrap_or("?")).or_default() += 1;
    }
    let mut waits = Vec::new();
    if !waiting.is_empty() {
        let counted: Vec<String> = (reasons.iter())
            .map(|(why, n)| format!("{n} {why}"))
            .collect();
        waits.push(format!("- on me: {}", counted.join(", ")));
        waits.extend(
            (waiting.iter()).map(|r| format!("- {}: {}", link(r, host), reason(r).unwrap_or("?"))),
        );
    }
    let mut unknown_waits: Vec<&Row> = said.rows(Word::WaitingNotKnown).to_vec();
    unknown_waits.extend(said.rows(Word::WaitingNotKnownBefore));
    if !unknown_waits.is_empty() {
        waits.push(format!("- not known: {}", urls(&unknown_waits).join(", ")));
    }
    section("Waits", waits);
    if view.not_known > 0 {
        out.push(String::new());
        out.push(format!(
            "{} not known to pass the filter (in no count)",
            view.not_known
        ));
    }
    out.join("\n") + "\n"
}

/// The inner width of the receipt's box, and of its bars.
const BOX: usize = 46;
const BAR: usize = 30;

/// `--receipt`: counts and bars only, in a box, under the window's dates,
/// the read time and the filter. No titles, no URLs.
pub fn receipt(view: &View<'_>, local: Local) -> String {
    let said = Said::of(view);
    let m = Kind::Merged;
    let open = said.n(Word::Open) + said.n(Word::OpenBefore);
    let open_known = view.stored.search(Kind::Created).is_some()
        && view.stored.search(Kind::OpenBefore).is_some();
    let open_text = match (
        open_known,
        view.complete(Kind::Created) && view.complete(Kind::OpenBefore),
    ) {
        (false, _) => "?".to_owned(),
        (true, false) => format!("{open}+"),
        (true, true) => open.to_string(),
    };
    let lines: Vec<(&str, usize, String)> = vec![
        (
            "opened",
            said.n(Word::Opened),
            shown(view, said.n(Word::Opened), Kind::Created, false),
        ),
        (
            "merged",
            said.n(Word::Merged),
            shown(view, said.n(Word::Merged), m, false),
        ),
        (
            "released",
            said.n(Word::Released),
            shown(
                view,
                said.n(Word::Released),
                m,
                said.n(Word::ReleaseNotKnown) > 0,
            ),
        ),
        (
            "reverted",
            said.n(Word::Reverted),
            shown(
                view,
                said.n(Word::Reverted),
                m,
                said.n(Word::RevertNotKnown) > 0,
            ),
        ),
        ("open", open, open_text),
    ];
    let max = lines.iter().map(|(_, n, _)| *n).max().unwrap_or(0).max(1);
    let row = |text: String| {
        let pad = BOX.saturating_sub(text.chars().count() + 2);
        format!("│ {text}{} │", " ".repeat(pad))
    };
    let repos: std::collections::BTreeSet<u64> =
        view.rows.iter().map(|r| r.pr.repo.db_id).collect();
    let releases: std::collections::BTreeSet<(u64, String)> = (said.rows(Word::Released).iter())
        .filter_map(|r| Some((r.pr.repo.db_id, r.standing.as_ref()?.release.clone()?)))
        .collect();
    let s = view.stored;
    let mut out = vec![
        format!("┌{}┐", "─".repeat(BOX)),
        row(heading(s.from_ms, s.to_ms, local)),
        row(format!("read {}", read_at(s.read_at_ms, local.to_offset_s))),
    ];
    if let Some(f) = filter_words(view, clean) {
        out.push(row(f));
    }
    out.extend([
        row(format!(
            "{} days, {} {}",
            view.stored.days,
            repos.len(),
            if repos.len() == 1 { "repo" } else { "repos" }
        )),
        row(String::new()),
    ]);
    let mut any_unknown = false;
    for (name, n, text) in &lines {
        let bar = if text == "?" {
            any_unknown = true;
            "·".repeat(BAR)
        } else {
            let full = (n * BAR).div_ceil(max).min(BAR);
            let full = if *n == 0 { 0 } else { full };
            format!("{}{}", "█".repeat(full), "·".repeat(BAR - full))
        };
        out.push(row(format!("{name:<9}{text:>4} {bar}")));
    }
    out.push(row(String::new()));
    out.push(row(format!(
        "in {} {}",
        releases.len(),
        if releases.len() == 1 {
            "release"
        } else {
            "releases"
        }
    )));
    out.push(format!("└{}┘", "─".repeat(BOX)));
    if any_unknown {
        out.push("? not known".into());
    }
    out.join("\n") + "\n"
}
