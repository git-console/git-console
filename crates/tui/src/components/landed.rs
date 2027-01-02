//! `:landed` (NEX-50): what landed on my repos' default branches, newest
//! first, grouped by local day. Each commit shows its PR, the CI on it
//! (`push` and `merge_group` workflows) and the first release that holds
//! it (NEX-65). What is not known says so; the header says how far to
//! trust the list. Enter and `C` on a commit with no PR number open its
//! workflow runs, and `C` does on any red landing (NEX-290).

use crossterm::event::KeyCode;
use gic_core::changes::Change;
use gic_core::ci::RedSince;
use gic_core::events::Since;
use gic_core::grammar::PrTarget;
use gic_core::landed::{Ci, Feed, Filter, LandedRow, Placement, PrLink, Release, RevertLink};
use gic_core::scope::People;
use gic_core::session::{Command, Update};
use gic_core::standing::Follow;
use gic_core::web::Page;
use jiff::Timestamp;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::columns::{self, Col, Grid, Repos, Sizes};
use super::facets;
use super::filter_line::{self, FilterLine};
use super::form;
use super::rows::{Gone, Kind, Places, Rows};
use super::status::{
    Fresh, Message, NOT_KNOWN, READ_FAILED, SYNC_FAILED, feeds_stale_after_ms, mains, partial_empty,
};
use super::text::{cell, clean, fit, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{age, ago, duration};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::{PrAt, Subject};
use crate::theme::{Icons, Theme};

mod health;

const ENTRIES: [Entry; 19] = [
    Entry {
        keys: &[
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 1,
        group: Group::Navigate,
        short: "move",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Enter)],
        hint: "enter",
        label: "open PR",
        priority: 1,
        group: Group::Navigate,
        short: "open PR",
    },
    Entry {
        keys: &[
            Key::plain(KeyCode::PageDown),
            Key::char(' '),
            Key::plain(KeyCode::PageUp),
        ],
        hint: "pgdn/pgup",
        label: "page",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "page",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "newest/oldest",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
    },
    Entry {
        keys: &[Key::char('r')],
        hint: "r",
        label: "sync",
        priority: 2,
        group: Group::View,
        short: "sync",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
        group: Group::Act,
        short: "browser",
    },
    // NEX-159: the list's `/`, with the feed's own fields.
    Entry {
        keys: &[Key::char('/')],
        hint: "/",
        label: "filter",
        priority: 2,
        group: Group::View,
        short: "filter",
    },
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "clear filter",
        priority: 0,
        group: Group::Navigate,
        short: "clear filter",
    },
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "filter by value",
        priority: 3,
        group: Group::View,
        short: "values",
    },
    Entry {
        keys: &[Key::char('m')],
        hint: "m",
        label: "older",
        priority: 2,
        group: Group::View,
        short: "older",
    },
    crate::keys::COPY,
    // NEX-262: as `n`/`N` go to the next thread or error elsewhere.
    Entry {
        keys: &[Key::char('n'), Key::char('N')],
        hint: "n/N",
        label: "next/previous red",
        priority: 2,
        group: Group::Navigate,
        short: "next red",
    },
    // NEX-262: the quick filters, as the PR list's sections.
    Entry {
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
            Key::char('3'),
            Key::char('4'),
            Key::char('5'),
            // NEX-313: the Unreleased tab, added last.
            Key::char('6'),
            // NEX-316: the Health tab.
            Key::char('7'),
        ],
        hint: "tab/1-7",
        label: "quick filter",
        priority: 3,
        group: Group::Navigate,
        short: "tabs",
    },
    // NEX-289: the landing's PR's diff and checks, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // The preview, as the list's (founder, 2026-11-05).
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-423: the issue the landing's `closes` tag names. NEX-441: in go
    // to (`.`) now; the key goes in the next release.
    Entry {
        keys: &[Key::char('i')],
        hint: "i",
        label: "the issue it closes (now .)",
        priority: crate::keys::HELP_ONLY,
        group: Group::GoTo,
        short: "issue",
    },
    crate::keys::ROW_XRAY,
];

const KEYS: &[Entry] = &ENTRIES;

/// `C` on a landing whose runs it opens (NEX-290). Each label fills the
/// cells of the one it replaces, spaces too: no key moves as the cursor
/// moves.
const C_RUNS: Entry = Entry {
    label: "runs  ",
    short: "runs  ",
    ..ENTRIES[CHECKS]
};

/// The keys on a landing with a PR that did not pass: Enter stays, `C`
/// opens its runs. The `push` runs sit on the merge commit, so the PR
/// head's checks do not hold them.
const RED_PR_KEYS: &[Entry] = &{
    let mut keys = ENTRIES;
    keys[CHECKS] = C_RUNS;
    keys
};

/// The keys on a commit with no PR number: Enter and `C` open its runs.
const NO_PR_KEYS: &[Entry] = &{
    let mut keys = ENTRIES;
    keys[OPEN] = Entry {
        label: "CI runs",
        short: "CI runs",
        ..ENTRIES[OPEN]
    };
    keys[CHECKS] = C_RUNS;
    keys
};

/// The keys on the Health tab (NEX-316): Enter lists the check's
/// landings.
const HEALTH_KEYS: &[Entry] = &{
    let mut keys = ENTRIES;
    keys[OPEN] = Entry {
        label: "its landings",
        short: "its landings",
        ..ENTRIES[OPEN]
    };
    keys
};

/// A landing's change, and when its tint started (NEX-255).
type Tint = (Change, std::cell::Cell<Option<i64>>);

/// At most this many changed landings get a tint (doc 39 §10).
const TINTS_AT_MOST: usize = 8;

/// The quick filters (founder, NEX-262): each is a `/` query, and the
/// user's own `/` filter applies on top. Tabs are only added, at the end
/// (NEX-313: Unreleased). Health (NEX-316) is no filter: its rows are
/// the checks of the window, not landings.
const TABS: [(&str, &str); 7] = [
    ("All", ""),
    ("Red", "ci:fail"),
    ("Reverts", "is:revert|reverted"),
    ("Direct", "is:direct"),
    ("Bots", "is:bot"),
    ("Unreleased", "is:unreleased"),
    ("Health", ""),
];

/// The Health tab's place (NEX-316).
const HEALTH: usize = 6;

/// Cells of the release column.
const RELEASE_W: usize = 16;
const RELEASE_MIN: usize = 11;

/// From this width on, rows show the author, the PR's size and how long
/// CI took (NEX-162). The other column grids follow it (NEX-288).
pub(crate) const WIDE: usize = 120;

/// Cells of the author column.
pub(crate) const AUTHOR_W: usize = 14;

/// The title keeps this many cells; extra columns give way first
/// (NEX-262). The other column grids follow it (NEX-288).
pub(crate) const TITLE_MIN: usize = 16;

/// From this terminal width a title stops at `TITLE_CAP`, and the
/// columns beside it take the cells it leaves (NEX-283, founder
/// 2026-11-03). The other column grids follow it.
pub(crate) const ROOMY: usize = 160;

/// The most cells a title takes from `ROOMY` on: a longer title row is
/// mostly blank, and the values after it are far from the eye.
pub(crate) const TITLE_CAP: usize = 72;

/// From `ROOMY` on, moves a title's cells over `TITLE_CAP` to `columns`,
/// in order, each up to its widest value. What no column needs is a
/// right margin: the row ends sooner, near the title. A column that is
/// not shown must have a widest value of 0.
pub(crate) fn share_title(cols: usize, title: &mut usize, columns: &mut [(&mut usize, usize)]) {
    share_over(cols, TITLE_CAP, title, columns);
}

/// `share_title` with another cap, for a column shorter than a title.
pub(crate) fn share_over(
    cols: usize,
    cap: usize,
    title: &mut usize,
    columns: &mut [(&mut usize, usize)],
) {
    if cols < ROOMY {
        return;
    }
    let mut spare = title.saturating_sub(cap);
    *title -= spare;
    for (cells, widest) in columns {
        let more = widest.saturating_sub(**cells).min(spare);
        **cells += more;
        spare -= more;
    }
}

/// A title in `w` cells, cut with the ellipsis at `TITLE_CAP` from
/// `ROOMY` on, for rows where a note of any width comes after the title:
/// blanks fill the rest, so the note ends in one place (NEX-283).
/// How many changes can have turned a check red: those after its last green
/// run, up to the first that failed. Not the changes that landed since:
/// `1 change since green` stood over three red landings.
fn after_green(n: u64, green: &str) -> String {
    let green: String = green.chars().take(7).collect();
    match n {
        1 => format!("the only change after green {green}"),
        n => format!("one of {n} changes after green {green}"),
    }
}

pub(crate) fn title_before_note(title: &str, cols: usize, w: usize, ell: &str) -> String {
    let shown = if cols >= ROOMY { w.min(TITLE_CAP) } else { w };
    format!("{}{}", fit(title, shown, ell), " ".repeat(w - shown))
}

/// The most cells a repo column takes before the title has cells to
/// spare. The other column grids follow it.
pub(crate) const REPO_W: usize = 28;

/// It gives its cells over this many to a short title.
pub(crate) const REPO_MIN: usize = 16;

/// The widest value of each column, measured when a feed arrives
/// (NEX-283, #643): never in `render`. The tabs and `/` show rows of the
/// same feed, so no column moves between them.
#[derive(Debug, Clone, Default)]
struct Widest {
    repos: Repos,
    pr: usize,
    author: usize,
    release: usize,
    sizes: Sizes,
}

impl Widest {
    fn of(feed: &Feed, me: Option<&str>) -> Self {
        let mut w = Self {
            repos: Repos::of(feed.rows.iter().map(|r| r.repo.as_str())),
            ..Self::default()
        };
        for r in &feed.rows {
            let (who, kind) = author_of(r);
            w.author = w.author.max(columns::author_width(who, kind, me));
            w.pr = w.pr.max(match r.pr {
                PrLink::Pr(n) => columns::number(n),
                PrLink::None => "no PR".len(),
                PrLink::Unknown => "? PR".len(),
            });
            w.release = w.release.max(match &r.release {
                // A prerelease's mark comes after its name.
                Release::Tag { name, prerelease } => {
                    columns::cells(name) + if *prerelease { "+pre".len() } else { 0 }
                }
                Release::NotYet => "unreleased".len(),
                Release::NoReleases => "no releases".len(),
                Release::Unknown => "? release".len(),
            });
            if let Some(s) = r.size {
                w.sizes.add(s);
            }
        }
        w
    }
}

/// Who wrote a landing, as the PR list's author cell says it (NEX-254,
/// NEX-262, NEX-311): a bot `(name)`, an author not known `(unknown)`.
fn author_of(r: &LandedRow) -> (Option<&str>, gic_proto::AuthorKind) {
    match &r.pr_facts {
        Some(f) => (f.author_login.as_deref(), f.author_kind),
        None => (r.author_login.as_deref(), gic_proto::AuthorKind::Unknown),
    }
}

/// Red workflows the footer explains at most (NEX-68).
const RED_SHOWN: usize = 3;

/// Repos whose unreleased commits the summary names at most (NEX-313).
const UNRELEASED_SHOWN: usize = 3;

const MOVE: usize = 0;
const OPEN: usize = 1;
const PAGE: usize = 2;
const ENDS: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const FILTER: usize = 6;
const CLEAR: usize = 7;
const FACETS: usize = 8;
const OLDER: usize = 9;
const NEXT_RED: usize = 11;
const TAB: usize = 12;
const DIFF: usize = 13;
const CHECKS: usize = 14;
const PREVIEW: usize = 15;
const SCROLL_PREVIEW: usize = 16;
const ISSUE: usize = 17;
const XRAY: usize = 18;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

/// From this width on, rows show the commit's short ID (NEX-262).
const OID_FROM: usize = 160;

/// The cursor's cell and a space before the first column (NEX-262).
const LEAD: usize = 2;

/// Cells of each column of a row; 0: not shown.
struct Columns {
    /// The star's cells before the title (NEX-438), once what is
    /// followed is known.
    star: bool,
    ci: usize,
    time: usize,
    repo: usize,
    pr: usize,
    author: usize,
    title: usize,
    release: usize,
    oid: usize,
    size: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Row {
    Day(Date),
    /// A release's place among the rows (NEX-313): the repo's index in
    /// the facts' releases, and the release's in its `placed`.
    Release(usize, usize),
    Commit(usize),
}

impl Row {
    fn kind(&self) -> Kind {
        match self {
            Self::Day(_) | Self::Release(..) => Kind::Head,
            Self::Commit(_) => Kind::Item,
        }
    }
}

/// Every row of the Health tab is an item.
fn check_row(_: usize) -> Kind {
    Kind::Item
}

pub struct LandedView {
    filter: Filter,
    /// The filter it opened with: `m` widens `filter`, never this, so
    /// `A` or `L` still finds the view (NEX-278).
    opened: Filter,
    feed: Option<Feed>,
    widest: Widest,
    /// Per repo, the rows read that wait for a release (NEX-313),
    /// counted when the feed arrives.
    listed: std::collections::HashMap<String, u64>,
    error: Option<String>,
    /// The first read on its way (NEX-255).
    wait: super::status::Wait,
    rows: Vec<Row>,
    /// The chosen landing, by repo and commit, and the scroll (NEX-441).
    list: Rows<(String, String)>,
    /// Where the user was in each tab but Health, which has its own.
    places: Places<usize, (String, String)>,
    /// The landing the user last moved to: a tab's first visit looks for
    /// it, also after a tab that did not list it.
    moved_to: Option<(String, String)>,
    /// What Enter did, for the header (NEX-157).
    note: Option<Message>,
    /// My world's sync runs now (NEX-157).
    reading: bool,
    /// The commit to put the cursor on when the feed first arrives.
    focus: Option<(String, String)>,
    /// It said that the rows do not have it.
    missed: bool,
    /// The user's time zone: days and clock times are local.
    tz: TimeZone,
    /// The `/` filter over the commits read (NEX-159), and how many pass.
    query: Option<FilterLine<LandedRow>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<gic_core::complete::Values>,
    /// The scope (NEX-321): the session reads the feed under it.
    scope: gic_core::scope::Active,
    /// The viewer's login, once the account is known (NEX-441).
    me: Option<String>,
    /// What is followed, by repo and number, for `is:followed` (NEX-438).
    /// `None`: not known whole.
    follows: Option<gic_core::followed::Refs>,
    /// The scope the feed on screen was read under.
    read_under: gic_core::scope::Active,
    passing: usize,
    /// A row shown has a known PR: `d` keeps its cell on the others
    /// (NEX-280). Set where the rows are built, never in a frame.
    any_pr: bool,
    /// A row shown opens something: its PR, or its runs. Enter and `C`
    /// keep their cells on the others (NEX-290).
    any_open: bool,
    /// A row shown closes an issue: `i` keeps its cell on the others
    /// (NEX-423).
    any_closes: bool,
    /// `i` on a landing that closes several issues (NEX-423).
    issue_picker: Option<super::issue::IssuePicker>,
    /// The quick filter on screen, its query per tab, and how many rows
    /// each would show with the `/` filter (NEX-262).
    tab: usize,
    tab_queries: Vec<gic_core::filter::Query<LandedRow>>,
    tab_counts: [usize; TABS.len()],
    /// Landings a sync changed (NEX-255): marked until selected, and
    /// their tints (why, and when the fade started).
    marks: std::collections::HashSet<(String, String)>,
    tints: std::collections::HashMap<(String, String), Tint>,
    /// The last read changed more rows than `TINTS_AT_MOST`.
    burst: bool,
    /// A branch turned red since the last read: the red line's tint.
    red_tint: Option<std::cell::Cell<Option<i64>>>,
    /// The time of the last frame: `ci:` filters on the CI shown then.
    now_ms: std::cell::Cell<i64>,
    /// The chosen landing's preview beside the rows, from 120x30
    /// (founder, 2026-11-05); `p` hides it for the account.
    preview: super::preview::Preview,
    pane: super::preview::Shared,
    /// The PRs the session was last asked to prefetch (NEX-381).
    prefetch: super::prefetch::Prefetch,
    /// The Health tab (NEX-316): the chosen check, by repo, name and
    /// whether Actions runs it, and the widest names.
    health: Rows<(String, String, bool)>,
    health_widest: health::Widest,
    /// The landings in the window whose CI is not settled, counted when
    /// the feed arrives, and whether only the rows read are counted.
    unsettled: (u64, bool),
    /// The looks this view opened with: refreshes keep its window and
    /// marks (NEX-380, as activity's NEX-60). `None` until the first
    /// answer, and again when the view comes back after the user left it.
    pinned: Option<Option<gic_core::events::Looks>>,
}

/// A landed commit's CI as a word (also in the path view, NEX-285). One
/// set of CI words in every view (founder, 2026-11-02); the `ci:` filter
/// keeps its values (`ci:pass`), which are grammar.
pub(crate) fn ci_word(ci: Ci) -> &'static str {
    match ci {
        Ci::Pass => "passing",
        Ci::Fail => "failing",
        Ci::Running => "running",
        Ci::Waiting => "waiting",
        Ci::Pending => "pending",
        Ci::Cancelled => "cancelled",
        Ci::NoRuns => "no runs",
        Ci::Unknown => "not known",
    }
}

/// A landed commit's CI, as a glyph and a word (also in the PR view).
pub(crate) fn ci_label(ci: Ci, t: &Theme) -> (String, Style) {
    let (icon, style) = match ci {
        Ci::Pass => (t.icons.ok, t.good),
        Ci::Fail => (t.icons.bad, t.alert),
        Ci::Running | Ci::Waiting | Ci::Pending => (t.icons.pending, t.pending),
        Ci::Cancelled | Ci::NoRuns => (t.icons.none, t.muted),
        Ci::Unknown => (t.icons.unknown, t.muted),
    };
    (format!("{icon} {}", ci_word(ci)), style)
}

/// The range a median covers when its runs list does not reach back to the
/// window's start (#663): `of 5 days `, in hours under two days. Else empty.
fn covered(took: &gic_core::landed::Took, feed: &gic_core::landed::Feed, now_ms: i64) -> String {
    const HOUR: i64 = 3_600_000;
    let Some(from) = took.from_ms.filter(|from| *from > feed.since_ms) else {
        return String::new();
    };
    let hours = u64::try_from((now_ms - from) / HOUR).unwrap_or(0);
    if hours == 0 {
        "of under 1 hour ".to_owned()
    } else if hours < 48 {
        let unit = if hours == 1 { "hour" } else { "hours" };
        format!("of {hours} {unit} ")
    } else {
        format!("of {} days ", hours / 24)
    }
}

/// A revert link in words (NEX-69): `reverts #14437`, `reverted by
/// 0cf1092`. Nothing when there is no link or it is not known: the view
/// never claims "not reverted".
pub(crate) fn revert_words(what: &str, link: &RevertLink) -> Option<String> {
    match link {
        RevertLink::Commit { oid, pr } => Some(commit_words(what, oid, *pr)),
        _ => None,
    }
}

/// `what #n`, or with the commit when it has no known PR.
pub(crate) fn commit_words(what: &str, oid: &str, pr: PrLink) -> String {
    match pr {
        PrLink::Pr(n) => format!("{what} #{n}"),
        PrLink::None | PrLink::Unknown => {
            format!("{what} {}", oid.chars().take(7).collect::<String>())
        }
    }
}

/// A landed commit's first release in at most `max` cells (NEX-65). A
/// pre-release keeps its mark when its name is cut.
pub(crate) fn release_label(r: &Release, max: usize, t: &Theme) -> (String, Style) {
    let style = match r {
        Release::Tag { .. } => t.good,
        Release::NotYet | Release::NoReleases | Release::Unknown => t.muted,
    };
    (release_text(r, max, &t.icons), style)
}

fn release_text(r: &Release, max: usize, icons: &Icons) -> String {
    match r {
        Release::Tag { name, prerelease } => {
            let mark = if *prerelease { icons.pre } else { "" };
            let room = max.saturating_sub(width(mark));
            let name = fit(name, room, icons.ellipsis);
            format!("{}{mark}", name.trim_end())
        }
        Release::NotYet => "unreleased".into(),
        Release::NoReleases => "no releases".into(),
        Release::Unknown => format!("{} release", icons.unknown),
    }
}

/// Where a landed change stands, in at most `max` cells (#662): its
/// release, or `reverted`, as the issue view says it. Reverted, and
/// whether that was undone is not known: `? reverted`. Else not known
/// reads as a release not known.
pub(crate) fn placement_label(p: &Placement, max: usize, t: &Theme) -> (String, Style) {
    let style = match p {
        Placement::Release(r) => return release_label(r, max, t),
        Placement::Reverted => t.notable,
        _ => t.muted,
    };
    (placement_text(p, max, &t.icons), style)
}

/// `placement_label`'s words.
pub(crate) fn placement_text(p: &Placement, max: usize, icons: &Icons) -> String {
    match p {
        Placement::Release(r) => release_text(r, max, icons),
        Placement::Reverted => "reverted".into(),
        Placement::RevertReverted
        | Placement::RevertUndoneNotKnown
        | Placement::RevertReleaseNotKnown => {
            format!("{} reverted", icons.unknown)
        }
        Placement::RevertNotKnown => release_text(&Release::Unknown, max, icons),
    }
}

/// Where a landed change stands and the commit that reverts it, as facts
/// in one line (#662; the PR view, x-ray): `release v1.0`; `in v1.0` and
/// `reverted by #12`; `reverted by #12`; `? reverted by #12` when whether
/// that was undone is not known.
pub(crate) fn placement_facts(
    p: &Placement,
    by: Option<String>,
    icons: &Icons,
    plain: impl FnOnce(&Placement) -> String,
) -> Vec<String> {
    match (p, by) {
        (Placement::Reverted, Some(by)) => vec![by],
        (
            Placement::RevertReverted
            | Placement::RevertUndoneNotKnown
            | Placement::RevertReleaseNotKnown,
            Some(by),
        ) => {
            vec![format!("{} {by}", icons.unknown)]
        }
        (Placement::Release(Release::Tag { .. }), Some(by)) => {
            vec![format!("in {}", placement_text(p, 40, icons)), by]
        }
        (_, by) => std::iter::once(plain(p)).chain(by).collect(),
    }
}

/// The pane's release fact: a word says what it means (founder report
/// 2026-11-06). "unreleased" and "no releases" read alike in the list.
fn release_fact(p: &Placement, max: usize, t: &Theme) -> (String, Style) {
    match p {
        Placement::Reverted | Placement::Release(Release::Tag { .. }) => placement_label(p, max, t),
        // Under the `Release` label: not "release" twice (NEX-340).
        Placement::Release(Release::NotYet) => ("not yet".into(), t.muted),
        Placement::Release(Release::NoReleases) => {
            ("none: the repo has no releases or tags".into(), t.muted)
        }
        Placement::Release(Release::Unknown) => {
            (format!("{} not known yet", t.icons.unknown), t.muted)
        }
        Placement::RevertReverted
        | Placement::RevertUndoneNotKnown
        | Placement::RevertReleaseNotKnown
        | Placement::RevertNotKnown => (
            format!(
                "{} not known ({})",
                t.icons.unknown,
                p.unknown().map_or("", |w| w.words())
            ),
            t.muted,
        ),
    }
}

/// A landed commit's placement in a sentence: `release v2.1`,
/// `unreleased`, `no releases`, `reverted`, `release ? not known`.
pub(crate) fn release_words(p: &Placement, t: &Theme) -> (String, Style) {
    match p {
        Placement::Release(Release::Tag { .. }) => {
            let (name, style) = placement_label(p, 40, t);
            (format!("release {name}"), style)
        }
        Placement::Reverted | Placement::Release(Release::NotYet | Release::NoReleases) => {
            placement_label(p, 40, t)
        }
        Placement::RevertReverted
        | Placement::RevertUndoneNotKnown
        | Placement::RevertReleaseNotKnown
        | Placement::RevertNotKnown
        | Placement::Release(Release::Unknown) => {
            (format!("release {} not known", t.icons.unknown), t.muted)
        }
    }
}

/// How long a change waited for its release (NEX-313), cut, never
/// rounded up: `40m`, `5h 3m`, `2d 3h`.
fn wait(ms: i64) -> String {
    const DAY_MS: i64 = 86_400_000;
    if ms < DAY_MS {
        return duration(ms);
    }
    format!("{}d {}h", ms / DAY_MS, (ms % DAY_MS) / 3_600_000)
}

/// Enter and `C` on this commit open its runs (NEX-290): no PR number is
/// stored, and runs need only the commit's SHA. A force push that names
/// a PR keeps opening that PR, as it did.
fn opens_runs(r: &LandedRow) -> bool {
    !matches!(r.pr, PrLink::Pr(_)) && !r.oid.is_empty()
}

/// `C` on this commit opens its runs: the runs of a landing that did not
/// pass are on the commit itself (or its push's tip), whatever its PR
/// link (NEX-335; NEX-290 for red ones). Elsewhere `C` is the PR's
/// checks (NEX-289).
fn c_opens_runs(r: &LandedRow, now_ms: i64) -> bool {
    opens_runs(r) || (r.ci_at(now_ms) != Ci::Pass && !r.oid.is_empty())
}

/// The runs of this landed commit: for one inside a push its tip's
/// (NEX-335).
pub(super) fn runs_of(r: &LandedRow, tz: TimeZone) -> super::runs::RunsView {
    let (oid, title) = match &r.ci_on {
        Some(tip) => (
            tip.clone(),
            format!("the push's tip, with {}", short_oid(&r.oid)),
        ),
        None => (r.oid.clone(), r.headline.clone()),
    };
    super::runs::RunsView::new(r.repo.clone(), oid, title, tz)
}

/// What the CI shown on this commit ran on, in words, when not on the
/// commit itself (NEX-335): GitHub runs push workflows only on a push's
/// newest commit.
fn ci_on_words(r: &LandedRow) -> Option<String> {
    r.ci_on
        .as_deref()
        .map(|tip| format!("CI ran on the push's tip {}", short_oid(tip)))
}

/// The workflows a cancelled landing names (NEX-335): why it did not
/// pass.
fn cancelled_words(r: &LandedRow) -> Option<String> {
    let names: Vec<String> = r.cancelled.iter().map(|n| clean(n)).collect();
    match names.len() {
        0 => None,
        1 => Some(format!("workflow {}", names[0])),
        _ => Some(format!("workflows {}", names.join(", "))),
    }
}

/// Checks beyond the push and merge-queue workflows that failed
/// (NEX-333): other CI apps and commit statuses, by name. Host text.
pub(super) fn checks_words(checks: &[gic_core::landed::FailedCheck]) -> Option<String> {
    (!checks.is_empty()).then(|| {
        checks
            .iter()
            .map(|c| format!("{}: {} failed", clean(&c.name), c.failed))
            .collect::<Vec<_>>()
            .join(", ")
    })
}

/// A failed check is counted, and its name is not read yet (rule 120).
pub(super) const NAMES_NOT_READ: &str = "failed check not read yet";

/// Its failed checks by name, or that they are not read.
fn row_checks_words(row: &LandedRow) -> Option<String> {
    checks_words(&row.failed_checks)
        .or_else(|| row.names_not_read().then(|| NAMES_NOT_READ.to_owned()))
}

fn short_oid(oid: &str) -> String {
    oid.chars().take(7).collect()
}

/// Enter and `C` open something on this commit: its PR, or its runs.
fn opens(r: &LandedRow) -> bool {
    matches!(r.pr, PrLink::Pr(_)) || opens_runs(r)
}

fn local(ms: i64, tz: &TimeZone) -> Option<jiff::ZonedDateTime> {
    Timestamp::from_millisecond(ms)
        .ok()
        .map(|t| t.to_zoned_datetime(tz.clone()))
}

impl LandedView {
    /// The scope whose people terms the feed follows (NEX-320): none for
    /// a repo asked outside it.
    fn people_scope(&self) -> Option<&gic_core::scope::Scope> {
        let repo = self.filter.repo.as_deref();
        self.scope
            .scope()
            .filter(|s| repo.is_none_or(|r| s.holds(r)))
    }

    pub fn new(filter: Filter, tz: TimeZone) -> Self {
        Self {
            opened: filter.clone(),
            filter,
            feed: None,
            widest: Widest::default(),
            listed: Default::default(),
            error: None,
            wait: super::status::Wait::default(),
            rows: Vec::new(),
            list: Rows::default(),
            places: Places::default(),
            moved_to: None,
            note: None,
            reading: false,
            focus: None,
            missed: false,
            tz,
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            scope: gic_core::scope::Active::Off,
            me: None,
            follows: None,
            read_under: gic_core::scope::Active::Off,
            passing: 0,
            any_pr: false,
            any_closes: false,
            issue_picker: None,
            any_open: false,
            tab: 0,
            tab_queries: TABS
                .iter()
                .map(|(_, q)| gic_core::filter::Query::parse(q).expect("a tab's query parses"))
                .collect(),
            tab_counts: [0; TABS.len()],
            marks: Default::default(),
            tints: Default::default(),
            burst: false,
            red_tint: None,
            now_ms: std::cell::Cell::new(0),
            preview: super::preview::Preview::default(),
            pane: super::preview::Shared::default(),
            prefetch: super::prefetch::Prefetch::default(),
            health: Rows::default(),
            health_widest: health::Widest::default(),
            unsettled: (0, false),
            pinned: None,
        }
    }

    /// Read again with the same window and marks. Reading is not looking:
    /// the look moves when the user leaves (`on_leave`, NEX-380).
    fn refresh(&self) -> Command {
        Command::Landed {
            filter: self.filter.clone(),
            pinned: self.pinned.clone(),
        }
    }

    /// The Health tab is on screen (NEX-316).
    fn on_health(&self) -> bool {
        self.tab == HEALTH
    }

    /// The window's checks (NEX-316), red now first.
    fn checks(&self) -> &[gic_core::landed::health::Check] {
        self.feed
            .as_ref()
            .and_then(|f| f.facts.as_ref())
            .map_or(&[], |w| w.health.checks.as_slice())
    }

    /// The check the cursor is on, on the Health tab.
    fn chosen_check(&self) -> Option<&gic_core::landed::health::Check> {
        self.on_health()
            .then(|| self.checks().get(self.health.at()))
            .flatten()
    }

    /// The Health tab's cursor on check `at`.
    fn go_check(&mut self, at: Option<usize>) {
        let key = at
            .and_then(|i| self.checks().get(i))
            .map(|c| (c.repo.clone(), c.name.clone(), c.actions));
        self.health.put(at, key);
    }

    /// Enter on a check (NEX-316): its landings, on the All tab, through
    /// the `/` filter, so Esc and the tabs work as ever.
    fn check_landings(&mut self) -> Action {
        let Some(c) = self.chosen_check() else {
            return Action::Consumed;
        };
        let Some(text) = health::landings_filter(c, self.one_repo()) else {
            self.note = Some(Message::info("this check's name cannot go in a filter"));
            return Action::Consumed;
        };
        let name = clean(&c.name);
        let mut q = FilterLine::new();
        q.set_text(&text);
        q.stop_editing();
        self.query = Some(q);
        self.tab = 0;
        self.build(Gone::First);
        self.note = Some(Message::info(format!(
            "the landings of {name} · esc clears the filter"
        )));
        Action::Consumed
    }

    /// The preview is on screen: switched on, with room for it.
    fn preview_on(&self) -> bool {
        self.pane.on()
    }

    fn facet_data(&self) -> gic_core::filter::Facets {
        let facets = gic_core::filter::Facets::for_rows(
            self.rows.iter().filter_map(|row| match row {
                Row::Commit(i) => self.feed.as_ref()?.rows.get(*i),
                _ => None,
            }),
            self.now_ms.get(),
        );
        if self.one_repo() {
            facets.without(&["repo", "org"])
        } else {
            facets
        }
    }

    /// The feed reads one repo by name (NEX-340): the summary names it,
    /// so rows leave it out, and `f` offers no `repo:` or `org:`.
    fn one_repo(&self) -> bool {
        self.feed.as_ref().is_some_and(|f| f.filter.repo.is_some())
    }

    /// A step of the `/` filter (NEX-159).
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.build(Gone::First),
            filter_line::Step::Cleared => {
                self.query = None;
                self.build(Gone::Place);
            }
            filter_line::Step::Move(code) => self.move_by(code),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// The view at one commit (a search hit, NEX-32): its repo only, far
    /// enough back to hold it, with the cursor on it once it arrives.
    pub fn at(repo: &str, oid: &str, landed_at_ms: i64, now_ms: i64, tz: TimeZone) -> Self {
        // Whole days, one more than it takes (the header reads "last 4
        // days"), at most as far as gic keeps; all of it before the first
        // frame gave the time.
        const DAY_MS: u64 = 24 * 3_600_000;
        let back = u64::try_from(now_ms.saturating_sub(landed_at_ms)).unwrap_or(0);
        let since = if now_ms == 0 {
            gic_core::landed::REACH
        } else {
            std::time::Duration::from_millis((back.div_ceil(DAY_MS) + 1) * DAY_MS)
                .min(gic_core::landed::REACH)
        };
        let mut view = Self::new(
            Filter {
                limit: gic_core::landed::FEED_LIMIT,
                repo: Some(repo.to_owned()),
                since: Since::Ago(since),
            },
            tz,
        );
        view.focus = Some((repo.to_owned(), oid.to_owned()));
        view
    }

    /// `n` and `N` (NEX-262): the next or previous landing whose CI
    /// failed, among the rows shown.
    fn next_red(&mut self, back: bool) {
        self.focus = None;
        let now = self.now_ms.get();
        let Some(feed) = &self.feed else {
            return;
        };
        let red = |i: &usize| match self.rows.get(*i) {
            Some(Row::Commit(c)) => feed.rows[*c].ci_at(now) == Ci::Fail,
            _ => false,
        };
        let found = if back {
            (0..self.list.at()).rev().find(red)
        } else {
            (self.list.at() + 1..self.rows.len()).find(red)
        };
        match found {
            Some(at) => {
                self.go(Some(at));
                self.moved_to = self.list.key().cloned();
            }
            None => {
                self.note = Some(Message::info(if back {
                    "no failed CI above"
                } else {
                    "no failed CI below in the rows shown"
                }));
            }
        }
    }

    /// What a new read of the same window changed (NEX-255): new
    /// landings and CI that failed since get marks and tints; a branch
    /// that turned red tints the red line. Nothing on a first read or a
    /// wider one (`m`).
    fn note_changes(&mut self, feed: &Feed) {
        let Some(old) = self.feed.as_ref().filter(|o| o.filter == feed.filter) else {
            return;
        };
        let changed = gic_core::changes::landed(&old.rows, &feed.rows, self.now_ms.get());
        let listed: std::collections::HashSet<(&str, &str)> = feed
            .rows
            .iter()
            .map(|r| (r.repo.as_str(), r.oid.as_str()))
            .collect();
        self.marks
            .retain(|(repo, oid)| listed.contains(&(repo.as_str(), oid.as_str())));
        self.tints
            .retain(|(repo, oid), _| listed.contains(&(repo.as_str(), oid.as_str())));
        let tinted = changed.len() <= TINTS_AT_MOST;
        self.burst = !tinted || (self.burst && !self.marks.is_empty());
        for (key, change) in changed {
            if tinted {
                self.tints
                    .insert(key.clone(), (change, std::cell::Cell::new(None)));
            }
            self.marks.insert(key);
        }
        let red = |f: &Feed| -> std::collections::HashSet<String> {
            f.facts
                .iter()
                .flat_map(|w| w.main.red.iter().map(|b| b.tip.repo.clone()))
                .collect()
        };
        if old.facts.is_some() && !red(feed).is_subset(&red(old)) {
            self.red_tint = Some(std::cell::Cell::new(None));
        }
    }

    /// `line` with its landing's change tint now (NEX-255).
    fn tinted(
        &self,
        line: Line<'static>,
        r: &LandedRow,
        under: Option<ratatui::style::Color>,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let Some((change, since)) = self.tints.get(&(r.repo.clone(), r.oid.clone())) else {
            return line;
        };
        match Self::tint_now(*change, since, under, ctx) {
            Some(colour) => {
                let style = line.style.bg(colour);
                line.style(style)
            }
            None => line,
        }
    }

    /// A tint started at the first frame that draws it (NEX-255).
    fn tint_now(
        change: Change,
        since: &std::cell::Cell<Option<i64>>,
        under: Option<ratatui::style::Color>,
        ctx: &Ctx<'_>,
    ) -> Option<ratatui::style::Color> {
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        crate::fx::tint(change, start, ctx.now_ms, under, ctx.theme).colour
    }

    /// The commit the cursor is on; none on the Health tab.
    fn chosen(&self) -> Option<&LandedRow> {
        self.commit_at(self.list.at())
    }

    /// The commit at row `at`; none on the Health tab.
    fn commit_at(&self, at: usize) -> Option<&LandedRow> {
        if self.on_health() {
            return None;
        }
        self.landing_at(at)
    }

    /// The landing at row `at`, also while Health is on screen.
    fn landing_at(&self, at: usize) -> Option<&LandedRow> {
        match self.rows.get(at)? {
            Row::Commit(i) => self.feed.as_ref()?.rows.get(*i),
            Row::Day(_) | Row::Release(..) => None,
        }
    }

    /// Another tab: where the user left it. On its first visit the landing
    /// the user last moved to, else the first one it lists.
    fn switch(&mut self, tab: usize) {
        if tab == self.tab {
            return;
        }
        let under = self.under();
        if !self.on_health() {
            self.places.leave(self.tab, self.list.park(), under.clone());
        }
        self.tab = tab;
        let gone = match self.places.back(&tab, &under) {
            Some((place, gone)) => {
                self.list.restore(place);
                gone
            }
            None => {
                if let Some(key) = self.moved_to.clone() {
                    self.list.put(Some(self.list.at()), Some(key));
                }
                Gone::First
            }
        };
        self.build(gone);
    }

    /// What narrows the rows of every tab: a tab's place holds under it.
    fn under(&self) -> String {
        let filter = self.query.as_ref().map(FilterLine::text);
        super::rows::under(filter, &self.scope)
    }

    /// `j`, `k`, the ends and the pages.
    fn move_by(&mut self, code: KeyCode) {
        self.focus = None;
        let at = self
            .list
            .moved(code, self.rows.len(), |i| self.rows[i].kind());
        self.go(at);
        self.moved_to = self.list.key().cloned();
    }

    /// The cursor on row `at`. The chosen landing is seen (NEX-255): its
    /// mark goes, unless Health hides it.
    fn go(&mut self, at: Option<usize>) {
        let key = at
            .and_then(|i| self.landing_at(i))
            .map(|r| (r.repo.clone(), r.oid.clone()));
        if let Some(key) = key.as_ref().filter(|_| !self.on_health()) {
            self.marks.remove(key);
            if self.marks.is_empty() {
                self.burst = false;
            }
        }
        self.list.put(at, key);
    }

    /// Day headers between the commits. The cursor keeps its commit while
    /// it shows, else `gone` says.
    fn build(&mut self, gone: Gone) {
        // The user narrows the rows: no longer the commit it opened at.
        if gone == Gone::First {
            self.focus = None;
        }
        let Some(feed) = &self.feed else {
            return;
        };
        let filter = self.query.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut rows = Vec::new();
        let mut day = None;
        let mut passing = 0;
        let (mut any_pr, mut any_open, mut any_closes) = (false, false, false);
        let mut counts = [0; TABS.len()];
        let mut heads = gic_core::landed::Heads::new(feed);
        for (i, r) in feed
            .rows
            .iter()
            .enumerate()
            .filter(|(_, r)| filter.is_none_or(|f| f.matches(r, now)))
        {
            // Each tab's count with the `/` filter (NEX-262).
            for (k, q) in self.tab_queries.iter().enumerate() {
                if k != HEALTH && q.matches(r, now) {
                    counts[k] += 1;
                }
            }
            if !self.tab_queries[self.tab].matches(r, now) {
                continue;
            }
            passing += 1;
            any_pr |= matches!(r.pr, PrLink::Pr(_));
            any_open |= opens(r);
            any_closes |= !r.closes.is_empty();
            if let Some(d) = local(r.landed_at_ms, &self.tz).map(|z| z.date())
                && Some(d) != day
            {
                rows.push(Row::Day(d));
                day = Some(d);
            }
            heads.before(r, |at, i| rows.push(Row::Release(at, i)));
            rows.push(Row::Commit(i));
        }
        // NEX-316: Health counts the window's checks; `/` does not apply.
        counts[HEALTH] = feed.facts.as_ref().map_or(0, |w| w.health.checks.len());
        self.passing = passing;
        self.any_pr = any_pr;
        self.any_open = any_open;
        self.any_closes = any_closes;
        self.tab_counts = counts;
        self.rows = rows;
        let find = |(repo, oid): &(String, String)| {
            self.rows.iter().position(|row| match row {
                Row::Commit(i) => feed.rows[*i].oid == *oid && feed.rows[*i].repo == *repo,
                Row::Day(_) | Row::Release(..) => false,
            })
        };
        // The commit the view opened at. Until a read has it or the user
        // moves, the cursor is on no row: never on another commit.
        if let Some(focus) = &self.focus {
            let Some(at) = find(focus) else {
                if !std::mem::replace(&mut self.missed, true) {
                    let oid = clean(focus.1.get(..7).unwrap_or(&focus.1));
                    self.note = Some(Message::info(format!("{oid} is not in the rows read")));
                }
                self.list.put(None, None);
                return;
            };
            self.focus = None;
            return self.go(Some(at));
        }
        let at = self
            .list
            .placed(gone, self.rows.len(), |i| self.rows[i].kind(), find);
        self.go(at);
    }

    /// The summary line, the red branches now, and the notes that say how
    /// far to trust it, most important first.
    /// `rows`: the header's room (`feed::header_lines` keeps a third of
    /// the view).
    fn header(&self, ctx: &Ctx<'_>, cols: usize, rows: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(f) = &self.feed else {
            let line = match &self.error {
                Some(e) => super::form::failed(e, t),
                None => super::form::waiting(&self.wait, "what landed", ctx),
            };
            return vec![line];
        };
        let s = window_secs(f);
        let window = match (s % 86_400, s % 3_600) {
            // The look says the window `--since last` reads (NEX-380, as
            // activity's NEX-340).
            _ if by_mapping(f) => match f.looked_at_ms.filter(|_| f.held) {
                Some(at) => format!("{} · ", super::held_window(at, ctx.now_ms)),
                None => String::new(),
            },
            (0, _) if s == 86_400 => "last 24 hours · ".to_owned(),
            (0, _) => format!("last {} days · ", s / 86_400),
            (_, 0) => format!("last {} hours · ", s / 3_600),
            _ => format!("last {} minutes · ", s / 60),
        };
        // The scope, then what went wrong, then how long CI took (the
        // landed mockup, founder 2026-10-31). The view's title is the one
        // bold text (design.md).
        let count =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut spans = vec![Span::styled(" Landed", t.title)];
        // First, so a narrow terminal cuts the counts, not this (as in
        // activity, NEX-380).
        if let Some(at_ms) = f.looked_at_ms {
            let when = ago(ctx.now_ms, at_ms);
            spans.push(Span::styled(" · ", t.faint));
            // No `✦`: these rows have the word `new`, and `✦` is on the rows
            // that a read changed.
            let (words, new) = super::look_words(f.new_count, f.held, &when, None);
            spans.push(Span::styled(words, if new { t.new } else { t.muted }));
        }
        spans.extend([
            Span::styled(" · ", t.faint),
            // What the feed covers (NEX-158): my world, or one repo.
            Span::raw(format!(
                "{window}{} in {}",
                count(f.total, "commit", "commits"),
                super::activity::scope(self.filter.repo.as_deref(), f.repos + f.unsynced)
                    .trim_start_matches("repo "),
            )),
        ]);
        if let Some(hidden) = super::outside_scope(&self.scope, &hidden(f)) {
            spans.push(Span::styled(format!(" · {hidden}"), t.muted));
        }
        // Over the whole window, not the rows loaded (NEX-266, NEX-262).
        let red = f.failed;
        if red > 0 {
            spans.push(Span::styled(" · ", t.faint));
            spans.push(Span::styled(
                format!("{} {red} failed CI", t.icons.bad),
                t.alert,
            ));
        }
        let facts = f.facts.as_ref();
        if let Some(n) = facts.map(|w| w.reverted).filter(|n| *n > 0) {
            spans.push(Span::styled(" · ", t.faint));
            spans.push(Span::styled(format!("{n} reverted"), t.notable));
        }
        // NEX-255: a read changed too many landings to tint them.
        if self.burst && !self.marks.is_empty() {
            spans.push(Span::styled(" · ", t.faint));
            spans.push(Span::styled(
                format!("{} {} new", t.icons.mark, self.marks.len()),
                t.new,
            ));
        }
        // How long Actions took, from enough commits only (founder,
        // NEX-262), of one repo (#663).
        if let Some((took, median)) = f.took().and_then(|k| Some((k, k.median_ms?))) {
            spans.push(Span::styled(" · ", t.faint));
            spans.push(Span::styled(
                format!("Actions median {}", covered(took, f, ctx.now_ms)),
                t.muted,
            ));
            spans.push(Span::raw(duration(median)));
            if let Some(p90) = took.p90_ms {
                spans.push(Span::styled(" · p90 ", t.muted));
                spans.push(Span::raw(duration(p90)));
            }
            spans.push(Span::styled(
                format!(" ({})", count(took.n, "commit", "commits")),
                t.faint,
            ));
        }
        let plural = count;
        // How fresh is in the app's header (NEX-157); what failed is here.
        let mut notes: Vec<Span<'static>> = Vec::new();
        if let Some(e) = &self.error {
            notes.push(Span::styled(
                format!("{} {}", t.icons.bad, clean(e)),
                t.alert,
            ));
        }
        if f.filter != self.filter && self.error.is_none() {
            notes.push(Span::styled("reading older data", t.muted));
        }
        // The last look was in another cache, so nothing can be marked
        // new (NEX-380, as activity's NEX-66).
        if f.look_lost {
            notes.push(Span::styled(
                "the cache was rebuilt since you last looked: nothing is marked new",
                t.warn,
            ));
        }
        // The last sync stopped or left repos out (NEX-52): first, as it
        // makes the rest less complete.
        if let Some(p) = &f.problem {
            notes.push(Span::styled(
                format!("{} {}", t.icons.bad, clean(p)),
                t.alert,
            ));
        }
        if f.failing > 0 {
            notes.push(Span::styled(
                format!(
                    "{} {} failed to sync",
                    t.icons.bad,
                    count(f.failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        if f.releases_failing > 0 {
            notes.push(Span::styled(
                format!(
                    "{} releases of {} failed to sync",
                    t.icons.bad,
                    count(f.releases_failing, "repo", "repos")
                ),
                t.alert,
            ));
        }
        // No repo covered: nothing is read (NEX-337), the body says why.
        if f.repos + f.unsynced > 0 && f.complete_since_ms.is_none_or(|from| from > f.since_ms) {
            notes.push(Span::styled(
                match f.complete_since_ms {
                    // Older events are still being read (NEX-162).
                    _ if f.history.reading && f.history.repos > 0 => {
                        super::activity::reading(&f.history, ctx.now_ms)
                    }
                    Some(from) => format!("complete only from {}", ago(ctx.now_ms, from)),
                    None => "history not complete yet".into(),
                },
                t.warn,
            ));
        }
        if f.pending > 0 {
            notes.push(Span::styled(
                format!("{} not read yet", plural(f.pending, "landing", "landings")),
                t.warn,
            ));
        }
        if f.unreached > 0 {
            notes.push(Span::styled(
                format!(
                    "{} too deep in the history",
                    plural(f.unreached, "landing", "landings")
                ),
                t.warn,
            ));
        }
        if f.gone > 0 {
            notes.push(Span::styled(
                format!(
                    "{} since removed by a force push",
                    plural(f.gone, "landing", "landings")
                ),
                t.muted,
            ));
        }
        if (f.rows.len() as u64) < f.total {
            notes.push(Span::styled(
                format!(
                    "showing the newest {} · {}",
                    f.rows.len(),
                    if self.filter.older(f.total).is_some() {
                        "m reads older data"
                    } else {
                        "narrow with :landed --repo or --since"
                    }
                ),
                t.warn,
            ));
        }
        // A landing has no stored labels: a label term hides nothing
        // (NEX-320, part 4). Last, so it never pushes out what went wrong;
        // Health says it under its rows.
        notes.extend(
            super::not_here(self.people_scope(), People::LANDED)
                .filter(|_| !self.on_health())
                .map(|text| Span::styled(text, t.muted)),
        );
        let notes = (!notes.is_empty()).then(|| {
            let mut line = vec![Span::raw(" ")];
            for (i, n) in notes.into_iter().enumerate() {
                if i > 0 {
                    line.push(Span::styled(" · ", t.muted));
                }
                line.push(n);
            }
            Line::from(line)
        });
        let mut lines: Vec<Line<'static>> = std::iter::once(Line::from(spans))
            .chain(self.red_line(f, ctx))
            .chain(self.unreleased_line(f, ctx, cols))
            .chain(notes)
            .collect();
        // The notes say how far to trust the data: they rank above the
        // bar (review of #318). Without room the marks go first, then the
        // bar; the summary keeps its `✗ failed` count.
        let used: usize = lines.iter().map(|l| wrap_indented(l, cols).len()).sum();
        // A shorter view keeps its rows for the landings (NEX-451).
        let mut bar = match rows >= HOURS_ROWS {
            true => hour_lines(f, ctx, cols),
            false => Vec::new(),
        };
        while !bar.is_empty() && used + bar.len() > rows {
            bar.pop();
        }
        lines.splice(1..1, bar);
        lines
    }

    /// A default branch red now, by the `:ci` board's rule (NEX-262):
    /// the one red the longest, since when, what fails, and how many
    /// more are red. Nothing while every branch is green: healthy state
    /// stays quiet.
    fn red_line(&self, f: &Feed, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let t = ctx.theme;
        let main = &f.facts.as_ref()?.main;
        let b = main.red.first()?;
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let since = match &b.red_since {
            RedSince::Commit {
                at_ms: Some(at), ..
            } => format!(" for {}", age(ctx.now_ms, *at)),
            RedSince::Commit { oid, at_ms: None } => format!(" since {}", short(oid)),
            RedSince::NoGreenSince(Some(at)) => match local(*at, &self.tz) {
                Some(z) => format!(", no green run stored since {}", z.strftime("%-d %b")),
                None => ", no green run stored".into(),
            },
            RedSince::NoGreenSince(None) => ", no green run stored".into(),
            RedSince::Unknown => String::new(),
        };
        let mut spans = vec![Span::styled(
            format!(" {} main red in {}{since}", t.icons.bad, clean(&b.tip.repo)),
            t.alert,
        )];
        // What broke it (the landed mockup): the workflow red the
        // longest, where it first failed, and what changed since it was
        // green; then the other failing workflows.
        // Where the first red commit is a change I follow, it says so
        // (NEX-438): that I follow it, never that it broke main.
        let ref_of = |oid: &str, pr: Option<&PrLink>| match pr {
            Some(PrLink::Pr(n)) => {
                let follow = ctx.follows.and_then(|f| f.by_ref(&b.tip.repo, *n));
                match follow.map(|f| f.follow) {
                    Some(Follow::Auto) => format!("#{n} (yours)"),
                    Some(_) => format!("#{n} (you follow it)"),
                    None => format!("#{n}"),
                }
            }
            _ => short(oid),
        };
        // The workflow behind "for 2h": the one whose first red commit
        // is the one `ci::branch` chose. None when no green run is stored.
        let first = match &b.red_since {
            RedSince::Commit { oid, .. } => b.tip.red.iter().find(|w| {
                w.last_green.is_some() && w.red_since.as_deref().unwrap_or(&b.tip.oid) == oid
            }),
            _ => None,
        };
        if let Some(w) = first {
            let at = match &w.red_since {
                None => ref_of(&b.tip.oid, Some(&b.tip.pr)),
                Some(oid) => {
                    let pr = w.changes.iter().find(|c| c.oid == *oid).map(|c| &c.pr);
                    let pr = pr.or_else(|| {
                        f.rows
                            .iter()
                            .find(|r| r.repo == b.tip.repo && r.oid == *oid)
                            .map(|r| &r.pr)
                    });
                    ref_of(oid, pr)
                }
            };
            spans.push(Span::styled(
                format!(" · {} first failed at {at}", clean(&w.name)),
                t.muted,
            ));
            if let Some(green) = &w.last_green {
                spans.push(Span::styled(
                    format!(" · {}", after_green(w.changes_total, green)),
                    t.muted,
                ));
            }
        }
        // NEX-356: a check can be the one red the longest too.
        let checks: Vec<gic_core::landed::FailedCheck> = b
            .tip
            .failed_checks
            .iter()
            .filter(|c| first.is_none_or(|w| w.name != c.name))
            .cloned()
            .collect();
        let others: Vec<String> = b
            .tip
            .failed
            .iter()
            .filter(|n| first.is_none_or(|w| w.name != **n))
            .map(|n| clean(n))
            .chain(checks_words(&checks))
            .chain(b.tip.names_not_read().then(|| NAMES_NOT_READ.to_owned()))
            .collect();
        if !others.is_empty() {
            let also = if first.is_some() { "also " } else { "" };
            spans.push(Span::styled(
                format!(" · {also}{}", others.join(", ")),
                t.muted,
            ));
        }
        if b.newer > 0 {
            spans.push(Span::styled(
                if b.newer == 1 {
                    " · 1 newer landing not settled".to_owned()
                } else {
                    format!(" · {} newer landings not settled", b.newer)
                },
                t.muted,
            ));
        }
        if main.red.len() > 1 {
            spans.push(Span::styled(
                format!(" · {} more red", main.red.len() - 1),
                t.alert,
            ));
        }
        let line = Line::from(spans);
        // A branch that just turned red (NEX-255).
        Some(
            match self
                .red_tint
                .as_ref()
                .and_then(|since| Self::tint_now(Change::Escalation, since, None, ctx))
            {
                Some(colour) => line.style(ratatui::style::Style::new().bg(colour)),
                None => line,
            },
        )
    }

    /// A release's head between the rows (NEX-313): a faint rule with its
    /// name and, for a GitHub Release, when it was published; a tag's
    /// commit time is no release time. The repo's name when the rows
    /// span repos.
    fn release_head(
        &self,
        feed: &Feed,
        repo: usize,
        tag: usize,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Line<'static> {
        let t = ctx.theme;
        let Some(r) = feed.facts.as_ref().and_then(|w| w.releases.get(repo)) else {
            return Line::raw("");
        };
        let Some(s) = r.placed.get(tag) else {
            return Line::raw("");
        };
        let mut text = String::new();
        if self.filter.repo.is_none() && feed.repos > 1 {
            text.push_str(&format!("{} ", clean(&r.repo)));
        }
        text.push_str(&clean(&s.tag.name));
        if s.tag.prerelease {
            text.push_str(" (pre)");
        }
        if r.source == Some(gic_core::landed::TagSource::Releases) {
            text.push_str(&format!(
                " · released {}",
                super::feed::when(s.tag.at_ms, ctx.now_ms, &self.tz)
            ));
        }
        // NEX-426: the issues the release fixed, or that they are not
        // known; a whole list with none says nothing.
        if let Some(words) = r
            .fixed
            .get(tag)
            .and_then(|f| f.as_ref())
            .and_then(|f| fixes_words(f, &r.repo, t.icons.unknown))
        {
            text.push_str(&format!(" · {words}"));
        }
        let rule = t.icons.rule.repeat(2);
        let room = cols.saturating_sub(LEAD + 2 * (width(&rule) + 1));
        Line::from(vec![
            Span::raw(" ".repeat(LEAD)),
            Span::styled(format!("{rule} "), t.rule),
            Span::styled(
                fit(&text, room, t.icons.ellipsis).trim_end().to_owned(),
                t.faint,
            ),
            Span::styled(format!(" {rule}"), t.rule),
        ])
    }

    /// What waits to ship (NEX-313), under the summary: with one repo in
    /// scope its count, the release it is since and the oldest wait, or
    /// why that is not known; with more, the repos that wait, the oldest
    /// wait first, and how many are not known. A repo with no release
    /// says nothing, as a repo where nothing landed in reach.
    fn unreleased_line(&self, f: &Feed, ctx: &Ctx<'_>, cols: usize) -> Option<Line<'static>> {
        use gic_core::landed::{NotKnown, Unreleased};
        use gic_core::release_rhythm::{Fit, Rhythm};
        let t = ctx.theme;
        let releases = &f.facts.as_ref()?.releases;
        // One repo in scope: a filter, or a world of one. A world where
        // only one repo synced yet still names it (review of #472).
        let one = self.filter.repo.is_some() || f.repos + f.unsynced == 1;
        let sep = if one { " · " } else { ", " };
        // A read cut at its limit left older rows out: the rows read that
        // wait are a floor, and a floor of 0 says nothing.
        let cut = (f.rows.len() as u64) < f.total;
        let since = |repo: &str, w: &gic_core::landed::Waiting, read_failed: bool| {
            let mut spans = vec![
                Span::raw(w.commits.to_string()),
                Span::styled(
                    if w.commits == 1 {
                        " commit since "
                    } else {
                        " commits since "
                    },
                    t.muted,
                ),
                Span::raw(clean(&w.tag)),
            ];
            let mut about = Vec::new();
            if w.prerelease {
                about.push("pre".to_owned());
            }
            if let Some(at) = w.released_at_ms {
                about.push(ago(ctx.now_ms, at));
            }
            if !about.is_empty() {
                spans.push(Span::styled(format!(" ({})", about.join(", ")), t.muted));
            }
            // The rows that wait can be fewer: the count reaches past the
            // window, and GitHub's activity can miss a landing (review of
            // #472). Said only when they differ, so two numbers never read
            // as one.
            let listed = self.listed.get(repo).copied().unwrap_or(0);
            if listed != w.commits && !(cut && listed == 0) {
                let floor = if cut { "at least " } else { "" };
                // The scope's people choose the rows; a release's count is
                // the branch's (NEX-320).
                let of = match f.commits_outside {
                    0 => "this window",
                    _ => "this window and scope",
                };
                spans.push(Span::styled(
                    format!("{sep}{floor}{listed} in {of}"),
                    t.muted,
                ));
            }
            if let Some(at) = w.oldest_landed_ms {
                spans.push(Span::styled(
                    format!("{sep}oldest {}", age(ctx.now_ms, at)),
                    t.muted,
                ));
            }
            // The last read failed: a release since then is missing.
            if read_failed {
                spans.push(Span::styled(
                    format!(" · releases read {}", ago(ctx.now_ms, w.read_ms)),
                    t.warn,
                ));
            }
            spans
        };
        let mut spans = vec![Span::styled(" Unreleased ", t.muted)];
        if one {
            let r = releases.first()?;
            match &r.unreleased {
                Unreleased::Known(w) => {
                    spans.extend(since(&r.repo, w, r.read_failed));
                    // How often the repo releases, beside the commits that
                    // wait (#669): the widest words that fit on the line,
                    // else none.
                    if let (true, Rhythm::Usual(u)) = (w.commits > 0, &r.rhythm) {
                        let used: usize = spans.iter().map(super::text::span_width).sum();
                        let words = [Fit::Whole, Fit::NoSource, Fit::CountOnly]
                            .into_iter()
                            .map(|fit| Span::styled(format!(" · {}", u.words(fit)), t.muted))
                            .find(|s| used + super::text::span_width(s) <= cols);
                        spans.extend(words);
                    }
                }
                Unreleased::NoReleases | Unreleased::Unknown(NotKnown::Quiet) => return None,
                Unreleased::Unknown(why) => {
                    let why = match why {
                        NotKnown::NotRead => "releases not read yet".to_owned(),
                        NotKnown::Behind => "releases not read since the last landing".into(),
                        NotKnown::Unplaced(name) => {
                            format!("{} not placed on main yet", clean(name))
                        }
                        NotKnown::Cut => "the list of releases may miss an older one".into(),
                        NotKnown::NoneInReach => {
                            "no release in 30 days holds a commit of main".into()
                        }
                        NotKnown::Quiet => String::new(),
                    };
                    spans.push(Span::styled(
                        format!("{} {NOT_KNOWN}", t.icons.unknown),
                        t.muted,
                    ));
                    spans.push(Span::styled(format!(" · {why}"), t.muted));
                }
            }
            return Some(Line::from(spans));
        }
        let mut waiting: Vec<_> = releases
            .iter()
            .filter_map(|r| match &r.unreleased {
                Unreleased::Known(w) if w.commits > 0 => Some((r, w)),
                _ => None,
            })
            .collect();
        let unknown = releases
            .iter()
            .filter(
                |r| matches!(&r.unreleased, Unreleased::Unknown(why) if *why != NotKnown::Quiet),
            )
            .count();
        if waiting.is_empty() && unknown == 0 {
            return None;
        }
        // The oldest wait first; a wait with no time last.
        waiting.sort_by_key(|(r, w)| {
            (
                w.oldest_landed_ms.is_none(),
                w.oldest_landed_ms,
                r.repo.clone(),
            )
        });
        for (i, (r, w)) in waiting.iter().take(UNRELEASED_SHOWN).enumerate() {
            if i > 0 {
                spans.push(Span::styled(" · ", t.faint));
            }
            spans.push(Span::styled(format!("{} ", clean(&r.repo)), t.muted));
            spans.extend(since(&r.repo, w, r.read_failed));
        }
        if waiting.len() > UNRELEASED_SHOWN {
            spans.push(Span::styled(
                format!(" · {} more", waiting.len() - UNRELEASED_SHOWN),
                t.muted,
            ));
        }
        if unknown > 0 {
            if !waiting.is_empty() {
                spans.push(Span::styled(" · ", t.faint));
            }
            spans.push(Span::styled(
                format!(
                    "{} {NOT_KNOWN} in {unknown} {}",
                    t.icons.unknown,
                    if unknown == 1 { "repo" } else { "repos" }
                ),
                t.muted,
            ));
        }
        Some(Line::from(spans))
    }

    /// What the preview reads for `row`: its PR by number, or, with no
    /// PR number, its commit's runs (founder, 2026-11-05). The CI
    /// board's branches read theirs so too.
    pub(crate) fn preview_key(row: &LandedRow) -> Option<super::preview::Key> {
        use super::preview::Key;
        match row.pr {
            PrLink::Pr(number) => Some(Key::Number(gic_core::session::PrNumber {
                repo: row.repo.clone(),
                number,
            })),
            PrLink::None | PrLink::Unknown => (!row.oid.is_empty()).then(|| Key::Commit {
                repo: row.repo.clone(),
                oid: row.oid.clone(),
            }),
        }
    }

    /// The preview's top block (founder, 2026-11-05): the landing, from
    /// the row, at `cols`. The facts of the footer, labelled.
    fn preview_top(
        &self,
        row: &LandedRow,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> super::preview::Top {
        use super::preview::{fact, padded};
        let cols = widths.fact;
        let t = ctx.theme;
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let title = row
            .pr_facts
            .as_ref()
            .filter(|_| row.position == 0)
            .map_or(row.headline.as_str(), |facts| facts.title.as_str());
        let mut head = vec![match row.pr {
            PrLink::Pr(n) => format!("{}#{n}", clean(&row.repo)),
            PrLink::None | PrLink::Unknown => {
                format!("{} {}", clean(&row.repo), short(&row.oid))
            }
        }];
        let (who, kind) = author_of(row);
        head.push(super::text::author(who, kind, ctx.me));
        if let Some(actor) = self.merged_by(row, who) {
            head.push(format!("merged by {}", merger(actor, ctx.me)));
        }
        head.push(super::feed::when(row.landed_at_ms, ctx.now_ms, &self.tz));
        let mut ref_line = vec![Span::styled(head.join(" · "), t.muted)];
        if row.kind == "force_push" {
            ref_line.push(Span::styled(" · ", t.muted));
            ref_line.push(Span::styled("force push", t.notable));
        }
        let mut lines = padded(&Line::from(ref_line), widths.whole);
        lines.push(Line::raw(""));
        // The CI on the landing in its tone, its time against the
        // window's median, the wait to start, a retry.
        let (ci, ci_style) = ci_label(row.ci_at(ctx.now_ms), t);
        let mut landed = vec![Span::styled(ci, ci_style)];
        let timing = row.timing_at(ctx.now_ms);
        if let Some(took) = timing.took_ms {
            let mut text = format!(" · Actions {}", duration(took));
            if let Some(median) = self.median_words(row, ctx.now_ms) {
                text.push_str(&format!(" ({median})"));
            }
            landed.push(Span::styled(text, t.muted));
        } else if let Some(why) = row.no_time(ctx.now_ms).and_then(|n| n.text()) {
            landed.push(Span::styled(format!(" · {why}"), t.muted));
        }
        if let Some(waited) = timing.queued_ms.filter(|w| *w >= 60_000) {
            landed.push(Span::styled(
                format!(" · waited {}", duration(waited)),
                t.muted,
            ));
        }
        // NEX-335: where the CI ran, and why it did not pass.
        for words in [
            ci_on_words(row),
            cancelled_words(row),
            row_checks_words(row),
        ]
        .into_iter()
        .flatten()
        {
            landed.push(Span::styled(format!(" · {words}"), t.muted));
        }
        lines.extend(fact("Landed", landed, cols, t));
        if !row.passed_on_retry.is_empty() {
            let names: Vec<String> = row.passed_on_retry.iter().map(|n| clean(n)).collect();
            lines.extend(fact(
                "",
                vec![Span::styled(
                    format!("passed on retry ({})", names.join(", ")),
                    t.notable,
                )],
                cols,
                t,
            ));
        }
        let (release, style) = release_fact(&row.placement(), cols, t);
        let mut release = vec![Span::styled(release, style)];
        // From a GitHub Release's publish time only (NEX-313).
        if let Some(after) = row.released_after_ms {
            release.push(Span::styled(
                format!(" · {} after landing", wait(after)),
                t.muted,
            ));
        }
        lines.extend(fact("Release", release, cols, t));
        // A squash of several reverts names each (#831).
        let also = row
            .reverts_also
            .iter()
            .map(|(oid, pr)| Some(commit_words("Reverts", oid, *pr)));
        for words in std::iter::once(revert_words("Reverts", &row.reverts))
            .chain(also)
            .chain([self.reverted_words(row, "Reverted by")])
            .flatten()
        {
            lines.extend(padded(&Line::styled(words, t.notable), cols));
        }
        let unexplained = self.unexplained(row);
        if !unexplained.is_empty() {
            lines.extend(fact(
                "Failed",
                vec![Span::styled(unexplained.join(", "), t.alert)],
                cols,
                t,
            ));
        }
        for (i, w) in row.red.iter().take(RED_SHOWN).enumerate() {
            lines.extend(fact(
                if i == 0 { "Red" } else { "" },
                vec![
                    Span::styled(clean(&w.name), t.alert),
                    Span::raw(self.red_words(w, ctx.now_ms)),
                ],
                cols,
                t,
            ));
        }
        if row.red.len() > RED_SHOWN {
            lines.extend(fact(
                "",
                vec![Span::styled(
                    format!("and {} more red workflows", row.red.len() - RED_SHOWN),
                    t.muted,
                )],
                cols,
                t,
            ));
        }
        super::preview::Top {
            title: Some(title.to_owned()),
            lines,
            size: row.size,
            size_later: false,
        }
    }

    /// Who merged `row`, when not its author `who`. The events name a
    /// bot `renovate[bot]`, the PR `renovate`.
    fn merged_by<'a>(&self, row: &'a LandedRow, who: Option<&str>) -> Option<&'a str> {
        let same = |a: &str| who.is_some_and(|w| a.trim_end_matches("[bot]") == w);
        (row.kind == "pr_merge")
            .then_some(row.actor_login.as_deref())
            .flatten()
            .filter(|a| !same(a))
    }

    /// How long Actions took on the window's landings of the row's repo, at
    /// the median (NEX-262, #663): `median 6m`, `median of 5 days 6m`.
    fn median_words(&self, row: &LandedRow, now_ms: i64) -> Option<String> {
        let feed = self.feed.as_ref()?;
        let took = feed.facts.as_ref()?.took.get(&row.repo)?;
        let median = duration(took.median_ms?);
        Some(format!("median {}{median}", covered(took, feed, now_ms)))
    }

    /// `what` and the commit that reverts `row`, with when, if it is
    /// among the rows read.
    fn reverted_words(&self, row: &LandedRow, what: &str) -> Option<String> {
        let mut words = revert_words(what, &row.reverted_by)?;
        let at = match &row.reverted_by {
            RevertLink::Commit { oid, .. } => self.feed.as_ref().and_then(|f| {
                f.rows
                    .iter()
                    .find(|r| r.repo == row.repo && r.oid == *oid)
                    .map(|r| r.landed_at_ms)
            }),
            _ => None,
        };
        if let Some(at) = at.filter(|at| *at >= row.landed_at_ms)
            && let Some(z) = local(at, &self.tz)
        {
            words.push_str(&format!(
                " at {}, {} later",
                z.strftime("%H:%M"),
                duration(at - row.landed_at_ms)
            ));
        }
        Some(words)
    }

    /// Failed workflows that no red streak explains. CI names can be
    /// known without streak history, for example after a force push
    /// removes a commit from the stored main chain.
    fn unexplained(&self, row: &LandedRow) -> Vec<String> {
        row.failed
            .iter()
            .filter(|name| !row.red.iter().any(|w| w.name == **name))
            .map(|name| clean(name))
            .collect()
    }

    /// Where a red workflow turned red and what changed since it was
    /// green (NEX-68), after its name.
    fn red_words(&self, w: &gic_core::landed::RedWorkflow, now_ms: i64) -> String {
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let mut text = match (&w.last_green, &w.red_since) {
            (None, _) => match w.runs_from_ms.and_then(|ms| local(ms, &self.tz)) {
                Some(z) => {
                    format!(" has no green run stored since {}", z.strftime("%-d %b"))
                }
                None => " has no green run stored".into(),
            },
            (Some(_), None) => " first failed here".into(),
            (Some(_), Some(first)) => format!(" red since {}", short(first)),
        };
        if let Some(green) = &w.last_green {
            let n = w.changes_total;
            let names: Vec<String> = w
                .changes
                .iter()
                .map(|c| match c.pr {
                    PrLink::Pr(n) => format!("#{n}"),
                    _ => short(&c.oid),
                })
                .collect();
            let more = n.saturating_sub(w.changes.len() as u64);
            text.push_str(&format!(
                " · {}: {}{}",
                after_green(n, green),
                names.join(", "),
                if more > 0 {
                    format!(" and {more} more")
                } else {
                    String::new()
                }
            ));
        }
        // NEX-335: a pass on a re-run of the same code is no fix.
        if let Some(g) = &w.green_on_retry {
            text.push_str(&format!(" · passed on retry at {}", short(g)));
        }
        match (&w.green_again, w.red_now(now_ms)) {
            (Some(g), _) => text.push_str(&format!(" · green again at {}", short(g))),
            (None, true) => text.push_str(" · still red at the newest run"),
            (None, false) => {}
        }
        // #905, #907: a red that is no longer current; never green.
        if let Some(at) = &w.not_named_after {
            text.push_str(&format!(
                " · not named by the rollup at {}: not known now",
                short(at)
            ));
        } else if w.stale(now_ms) {
            let since = (w.last_run_ms.and_then(|ms| local(ms, &self.tz)))
                .map_or(String::new(), |z| {
                    format!(" after {}", z.strftime("%-d %b"))
                });
            text.push_str(&format!(" · stopped running on push{since}: not known now"));
        }
        text
    }

    /// Selected commit details. A red commit also explains where each
    /// workflow turned red and the changes since it was green (NEX-68).
    fn footer(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(row) = self.chosen() else {
            return Vec::new();
        };
        let short = |s: &str| s.chars().take(7).collect::<String>();
        let title = row
            .pr_facts
            .as_ref()
            .filter(|_| row.position == 0)
            .map_or(row.headline.as_str(), |facts| facts.title.as_str());
        // When, where and who (the landed mockup): the day as the list's
        // day heads name it.
        let when = super::feed::when(row.landed_at_ms, ctx.now_ms, &self.tz);
        let mut details = vec![when, clean(&row.repo), short(&row.oid)];
        let (who, kind) = author_of(row);
        let (by, bare) = (
            super::text::author(who, kind, ctx.me),
            super::text::author(who, gic_proto::AuthorKind::Unknown, None),
        );
        let at = details.len();
        details.push(format!("by {by}"));
        // Who merged it, when not the author.
        if let Some(actor) = self.merged_by(row, who) {
            details.push(format!("merged by {}", merger(actor, ctx.me)));
        }
        let (release, _) = placement_label(&row.placement(), 80, t);
        let mut release = release.trim_end().to_owned();
        // From a GitHub Release's publish time only (NEX-313).
        if let Some(after) = row.released_after_ms {
            release.push_str(&format!(" {} after landing", wait(after)));
        }
        details.push(release);
        let mut first = vec![Span::styled(format!(" {}", details.join(" · ")), t.muted)];
        // The PR's size (a rebase merge lands its commits one by one).
        if let Some(size) = row.size {
            first.push(Span::styled(" · PR ", t.muted));
            first.push(Span::styled(format!("+{}", size.additions), t.added));
            first.push(Span::styled(
                format!(" {}{}", t.icons.minus, size.deletions),
                t.removed,
            ));
            let files = if size.changed_files == 1 {
                "file"
            } else {
                "files"
            };
            first.push(Span::styled(
                format!(" · {} {files}", size.changed_files),
                t.muted,
            ));
        }
        if row.kind == "force_push" {
            first.push(Span::styled(" · ", t.muted));
            first.push(Span::styled("force push", t.notable));
        }
        // The bot mark gives way when it alone takes one more row: a short
        // screen needs the rows for why the commit is red (#664).
        if by != bare {
            details[at] = format!("by {bare}");
            let mut without = first.clone();
            without[0] = Span::styled(format!(" {}", details.join(" · ")), t.muted);
            let rows =
                |spans: &[Span<'static>]| wrap_indented(&Line::from(spans.to_vec()), cols).len();
            if rows(&without) < rows(&first) {
                first = without;
            }
        }
        // CI and what came of the change: its state in its tone, the
        // time against the window's median, a revert in the notable tone.
        let (ci, ci_style) = ci_label(row.ci, t);
        let mut second = vec![Span::styled(format!(" {ci}"), ci_style)];
        // NEX-335: where the CI ran, and why it did not pass.
        let mut ci_facts: Vec<String> = [
            ci_on_words(row),
            cancelled_words(row),
            row_checks_words(row),
        ]
        .into_iter()
        .flatten()
        .collect();
        let timing = row.timing_at(ctx.now_ms);
        if let Some(took) = timing.took_ms {
            let mut text = format!("Actions took {}", duration(took));
            // Against the window's usual time (NEX-262).
            if let Some(median) = self.median_words(row, ctx.now_ms) {
                text.push_str(&format!(" ({median})"));
            }
            if let Some(waited) = timing.queued_ms.filter(|w| *w >= 60_000) {
                text.push_str(&format!(", waited {} to start", duration(waited)));
            }
            ci_facts.push(text);
        } else if let Some(why) = row.no_time(ctx.now_ms).and_then(|n| n.text()) {
            ci_facts.push(why);
        }
        if !row.passed_on_retry.is_empty() {
            ci_facts.push(format!(
                "passed on retry ({})",
                row.passed_on_retry
                    .iter()
                    .map(|n| clean(n))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        for text in ci_facts {
            second.push(Span::styled(format!(" · {text}"), t.muted));
        }
        if let Some(words) = revert_words("reverts", &row.reverts) {
            second.push(Span::styled(" · ", t.muted));
            second.push(Span::styled(words, t.notable));
            for (oid, pr) in &row.reverts_also {
                second.push(Span::styled(" · ", t.muted));
                second.push(Span::styled(commit_words("reverts", oid, *pr), t.notable));
            }
        }
        // When the revert landed, if it is among the rows read.
        if let Some(words) = self.reverted_words(row, "reverted by") {
            second.push(Span::styled(" · ", t.muted));
            second.push(Span::styled(words, t.notable));
        }
        // The title goes last (the landed mockup): the row shows it too,
        // so a short screen cuts it before why the commit is red.
        let title = Line::raw(format!(
            " {}",
            fit(
                title,
                cols.saturating_mul(2).saturating_sub(1),
                t.icons.ellipsis
            )
            .trim_end()
        ));
        let mut out = vec![Line::from(first), Line::from(second)];
        let unexplained = self.unexplained(row);
        if !unexplained.is_empty() {
            out.push(Line::styled(
                format!(" Failed CI: {}", unexplained.join(", ")),
                t.alert,
            ));
        }
        let red: Vec<Line<'static>> = row
            .red
            .iter()
            .take(RED_SHOWN)
            .map(|w| {
                Line::from(vec![
                    Span::styled(format!(" {}", clean(&w.name)), t.alert),
                    Span::raw(self.red_words(w, ctx.now_ms)),
                ])
            })
            .collect();
        out.extend(red);
        if row.red.len() > RED_SHOWN {
            out.push(Line::styled(
                format!(" and {} more red workflows", row.red.len() - RED_SHOWN),
                t.muted,
            ));
        }
        out.push(title);
        out
    }

    /// The quick filters with their counts (NEX-262), drawn by
    /// `tabs::line`. Red's count is in alert.
    fn tab_line(&self, ctx: &Ctx<'_>, cols: usize) -> Line<'static> {
        let t = ctx.theme;
        let tabs: Vec<_> = TABS
            .iter()
            .zip(self.tab_counts)
            .enumerate()
            .map(|(i, ((name, _), n))| super::tabs::Tab {
                name,
                // Its rows are checks: beside counts of commits, a count
                // of checks reads as commits (NEX-451).
                count: if i == HEALTH {
                    String::new()
                } else {
                    n.to_string()
                },
                tone: if i == 1 && n > 0 { t.alert } else { t.muted },
                short: false,
            })
            .collect();
        super::tabs::line(t, &tabs, self.tab, Vec::new(), cols)
    }

    /// The cells of each column at `cols` (NEX-262, `columns::fit`): one
    /// layout for the column heads and every row. From `ROOMY` the CI
    /// column says its word; under it the glyph stands alone (#643), and
    /// `cancelled`, whose glyph "no runs" has too, is a tag.
    /// `one_repo`: the feed reads one repo by name, which the summary
    /// names: no REPO column (NEX-340).
    fn columns(cols: usize, w: &Widest, one_repo: bool, star: bool) -> Columns {
        let ci = match cols {
            ROOMY.. => 12,
            30.. => 2,
            _ => 0,
        };
        let author = Col::new(w.author, "AUTHOR".len(), AUTHOR_W).good();
        let release = Col::new(w.release, "RELEASE".len(), RELEASE_W)
            .shrinks(RELEASE_MIN)
            .good();
        // Without REPO the author has its place: the release drops first.
        let (first, second) = if one_repo {
            (release, author)
        } else {
            (author, release)
        };
        let Grid {
            title,
            cols: [oid, first, second, size, repo, time, pr],
        } = columns::fit(
            cols,
            cols,
            LEAD + ci + if star { super::follow::MARK_W } else { 0 },
            [
                Col::fixed(7).good().when(cols >= OID_FROM),
                first,
                second,
                // The last one: no gap after it.
                w.sizes.col().gap(0).least(),
                w.repos
                    .col("REPO", REPO_W, REPO_MIN)
                    .least()
                    .when(!one_repo),
                Col::fixed(5).least(),
                Col::new(w.pr, "PR".len(), 8).least(),
            ],
        );
        let (author, release) = if one_repo {
            (second, first)
        } else {
            (first, second)
        };
        Columns {
            star,
            ci,
            time,
            repo,
            pr,
            author,
            title,
            release,
            oid,
            size,
        }
    }

    /// The column heads, faint (NEX-262).
    fn heads(c: &Columns, t: &Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = " ".repeat(LEAD);
        let ci = if c.ci > 2 { "CI" } else { "C" };
        for (w, name) in [
            (c.ci, ci),
            (c.time, "TIME"),
            (c.repo, "REPO"),
            (c.pr, "PR"),
            // Over the mark's cells, if any.
            (
                if c.star { super::follow::MARK_W } else { 0 },
                super::follow::MARK_HEAD,
            ),
            (c.title, "TITLE"),
            (c.author, "AUTHOR"),
            (c.release, "RELEASE"),
            (c.oid, "OID"),
        ] {
            if w > 0 {
                text.push_str(&cell(name, w, ell));
            }
        }
        if c.size > 0 {
            text.push_str(&super::text::right("SIZE", c.size, ell));
        }
        Line::styled(text, t.faint)
    }

    fn commit_line(
        r: &LandedRow,
        ctx: &Ctx<'_>,
        tz: &TimeZone,
        c: &Columns,
        widest: &Widest,
    ) -> Line<'static> {
        let t = ctx.theme;
        let ell = t.icons.ellipsis;
        // Later commits of one landing share its time.
        let time = if r.position == 0 {
            local(r.landed_at_ms, tz)
                .map_or_else(|| "--:--".into(), |z| z.strftime("%H:%M").to_string())
        } else {
            String::new()
        };
        // The PR link is independent of how the commit reached the branch.
        // The force-push tag below keeps that warning visible.
        let (pr, pr_style) = match r.pr {
            PrLink::None => ("no PR".to_owned(), t.notable),
            PrLink::Pr(n) => (format!("#{n}"), t.muted),
            PrLink::Unknown => (format!("{} PR", t.icons.unknown), t.muted),
        };
        let ci_now = r.ci_at(ctx.now_ms);
        let (ci, ci_style) = ci_label(ci_now, t);
        let mut spans = vec![Span::raw(" ".repeat(LEAD))];
        if c.ci > 0 {
            // Narrow: the glyph alone.
            let text = if c.ci > 2 {
                fit(&ci, c.ci - 1, ell)
            } else {
                ci.split(' ').next().unwrap_or_default().to_owned()
            };
            spans.push(Span::styled(text, ci_style));
            spans.push(Span::raw(" "));
        }
        if c.time > 0 {
            spans.push(Span::styled(cell(&time, c.time, ell), t.muted));
        }
        if c.repo > 0 {
            let repo = widest.repos.cell(&r.repo, c.repo - 1, ell);
            spans.push(Span::styled(format!("{repo} "), t.muted));
        }
        if c.pr > 0 {
            spans.push(Span::styled(cell(&pr, c.pr, ell), pr_style));
        }
        // NEX-438: its PR followed, as the set says; else its blank.
        if let (true, Some(follows)) = (c.star, ctx.follows) {
            let number = match r.pr {
                PrLink::Pr(n) => Some(n),
                PrLink::None | PrLink::Unknown => None,
            };
            spans.extend(super::follow::mark_of_ref(
                follows, &r.repo, number, ctx.now_ms, t,
            ));
        }
        let text = clean(match &r.pr_facts {
            Some(f) if r.position == 0 => &f.title,
            _ => &r.headline,
        });
        // Tags in their own tone after the title (NEX-254's rule): in
        // brackets where the tones cannot show them.
        let mut tags: Vec<(String, Style)> = Vec::new();
        // No word in the CI column, and a glyph that two states share:
        // running keeps the glyph alone, waiting and pending say it (#870).
        let said = c.ci <= 2 && matches!(ci_now, Ci::Cancelled | Ci::Waiting | Ci::Pending);
        if said {
            tags.push((ci_word(ci_now).to_owned(), ci_style));
        }
        // Mapped since you last looked (NEX-380, founder 2026-11-13): a
        // word, as `✦` marks a row that a read changed.
        if r.new {
            tags.push(("new".to_owned(), t.new));
        }
        if !r.passed_on_retry.is_empty() {
            tags.push(("retry".to_owned(), t.pending));
        }
        if r.kind == "force_push" {
            tags.push(("force push".to_owned(), t.notable));
        }
        // Short: the detail below names the commit (NEX-262).
        if revert_words("reverts", &r.reverts).is_some() {
            tags.push(("reverts".to_owned(), t.faint));
        }
        // As the release column says it (#662).
        if revert_words("reverted by", &r.reverted_by).is_some() {
            let tag = match r.placement() {
                p @ (Placement::RevertReverted
                | Placement::RevertUndoneNotKnown
                | Placement::RevertReleaseNotKnown) => placement_text(&p, usize::MAX, &t.icons),
                _ => "reverted".to_owned(),
            };
            tags.push((tag, t.notable));
        }
        // NEX-422: the issues its PR closes, as GitHub links them.
        if let Some(tag) = closes_tag(r) {
            tags.push((tag, t.muted));
        }
        let bare = t.toned();
        let text_of = |tags: &[(String, Style)]| -> String {
            if tags.is_empty() {
                String::new()
            } else if bare {
                tags.iter().map(|(w, _)| format!("  {w}")).collect()
            } else {
                let words: Vec<&str> = tags.iter().map(|(w, _)| w.as_str()).collect();
                format!(" [{}]", words.join("; "))
            }
        };
        let room = c.title.saturating_sub(columns::GAP);
        // The tags stay; the title gives way, down to 12 cells. Beside the
        // CI's word the last tags go first; alone it takes more of the
        // title.
        let mut tag_text = text_of(&tags);
        let mut fits = room.saturating_sub(width(&tag_text)) >= 12;
        while said && !fits && tags.len() > 1 {
            tags.pop();
            tag_text = text_of(&tags);
            fits = room.saturating_sub(width(&tag_text)) >= 12;
        }
        fits |= said && width(&tag_text) < room;
        if !tags.is_empty() && fits {
            let text = if width(&text) + width(&tag_text) <= room {
                text.clone()
            } else {
                fit(&text, room - width(&tag_text), ell)
                    .trim_end()
                    .to_owned()
            };
            spans.push(Span::raw(text.clone()));
            if bare {
                for (w, style) in &tags {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(w.clone(), *style));
                }
            } else {
                spans.push(Span::styled(tag_text.clone(), t.tag(t.notable)));
            }
            let used = width(&text) + width(&tag_text);
            spans.push(Span::raw(" ".repeat(c.title.saturating_sub(used))));
        } else {
            spans.push(Span::raw(fit(&text, room, ell)));
            spans.push(Span::raw(" ".repeat(c.title - room)));
        }
        if c.author > 0 {
            let (who, kind) = author_of(r);
            spans.extend(super::text::author_cell(who, kind, ctx.me, c.author - 1, t));
            spans.push(Span::raw(" "));
        }
        if c.release > 0 {
            let (release, _) = placement_label(&r.placement(), c.release - 1, t);
            spans.push(Span::styled(cell(&release, c.release, ell), t.muted));
        }
        if c.oid > 0 {
            let oid: String = r.oid.chars().take(7).collect();
            spans.push(Span::styled(cell(&oid, c.oid, ell), t.muted));
        }
        if c.size > 0 {
            if r.pr == PrLink::None {
                // No PR, so no PR size: none, not unknown (NEX-262). A
                // force push can have a PR: its size, or `?`.
                spans.push(Span::styled(
                    super::text::right(t.icons.none, c.size, ell),
                    t.faint,
                ));
            } else {
                spans.extend(widest.sizes.spans(r.size, false, t));
            }
        }
        Line::from(spans)
    }
}

/// The issues a release fixed, in its head (NEX-426, `docs/specs/
/// issues.md`, "Issues per release"): `fixes #1190 #1204 +2`, another
/// repo's issue with its repo; `fixes #1190, more not known` when the
/// list is not whole; `fixes ? not known` with none known. `None`: a
/// whole list with no issue, which says nothing (never "none" or 0).
pub(crate) fn fixes_words(
    f: &gic_core::landed::ReleaseFixes,
    repo: &str,
    unknown: &str,
) -> Option<String> {
    const SHOWN: usize = 3;
    if f.issues.is_empty() {
        return (!f.whole).then(|| format!("fixes {unknown} not known"));
    }
    let refs: Vec<String> = f
        .issues
        .iter()
        .take(SHOWN)
        .map(|(r, n)| {
            if r.eq_ignore_ascii_case(repo) {
                format!("#{n}")
            } else {
                format!("{}#{n}", clean(r))
            }
        })
        .collect();
    let mut out = format!("fixes {}", refs.join(" "));
    let more = f.issues.len().saturating_sub(SHOWN);
    if more > 0 {
        out.push_str(&format!(" +{more}"));
    }
    if !f.whole {
        out.push_str(", more not known");
    }
    Some(out)
}

/// Who merged a landing: the feed gives a login alone, with GitHub's own
/// `[bot]` for an app.
fn merger(login: &str, me: Option<&str>) -> String {
    super::text::author(Some(login), gic_proto::AuthorKind::Unknown, me)
}

/// `closes #1190`, `closes cli/go-gh#12`, `closes #1190 +2` (NEX-422):
/// the first issue the landing's PR closes, and how many more. `None`
/// when none is stored, which is not "it closes none".
pub(crate) fn closes_tag(r: &LandedRow) -> Option<String> {
    let (repo, number) = r.closes.first()?;
    let first = if repo.eq_ignore_ascii_case(&r.repo) {
        format!("#{number}")
    } else {
        format!("{}#{number}", clean(repo))
    };
    Some(match r.closes.len() - 1 {
        0 => format!("closes {first}"),
        more => format!("closes {first} +{more}"),
    })
}

/// The hourly bar shows when the head may take this many rows (a third
/// of the view): from about 45 rows.
const HOURS_ROWS: usize = 14;

/// Cells of the hourly bar's label: ` per 12 hours `.
const HOURS_LABEL: usize = 14;

/// The window's commits per hour (NEX-262, founder: the round 3 and
/// landed mockups): one bar per hour, or per 2 to 24 hours when the
/// window is wider than the terminal; red where a commit failed CI, with
/// a `✗` under it so colour is not needed; `⋅` for hours not read, never
/// a bar of 0; blank for a read hour with none. The scale is the most
/// commits in a read group. Nothing below 30 columns.
fn hour_lines(f: &Feed, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let Some(w) = &f.facts else {
        return Vec::new();
    };
    // No hour read (NEX-337): a bar of `⋅` only says nothing.
    if !w.hours.hours.iter().any(|h| h.read) {
        return Vec::new();
    }
    let n = w.hours.hours.len();
    let room = cols.saturating_sub(HOURS_LABEL + " now".len() + 1);
    let Some(by) = [1, 2, 3, 6, 12, 24]
        .into_iter()
        .find(|b| n > 0 && n.div_ceil(*b) <= room && room >= 12)
    else {
        return Vec::new();
    };
    let groups = w.hours.merged(by);
    let per = match by {
        1 => "hour".to_owned(),
        24 => "day".to_owned(),
        b => format!("{b} hours"),
    };
    let max = groups
        .iter()
        .filter(|g| g.read)
        .map(|g| g.landed)
        .max()
        .unwrap_or(0);
    let levels = t.icons.bars.len() - 1;
    let mut spans = vec![Span::styled(
        format!(" {:<w$}", format!("per {per}"), w = HOURS_LABEL - 1),
        t.faint,
    )];
    for g in &groups {
        let (glyph, style) = if !g.read {
            (t.icons.not_read, t.faint)
        } else if g.landed == 0 {
            (" ", Style::new())
        } else {
            // At least the lowest bar for one commit: a bar is never 0.
            let level = (g.landed as usize * levels)
                .div_ceil(max.max(1) as usize)
                .clamp(1, levels);
            (t.icons.bars[level], if g.red { t.alert } else { t.muted })
        };
        spans.push(Span::styled(glyph, style));
    }
    spans.push(Span::styled(" now", t.faint));
    // The legend, when it fits whole.
    let mut legend = vec![
        Span::styled(t.icons.not_read, t.faint),
        Span::styled(" not read  ", t.faint),
        Span::styled(t.icons.bad, t.alert),
        Span::styled(" red on main", t.faint),
    ];
    if max > 0 {
        legend.extend([
            Span::styled("  ", t.faint),
            Span::styled(t.icons.bars[1], t.muted),
            Span::styled(" 1 to ", t.faint),
            Span::styled(t.icons.bars[levels], t.muted),
            Span::styled(
                format!(
                    " {max} {} per {per}",
                    if max == 1 { "commit" } else { "commits" }
                ),
                t.faint,
            ),
        ]);
    }
    let used = HOURS_LABEL + groups.len() + " now".len();
    let legend_w: usize = legend.iter().map(|s| width(&s.content)).sum();
    if used + 3 + legend_w <= cols {
        spans.push(Span::raw("   "));
        spans.extend(legend);
    }
    let mut lines = vec![Line::from(spans)];
    // Under the bar: where it starts (the landed mockup), and a `✗` under
    // each red group. The line goes first when room is short.
    // The window's own length, as the summary says it (the groups also
    // hold the hour now).
    let s = window_secs(f);
    let start = match (s % 86_400, s % 3_600) {
        (0, _) if s >= 2 * 86_400 => format!("{}{}d", t.icons.minus, s / 86_400),
        (_, 0) => format!("{}{}h", t.icons.minus, s / 3_600),
        _ => format!("{}{}m", t.icons.minus, s / 60),
    };
    {
        let mut marks = vec![Span::styled(
            format!("  {:<w$}", start, w = HOURS_LABEL - 2),
            t.faint,
        )];
        marks.extend(groups.iter().map(|g| {
            if g.read && g.red {
                Span::styled(t.icons.bad, t.alert)
            } else {
                Span::raw(" ")
            }
        }));
        lines.push(Line::from(marks));
    }
    lines
}

/// The window's length in seconds. "Since I last looked" reads all of
/// `REACH` by mapping, or the default window when no repo has a mark
/// (NEX-380).
fn window_secs(f: &Feed) -> u64 {
    match f.filter.since {
        Since::Ago(d) => d.as_secs(),
        Since::LastLooked if by_mapping(f) => gic_core::landed::REACH.as_secs(),
        Since::LastLooked => gic_core::landed::DEFAULT_SINCE.as_secs(),
    }
}

/// The feed reads "since I last looked" by when each landing was mapped:
/// a repo it covers has a mark (NEX-380).
fn by_mapping(f: &Feed) -> bool {
    f.filter.since == Since::LastLooked && f.looked_at_ms.is_some()
}

/// The key of the landed view with `filter` (NEX-158): the app hides the
/// key that opens this view while it is on top (NEX-231).
pub(crate) fn view_key(filter: &Filter) -> String {
    format!("landed {filter:?}")
}

/// What the scope hides of a feed: repos, then landed commits.
fn hidden(f: &Feed) -> [super::Hidden<'static>; 2] {
    [
        (f.outside, "repo", "repos"),
        (f.commits_outside, "commit", "commits"),
    ]
}

impl LandedView {
    /// The Health tab's rows (NEX-316): the column heads, one row per
    /// check, then what the marks mean when there is room.
    fn render_health(&self, frame: &mut Frame, area: Rect, feed: &Feed, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        let checks = self.checks();
        if checks.is_empty() {
            let line = form::says("No check ran in this window", &[("1", "shows all")], t);
            form::draw(frame, area, vec![line]);
            return;
        }
        let cols = usize::from(area.width);
        let c = health::columns(cols, &self.health_widest, self.one_repo());
        // A check of a branch has no author: what a people term would
        // hide is said, under the rows (NEX-320).
        let pad = " ".repeat(LEAD);
        let not_here = super::scope_line(&pad, None, self.people_scope(), People::NONE, cols, t);
        let [head, body, below] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(u16::from(not_here.is_some())),
        ])
        .areas(area);
        frame.render_widget(crate::components::text::Row(health::heads(&c, t)), head);
        if let Some(line) = not_here {
            frame.render_widget(crate::components::text::Row(line), below);
        }
        let outside = super::outside_scope(&self.scope, &[(feed.outside, "repo", "repos")]);
        let legend = health::legend(checks, feed.since_ms, self.unsettled, outside, t);
        let height = usize::from(body.height);
        // The rows first; then as much of the legend as fits.
        let shown = checks.len().min(height);
        let room = height.saturating_sub(shown + 1);
        let window = self.health.window(height, checks.len(), check_row, |_| 1);
        let top = window.start;
        let mut lines: Vec<Line<'static>> = window
            .map(|at| (at, &checks[at]))
            .map(|(at, check)| {
                let repos = &self.health_widest.repos;
                let mut line = health::row(check, &c, repos, feed.since_ms, ctx);
                if at != self.health.at() {
                    return line;
                }
                ctx.select_row(body, at - top);
                // The cursor in the first cell (NEX-254).
                if let Some(lead) = line.spans.get_mut(0) {
                    *lead = Span::raw(" ".repeat(LEAD - 1));
                }
                line.spans.insert(0, Span::styled(t.icons.cursor, t.accent));
                line.style(t.selected)
            })
            .collect();
        if shown == checks.len() && room > 0 && !legend.is_empty() {
            lines.push(Line::raw(""));
            lines.extend(legend.into_iter().take(room));
        }
        frame.render_widget(Paragraph::new(lines), body);
    }

    /// Open the chosen landing's PR, its diff or its checks (Enter, `d`,
    /// `C`); the PR is found by number. On a commit with no PR number,
    /// Enter and `C` open its runs, and `C` does on any landing that did
    /// not pass (NEX-290, NEX-335). Else a commit with no known PR says why it opens
    /// nothing.
    fn find(&mut self, goal: Goal) -> Action {
        let Some(row) = self.chosen() else {
            return Action::Consumed;
        };
        let runs = match goal {
            Goal::Pr => opens_runs(row),
            Goal::Checks => c_opens_runs(row, self.now_ms.get()),
            Goal::Diff | Goal::Xray => false,
        };
        if runs {
            return Action::Push(Box::new(runs_of(row, self.tz.clone())));
        }
        match row.pr {
            PrLink::Pr(number) => {
                let target = PrTarget::Ref {
                    host: None,
                    full_name: row.repo.clone(),
                    number,
                };
                return Action::Find(target, goal);
            }
            PrLink::None => {
                self.note = Some(Message::info(
                    "no PR: this commit was pushed to the branch directly",
                ));
            }
            PrLink::Unknown => {
                self.note = Some(Message::info("this commit's PR is not known"));
            }
        }
        Action::Consumed
    }
}

impl Component for LandedView {
    fn has_authors(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        "Landed"
    }

    fn take_message(&mut self) -> Option<Message> {
        self.note.take()
    }

    /// How fresh the feed is; the last sync's failures in red (NEX-157).
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let f = self.feed.as_ref();
        // Short: the feed's notes say what failed.
        let failed = if self.error.is_some() {
            Some(READ_FAILED)
        } else {
            f.filter(|f| f.problem.is_some() || f.failing > 0 || f.releases_failing > 0)
                .map(|_| SYNC_FAILED)
        };
        Fresh {
            at_ms: f.and_then(|f| f.synced_at_ms),
            reading: self.reading,
            connecting: false,
            failed,
            stale_after_ms: feeds_stale_after_ms(),
            ended_ms: f.and_then(|f| f.sync_ended_ms),
            // A repo of my world that never synced (NEX-144); a repo
            // asked for that gic does not read (NEX-337).
            // Short: it must fit the header's usual room after
            // "updating · " (NEX-231).
            no_age: f.map(|f| {
                if f.repos + f.unsynced == 0 {
                    "not read"
                } else {
                    "not all synced"
                }
            }),
            no_age_short: f.filter(|f| f.repos + f.unsynced == 0).map(|_| "not read"),
        }
        .line(ctx)
    }

    fn available(&self, index: usize) -> bool {
        // NEX-316: the Health tab's rows are checks, not landings.
        if self.on_health() {
            return match index {
                MOVE | PAGE | ENDS | OPEN => self.chosen_check().is_some(),
                TAB | SYNC => true,
                PREVIEW => self.pane.room(),
                SCROLL_PREVIEW => self.preview_on() && self.chosen_check().is_some(),
                OLDER => self.feed.as_ref().is_some_and(|f| {
                    if f.filter == self.filter {
                        self.filter.older(f.total).is_some()
                    } else {
                        self.error.is_some()
                    }
                }),
                _ => false,
            };
        }
        match index {
            // No row: nothing to move to (NEX-280).
            // With the cursor on no row (`focus`) the keys still move.
            MOVE | PAGE | ENDS => self.passing > 0,
            BROWSE => self.chosen().is_some(),
            NEXT_RED | TAB => self.feed.is_some(),
            // While the `/` input has the keys, Enter applies the filter
            // (NEX-231): the header must not offer "open PR". On a commit
            // with no PR number both open its runs (NEX-290).
            OPEN | CHECKS => !self.typing() && self.chosen().is_some_and(opens),
            ISSUE => !self.typing() && self.chosen().is_some_and(|r| !r.closes.is_empty()),
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.preview_on() && self.chosen().is_some(),
            OLDER => self.feed.as_ref().is_some_and(|f| {
                if f.filter == self.filter {
                    self.filter.older(f.total).is_some()
                } else {
                    self.error.is_some()
                }
            }),
            _ => true,
        }
    }

    /// Enter, `d`, `C` and `T` on a commit without a known PR say why
    /// they open nothing.
    fn answers(&self, index: usize) -> bool {
        matches!(index, OPEN | DIFF | CHECKS | XRAY) && !self.typing() && self.chosen().is_some()
    }

    /// They keep their cells on such a commit while another row shown
    /// can use them; with none, they drop out.
    fn reserved(&self, index: usize) -> bool {
        if index == ISSUE {
            return !self.typing() && self.chosen().is_some() && self.any_closes;
        }
        self.answers(index)
            && if matches!(index, DIFF | XRAY) {
                self.any_pr
            } else {
                self.any_open
            }
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.facets.is_open() || self.query.as_ref().is_some_and(FilterLine::editing)
    }

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
        if let Some(picker) = self.issue_picker.as_mut() {
            let done = picker.key(key);
            if done.is_some() {
                self.issue_picker = None;
            }
            return done.unwrap_or(Action::Consumed);
        }
        if self.facets.is_open() {
            if let Some(word) = self.facets.key(key) {
                let step = filter_line::toggle(&mut self.query, &word);
                return self.filter_step(step);
            }
            return Action::Consumed;
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.key(key, &self.values);
                self.filter_step(step)
            }
            None => crate::keys::dispatch(self, key),
        }
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if self.facets.is_open() {
            self.facets.paste(text);
            return Action::Consumed;
        }
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.paste(text);
                self.filter_step(step)
            }
            None => Action::None,
        }
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("landed"))
    }

    /// The next step of a tint that runs, or of the first read's wait
    /// label (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        let rows = self.tints.values().filter_map(|(change, since)| {
            crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
        });
        let red = self
            .red_tint
            .as_ref()
            .and_then(|s| crate::fx::tint(Change::Escalation, s.get()?, now_ms, None, t).next_ms);
        // The first read on its way: no rows yet, so no tints.
        let wait = (self.feed.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        // The preview's wait label, and the end of its dwell.
        let preview = self
            .chosen()
            .filter(|_| self.preview_on())
            .and_then(Self::preview_key)
            .and_then(|key| self.preview.next_frame_ms(&key, now_ms));
        rows.chain(red).chain(wait).chain(preview).min()
    }

    /// The chosen landing's PR or commit, when the preview shows
    /// (founder, 2026-11-05).
    fn wants_preview(&mut self) -> Option<Command> {
        // The Health tab's pane is the check's, from the feed (NEX-316).
        if !self.preview_on() || self.on_health() {
            return None;
        }
        let key = self.chosen().and_then(Self::preview_key);
        self.preview.wants(key, 0)
    }

    /// The chosen landing's PR and the PRs of the rows ahead of it, by
    /// repo and number, as the list does (NEX-94, NEX-381): a commit
    /// with no known PR asks for nothing. While the pane shows, it reads
    /// the chosen PR from the host itself when the cache lacks it.
    fn wants_prefetch(&mut self) -> Option<Command> {
        let selected = (!self.on_health()).then_some(self.list.at());
        let ahead = self.prefetch.rows(selected, self.rows.len());
        // The pane's own PR, while the pane reads it: on any row.
        let skip = self
            .chosen()
            .and_then(Self::preview_key)
            .filter(|key| self.preview_on() && !self.preview.holds(key));
        let want: Vec<gic_core::cache::PrefetchWant> = ahead
            .into_iter()
            .filter_map(|at| {
                let row = self.commit_at(at)?;
                let PrLink::Pr(number) = row.pr else {
                    return None;
                };
                (Self::preview_key(row) != skip).then(|| gic_core::cache::PrefetchWant::Number {
                    repo: row.repo.clone(),
                    number,
                })
            })
            .collect();
        self.prefetch.ask(want)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again, and the prefetch asks again.
    fn came_back(&mut self) {
        self.preview.came_back();
        self.prefetch.came_back();
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane = pane.clone();
    }

    /// NEX-262: what the list shows, the default branches now, and the
    /// filter, for the large header's context block. Before the first
    /// read the counts are not known (NEX-291).
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let commits = |n: u64| if n == 1 { "commit" } else { "commits" };
        let (showing, main) = match &self.feed {
            None => (NOT_KNOWN.to_owned(), NOT_KNOWN.to_owned()),
            Some(f) => (
                if self.passing as u64 == f.total {
                    format!("{} {}", f.total, commits(f.total))
                } else {
                    format!("{} of {} {}", self.passing, f.total, commits(f.total))
                },
                f.facts.as_ref().map_or_else(
                    || NOT_KNOWN.to_owned(),
                    |w| mains(w.main.red.len() as u64, w.main.repos, w.main.unknown),
                ),
            ),
        };
        let query = self
            .query
            .as_ref()
            .map(|q| q.text().trim().to_owned())
            .filter(|q| !q.is_empty());
        // NEX-316: Health lists checks, not commits.
        let showing = match (&self.feed, self.on_health()) {
            (Some(_), true) => {
                let n = self.checks().len();
                format!("{n} {}", if n == 1 { "check" } else { "checks" })
            }
            _ => showing,
        };
        let filter = match (self.tab, query) {
            (HEALTH, _) => TABS[HEALTH].0.to_owned(),
            (0, None) => "none".to_owned(),
            (0, Some(q)) => q,
            (t, None) => TABS[t].0.to_owned(),
            (t, Some(q)) => format!("{}, {q}", TABS[t].0),
        };
        vec![
            Fact::new("showing", showing),
            Fact::new("main", main),
            Fact::new("filter", filter),
        ]
    }

    fn reopen(&self) -> Option<Command> {
        Some(self.refresh())
    }

    /// Leaving moved the marks (`on_leave`): a feed that comes back reads
    /// the saved ones, so what it marks new is true (NEX-380, as
    /// activity's NEX-354). Its place, tab and filter stay.
    fn revived(&mut self, _left: u64) {
        self.pinned = None;
    }

    /// Leaving Landed is looking at it, up to what it showed last: in each
    /// repo it showed, never past a landing it hid (NEX-380, activity's
    /// rule): by `/`, by the tab, or on Health, which shows no landing.
    fn on_leave(&self) -> Option<Command> {
        let f = self.feed.as_ref()?;
        let query = self.query.as_ref().map(FilterLine::applied);
        let tab = &self.tab_queries[self.tab];
        let now = self.now_ms.get();
        let health = self.on_health();
        let marks =
            f.looked(|r| !health && query.is_none_or(|q| q.matches(r, now)) && tab.matches(r, now));
        Some(Command::LandedLooked {
            marks,
            cache_id: f.cache_id.clone(),
        })
    }

    fn place_note(&self, now_ms: i64, scope: &gic_core::scope::Active) -> Option<String> {
        // A branch never read can be red: no count then.
        let f = (self.feed.as_ref()).filter(|f| f.unsynced == 0 && self.read_under == *scope)?;
        let m = &f.facts.as_ref()?.main;
        let at = f.synced_at_ms?;
        let main = mains(m.red.len() as u64, m.repos, m.unknown);
        Some(format!("main {main}, {}", ago(now_ms, at)))
    }

    fn view_key(&self) -> Option<String> {
        Some(view_key(&self.opened))
    }

    fn on_events_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    fn feed_on_screen(&self) -> Option<gic_core::events::OnScreen> {
        Some(gic_core::events::OnScreen {
            repo: self.filter.repo.clone(),
        })
    }

    fn on_scope_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    /// A landed view of one repo reads it whatever the scope (NEX-321).
    fn outside_scope(&self, scope: &gic_core::scope::Scope) -> bool {
        self.filter.repo.as_deref().is_some_and(|r| !scope.holds(r))
    }

    /// As in the activity feed: my world follows my sections (NEX-185).
    fn on_section_changed(&self) -> Option<Command> {
        Some(self.refresh())
    }

    fn share_facet_memory(&mut self, memory: &super::facets::Shared) {
        self.facets.share(memory);
    }

    fn subject(&self) -> Subject<'_> {
        let Some(row) = self.chosen() else {
            return Subject::default();
        };
        Subject {
            pr: match row.pr {
                PrLink::Pr(number) => Some(PrAt::Number(&row.repo, number)),
                PrLink::None | PrLink::Unknown => None,
            },
            author: match &row.pr_facts {
                Some(f) => f.author_login.as_deref(),
                None => row.author_login.as_deref(),
            },
            landed: Some(row),
            ..Subject::default()
        }
    }

    /// `C` is the landing's runs on a red one or one with no PR: the
    /// view's own.
    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        let now = self.now_ms.get();
        match self.chosen() {
            Some(r) if c_opens_runs(r, now) => &[(DIFF, Goal::Diff), (XRAY, Goal::Xray)],
            _ => VERBS,
        }
    }

    fn keymap(&self) -> &'static [Entry] {
        if self.on_health() {
            return HEALTH_KEYS;
        }
        let now = self.now_ms.get();
        match self.chosen() {
            Some(r) if opens_runs(r) => NO_PR_KEYS,
            Some(r) if c_opens_runs(r, now) => RED_PR_KEYS,
            _ => KEYS,
        }
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        if self.on_health() {
            match (index, key.code) {
                (MOVE | ENDS | PAGE, code) => {
                    let at = self.health.moved(code, self.checks().len(), check_row);
                    self.go_check(at);
                    return Action::Consumed;
                }
                (OPEN, _) => return self.check_landings(),
                _ => {}
            }
        }
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => self.move_by(code),
            (OPEN, _) => return self.find(Goal::Pr),
            (DIFF, _) => return self.find(Goal::Diff),
            (CHECKS, _) => return self.find(Goal::Checks),
            (XRAY, _) => return self.find(Goal::Xray),
            (ISSUE, _) => {
                if self.chosen().is_none() {
                    return Action::Consumed;
                }
                self.note = Some(Message::info(crate::keys::I_GOES));
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                let items = row
                    .closes
                    .iter()
                    .map(|(repo, n)| super::issue::Closes::new(repo, *n, None, &row.repo))
                    .collect();
                return match super::issue::IssuePicker::open(items) {
                    Ok(action) => action,
                    Err(picker) => {
                        self.issue_picker = Some(picker);
                        Action::Consumed
                    }
                };
            }
            // New data comes back through `on_events_changed`.
            (SYNC, _) => {
                self.preview.retry();
                let feed = self.feed.as_ref();
                let asked = feed.map_or(Default::default(), |f| f.asked);
                let repo = feed.and_then(|f| f.filter.repo.as_deref());
                return Action::Send(super::feed::sync(repo, asked));
            }
            // The PR, or the commit when it has none (NEX-70).
            (BROWSE, _) => {
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                return Action::Send(Command::Browse(match row.pr {
                    PrLink::Pr(number) => Page::Pr {
                        repo: row.repo.clone(),
                        number,
                        files: false,
                    },
                    PrLink::None | PrLink::Unknown => Page::Commit {
                        repo: row.repo.clone(),
                        oid: row.oid.clone(),
                    },
                }));
            }
            (FACETS, _) => self.facets.open(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            ),
            (OLDER, _) => {
                if self.feed.as_ref().is_some_and(|f| f.filter != self.filter) {
                    self.error = None;
                    return Action::Send(self.refresh());
                }
                if let Some(filter) = self.feed.as_ref().and_then(|f| self.filter.older(f.total)) {
                    self.filter = filter;
                    self.error = None;
                    return Action::Send(self.refresh());
                }
            }
            (NEXT_RED, code) => self.next_red(code == KeyCode::Char('N')),
            (PREVIEW, _) => {
                let (note, cmd) = super::preview::toggle(&self.pane, 'p');
                self.note = Some(note);
                return Action::Send(cmd);
            }
            (SCROLL_PREVIEW, code) => self.preview.scroll(code == KeyCode::Char('J')),
            (TAB, code) => {
                let n = TABS.len();
                let tab = match code {
                    KeyCode::Tab => (self.tab + 1) % n,
                    KeyCode::BackTab => (self.tab + n - 1) % n,
                    KeyCode::Char(d @ '1'..='9') => usize::from(d as u8 - b'1').min(n - 1),
                    _ => self.tab,
                };
                self.switch(tab);
            }
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.build(Gone::Place);
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        if let Update::Values(values) = event {
            self.values = values.clone();
        }
        match event {
            Update::Account { label, .. } => {
                self.me = Some(super::text::login_of(label).to_owned());
            }
            // Only the answer to this view's own request (NEX-149).
            Update::Landed(feed) if feed.filter == self.filter => {
                self.preview.refresh();
                if self.pinned.is_none() {
                    self.pinned = Some(feed.last_looked.clone());
                }
                self.note_changes(feed);
                let mut read = (**feed).clone();
                read.mark_followed(self.follows.as_ref());
                self.feed = Some(read);
                self.read_under = self.scope.clone();
                self.widest = Widest::of(feed, self.me.as_deref());
                let checks = self.checks();
                let widest = health::Widest::of(checks);
                // NEX-316: the Health cursor stays on its check.
                let at = self.health.placed(
                    Gone::Place,
                    checks.len(),
                    check_row,
                    |(repo, name, actions)| {
                        checks.iter().position(|c| {
                            c.name == *name && c.repo == *repo && c.actions == *actions
                        })
                    },
                );
                self.health_widest = widest;
                self.go_check(at);
                self.unsettled =
                    (feed.facts.as_ref()).map_or((0, false), |w| (w.unsettled, w.unsettled_cut));
                self.listed.clear();
                for r in feed.rows.iter().filter(|r| r.release == Release::NotYet) {
                    *self.listed.entry(r.repo.clone()).or_default() += 1;
                }
                self.error = None;
                self.build(Gone::Place);
            }
            Update::LandedFailed { filter, message } if *filter == self.filter => {
                self.error = Some(message.clone());
            }
            Update::Reading(r) => self.reading = r.feeds,
            // `is:followed` (NEX-438) of the rows on screen.
            Update::Followed(view) => {
                self.follows = gic_core::followed::Refs::of(view);
                let changed = (self.feed.as_mut())
                    .is_some_and(|feed| feed.mark_followed(self.follows.as_ref()));
                if !changed {
                    return;
                }
                self.build(Gone::Place);
            }
            Update::Scope(scope) => self.scope = scope.clone(),
            Update::PreviewRefresh { .. }
            | Update::PreviewNumber { .. }
            | Update::PreviewNumberFailed { .. }
            | Update::LandingRuns(_)
            | Update::LandingRunsFailed { .. } => self.preview.update(event),
            _ => {}
        }
        if self.facets.is_open()
            && (matches!(event, Update::Landed(feed) if feed.filter == self.filter)
                || matches!(event, Update::Followed(_)))
        {
            self.facets.refresh(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            );
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(picker) = &self.issue_picker {
            picker.render(frame, area, ctx);
        }
        if let Some(q) = self.query.as_ref().filter(|_| self.feed.is_some()) {
            let above = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            q.render_popup(frame, above, ctx.theme, &self.values);
        }
        self.facets.render(
            frame,
            area,
            ctx.theme,
            self.query.as_ref().map_or("", FilterLine::text),
        );
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width);
        let rows = usize::from((area.height / 3).max(1));
        let body = super::feed::header_lines(frame, area, self.header(ctx, cols, rows), ctx.theme);
        self.now_ms.set(ctx.now_ms);
        let Some(feed) = &self.feed else {
            return;
        };
        // The filter's row at the bottom (NEX-159): what it hides is
        // always counted.
        let body = match &self.query {
            // NEX-316: `/` filters landings, not the Health tab's checks.
            Some(q) if q.shown() && !self.on_health() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(
                    frame,
                    row,
                    ctx.theme,
                    &self.values,
                    (self.passing, feed.rows.len()),
                );
                body
            }
            _ => body,
        };
        // The preview takes the footer's place (founder,
        // 2026-11-05); without it, the footer shows.
        let (body, pane) = match (self.chosen(), self.chosen_check()) {
            (Some(row), _) if self.preview_on() => {
                let (list, pane) = super::preview::place(frame, body, ctx.theme);
                let top = self.preview_top(row, ctx, super::preview::Cols::of(pane.width));
                let key = Self::preview_key(row);
                self.preview.render_top(frame, pane, top, key.as_ref(), ctx);
                (list, true)
            }
            // NEX-316: a check's streaks, from the feed; nothing to read.
            (_, Some(check)) if self.preview_on() => {
                let (list, pane) = super::preview::place(frame, body, ctx.theme);
                let top = health::preview_top(
                    check,
                    feed.since_ms,
                    ctx,
                    super::preview::Cols::of(pane.width),
                );
                self.preview.render_top(frame, pane, top, None, ctx);
                (list, true)
            }
            _ => (body, false),
        };
        // The footer of a red commit (NEX-68), wrapped, at most half the
        // body; the list keeps the rest.
        let cols = usize::from(body.width.max(1));
        let foot: Vec<Line<'static>> = if pane {
            Vec::new()
        } else if self.on_health() {
            self.chosen_check()
                .map(|c| health::footer(c, feed.since_ms, ctx))
                .unwrap_or_default()
                .iter()
                .flat_map(|l| wrap_indented(l, cols))
                .collect()
        } else {
            self.footer(ctx, cols)
                .iter()
                .flat_map(|l| wrap_indented(l, cols))
                .collect()
        };
        let foot_h = if foot.is_empty() {
            0
        } else {
            (foot.len() + 1).min(usize::from(body.height) / 2)
        };
        let [body, foot_area] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::try_from(foot_h).unwrap_or(0)),
        ])
        .areas(body);
        if foot_h > 0 {
            let mut lines = vec![Line::styled(
                format!(" {}", ctx.theme.icons.rule.repeat(cols.saturating_sub(2))),
                ctx.theme.rule,
            )];
            lines.extend(foot.into_iter().take(foot_h - 1));
            frame.render_widget(Paragraph::new(lines), foot_area);
        }
        // The people hid every landing (NEX-320): the checks of the
        // branches still have their tab.
        let tabs = !feed.rows.is_empty() || feed.commits_outside > 0;
        // The quick filters over the rows (NEX-262).
        let [tab_row, body] =
            Layout::vertical([Constraint::Length(u16::from(tabs)), Constraint::Fill(1)])
                .areas(body);
        if tabs {
            frame.render_widget(
                crate::components::text::Row(self.tab_line(ctx, cols)),
                tab_row,
            );
        }
        if tabs && self.on_health() {
            self.render_health(frame, body, feed, ctx);
            return;
        }
        if feed.rows.is_empty() {
            // Repos not read yet, or a repo gic does not read (NEX-337).
            let unread = super::feed::Unread {
                repo: feed.filter.repo.as_deref(),
                asked: feed.asked,
                repos: feed.repos,
                unsynced: feed.unsynced,
                hidden: hidden(feed),
                then: "then what landed",
                newest: feed.last_landed_ms.map(|at| ago(ctx.now_ms, at)),
                any_repo: (":landed --repo owner/name", "shows what landed there"),
            };
            let partial = partial_empty(
                feed.unsynced > 0 || feed.synced_at_ms.is_none(),
                feed.failing > 0 || feed.problem.is_some(),
            );
            // When the last landing was, and the next step (NEX-340).
            let mut hints: Vec<form::Hint> = Vec::new();
            let mut quiet = "Nothing landed in this window".to_owned();
            if feed.filter.since == Since::LastLooked {
                // The next step from `--since last` (NEX-380, as activity).
                quiet = if feed.held {
                    "Nothing new in the scope".into()
                } else {
                    "Nothing new since you looked".into()
                };
                hints.push((":landed", "shows the last 24 hours"));
            } else if let Some(at) = feed.last_landed_ms {
                quiet.push_str(&format!(" · last landing {}", ago(ctx.now_ms, at)));
            } else if let Some(at) = feed.last_commit_ms {
                // #908: a quiet repo; the tip's commit time, not a push's.
                quiet.push_str(&format!(" · last commit {}", ago(ctx.now_ms, at)));
            }
            if self.available(OLDER) {
                hints.push(("m", "reads older landings"));
            }
            let lines = super::feed::empty(&unread, partial, quiet, &hints, &self.scope, ctx.theme);
            form::draw(frame, body, lines);
            return;
        }
        if self.rows.is_empty() {
            let t = ctx.theme;
            let query = self.query.as_ref().map_or("", FilterLine::text);
            let all: &[form::Hint] = if self.tab == 0 {
                &[]
            } else {
                &[("1", "shows all")]
            };
            let line = if query.trim().is_empty() {
                let text = format!("No landing in {} among the rows read", TABS[self.tab].0);
                form::says(&text, all, t)
            } else {
                form::no_match_here("landing", query, "", all, t)
            };
            form::draw(frame, body, vec![line]);
            return;
        }
        let t = ctx.theme;
        let c = Self::columns(cols, &self.widest, self.one_repo(), ctx.follows.is_some());
        // The column heads above the rows (NEX-262).
        let [head, body] =
            Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
        frame.render_widget(crate::components::text::Row(Self::heads(&c, t)), head);
        let height = usize::from(body.height);
        // A footer that just appeared can cover the chosen row: the
        // window keeps it in view.
        let window = self
            .list
            .window(height, self.rows.len(), |i| self.rows[i].kind(), |_| 1);
        let top = window.start;
        let lines: Vec<Line> = window
            .map(|at| (at, &self.rows[at]))
            .map(|(at, row)| match row {
                // Group names are faint (NEX-262, design.md).
                Row::Day(d) => Line::styled(
                    format!(
                        "{}{}",
                        " ".repeat(LEAD),
                        super::feed::day(*d, ctx.now_ms, &self.tz)
                    ),
                    t.head(),
                ),
                Row::Release(repo, tag) => self.release_head(feed, *repo, *tag, ctx, cols),
                Row::Commit(i) if at == self.list.at() => {
                    ctx.select_row(body, at - top);
                    let r = &feed.rows[*i];
                    let mut line = Self::commit_line(r, ctx, &self.tz, &c, &self.widest);
                    // The cursor in the first cell (NEX-254).
                    line.spans.insert(0, Span::styled(t.icons.cursor, t.accent));
                    if let Some(lead) = line.spans.get_mut(1) {
                        *lead = Span::raw(" ".repeat(LEAD - 1));
                    }
                    self.tinted(line.style(t.selected), r, t.selected.bg, ctx)
                }
                Row::Commit(i) => {
                    let r = &feed.rows[*i];
                    let mut line = Self::commit_line(r, ctx, &self.tz, &c, &self.widest);
                    // Changed by a read, not seen yet (NEX-255).
                    if self.marks.contains(&(r.repo.clone(), r.oid.clone())) {
                        line.spans.insert(0, Span::styled(t.icons.mark, t.new));
                        if let Some(lead) = line.spans.get_mut(1) {
                            *lead = Span::raw(" ".repeat(LEAD - 1));
                        }
                    }
                    self.tinted(line, r, None, ctx)
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        // Each commit's short ID links to it (NEX-84).
        for (row, y) in self
            .rows
            .iter()
            .skip(top)
            .take(height)
            .zip(body.y..body.bottom())
        {
            if let Row::Commit(i) = row {
                let c = &feed.rows[*i];
                ctx.link(
                    Rect {
                        y,
                        height: 1,
                        ..body
                    },
                    c.oid.chars().take(7).collect(),
                    Page::Commit {
                        repo: c.repo.clone(),
                        oid: c.oid.clone(),
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// NEX-283: from `ROOMY` the title gives its cells over `TITLE_CAP`
    /// to the columns, in order, up to their widest value; the rest is a
    /// margin. Below `ROOMY` nothing moves.
    #[test]
    fn a_title_shares_only_its_cells_over_the_cap() {
        let (mut title, mut a, mut b) = (TITLE_CAP + 10, 5, 5);
        share_title(ROOMY, &mut title, &mut [(&mut a, 8), (&mut b, 100)]);
        assert_eq!((title, a, b), (TITLE_CAP, 8, 12));

        let (mut title, mut a) = (TITLE_CAP + 10, 5);
        share_title(ROOMY, &mut title, &mut [(&mut a, 6)]);
        assert_eq!((title, a), (TITLE_CAP, 6), "the rest is a margin");

        let (mut title, mut a) = (TITLE_CAP - 1, 5);
        share_title(ROOMY, &mut title, &mut [(&mut a, 8)]);
        assert_eq!((title, a), (TITLE_CAP - 1, 5), "nothing to spare");

        let (mut title, mut a) = (TITLE_CAP + 10, 5);
        share_title(ROOMY - 1, &mut title, &mut [(&mut a, 8)]);
        assert_eq!((title, a), (TITLE_CAP + 10, 5), "below the threshold");
    }
}
