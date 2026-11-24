//! `:overlap` (NEX-173): the open PRs in my world that change the same
//! files, grouped by repo, base and shared files, with GitHub's conflict
//! state of each PR. Only the cache: the header says how old it is. PRs
//! whose files are not known come last: they may overlap. Enter opens a
//! PR; opening one whose files are not known reads them all.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use ngt_core::cache::PrSummary;
use ngt_core::filter::{OverlapPr, Query};
use ngt_core::overlap::{Map, Why};
use ngt_core::session::{Command, Update};
use ngt_core::web::Page;
use ngt_proto::Mergeable;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::filter_line::{self, FilterLine};
use super::landed::{TITLE_CAP, row_cells, title_before_note};
use super::status::{Fresh, NOT_KNOWN, count as plural};
use super::text::{clean, fit, fit_middle, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::Action;
use crate::event::AppEvent;
use crate::format::{AGO_W, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};

pub const NAME: &str = "overlap";

const KEYS: &[Entry] = &[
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
        label: "open",
        priority: 1,
        group: Group::Navigate,
        short: "open",
    },
    Entry {
        keys: &[
            Key::char('g'),
            Key::plain(KeyCode::Home),
            Key::char('G'),
            Key::plain(KeyCode::End),
        ],
        hint: "g/G",
        label: "first/last",
        priority: HELP_ONLY,
        group: Group::Navigate,
        short: "ends",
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
        keys: &[Key::char('r')],
        hint: "r",
        // Every section, as the map reads them all (founder, 2026-11-02,
        // NEX-278).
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
    crate::keys::COPY,
    // NEX-289: a PR's diff and checks, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // The preview, as the list's (founder, 2026-11-05).
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    // NEX-389: the list's `/`, with the PR fields; a plain word also finds
    // a shared file.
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
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const ENDS: usize = 2;
const PAGE: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const DIFF: usize = 7;
const CHECKS: usize = 8;
const PREVIEW: usize = 9;
const SCROLL_PREVIEW: usize = 10;
const FILTER: usize = 11;
const CLEAR: usize = 12;

/// The author's cells in a PR row.
const AUTHOR_CELLS: usize = 16;
/// A PR row's cells from `ROOMY` on (NEX-283): the lead and a number of
/// 6 digits, the title, its note (24 cells hold `· 100 of 412 files
/// read`), the author and the age.
const ROW_MOST: usize = 4 + 7 + 2 + TITLE_CAP + 24 + 2 + AUTHOR_CELLS + 2 + AGO_W + 1;

/// Shared files shown under a group; the rest are counted.
const PATHS_SHOWN: usize = 3;
/// The other PRs of a group the preview names; the rest are counted.
const OTHERS_SHOWN: usize = 3;

/// One row of the view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A group's repo, base and how many files it shares.
    Group(usize),
    /// A PR of a group: (group, member).
    Member(usize, usize),
    /// A group's shared files.
    Paths(usize),
    Blank,
    /// No group: why.
    NoGroup,
    /// The filter hides every PR.
    NoMatch,
    /// The heading of the PRs whose files are not known.
    NotKnownHead,
    NotKnown(usize),
}

pub struct OverlapView {
    /// `--repo`: only this repo.
    repo: Option<String>,
    map: Option<Arc<Map>>,
    error: Option<String>,
    /// A section syncs now (NEX-157).
    syncing: bool,
    /// The scope (NEX-321): the session reads the map under it.
    scope: ngt_core::scope::Active,
    /// Every row, built once per map; only the rows on screen are drawn.
    rows: Vec<Row>,
    /// The rows that hold a PR, in order: the cursor moves over these.
    items: Vec<usize>,
    /// The chosen item, and the first row drawn.
    sel: usize,
    top: Cell<usize>,
    /// Rows on screen less one, from the last draw: a page (NEX-231).
    page: Cell<usize>,
    /// The time of the last frame: `ci:` and `review:` read the state
    /// as of it (NEX-75).
    now_ms: Cell<i64>,
    /// The first read on its way (NEX-259).
    wait: super::status::Wait,
    /// The map's PRs in some group, and the files its groups share
    /// (NEX-291): counted once per map, not at each frame.
    counts: (usize, usize),
    /// The chosen PR's preview beside the rows, from 120x30 (founder,
    /// 2026-11-05).
    pane: super::preview::Pane,
    /// The `/` filter (NEX-389), and the PRs that pass it of all.
    query: Option<FilterLine<OverlapPr<'static>>>,
    passing: (usize, usize),
    /// Each group's shared files in lower case, for `/`: made once per
    /// map.
    lower: Vec<Vec<String>>,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: Arc<ngt_core::complete::Values>,
}

impl OverlapView {
    pub fn new(repo: Option<String>) -> Self {
        Self {
            repo,
            map: None,
            error: None,
            syncing: false,
            scope: ngt_core::scope::Active::Off,
            rows: Vec::new(),
            items: Vec::new(),
            sel: 0,
            top: Cell::new(0),
            page: Cell::new(20),
            now_ms: Cell::new(0),
            wait: super::status::Wait::default(),
            counts: (0, 0),
            pane: super::preview::Pane::default(),
            query: None,
            passing: (0, 0),
            lower: Vec::new(),
            values: Arc::default(),
        }
    }

    /// The chosen item's row: a group's PR, or one not known.
    fn chosen_row(&self) -> Option<Row> {
        self.items
            .get(self.sel)
            .and_then(|r| self.rows.get(*r))
            .copied()
    }

    /// The preview's top block (founder, 2026-11-05): the overlap facts
    /// of `row`, at `cols`: GitHub's conflict state, the other PRs of
    /// its group and the files they share; for a PR not known, why.
    /// Below it, the PR.
    fn preview_top(&self, row: Row, ctx: &Ctx<'_>, cols: usize) -> super::preview::Top {
        use super::preview::{Top, fact};
        let t = ctx.theme;
        let (Some(map), Some(pr)) = (&self.map, self.chosen()) else {
            return Top::default();
        };
        let mut lines = super::preview::ref_line(pr, ctx, cols);
        lines.push(Line::raw(""));
        let (base, files_at) = match row {
            Row::Member(g, m) => (
                Some(map.groups[g].base.as_str()),
                Some(map.groups[g].prs[m].files_at_ms),
            ),
            Row::NotKnown(i) => (map.not_known[i].base.as_deref(), None),
            _ => (None, None),
        };
        // GitHub's own state against the base, in the PR view's words:
        // ngt does not guess one between two PRs. The stored detail
        // answers when the row holds none.
        let onto = base.map_or_else(|| "its base".to_owned(), clean);
        let mergeable = ngt_core::merge::mergeable(pr, self.pane.detail_of(&pr.id));
        let (glyph, style, words) = match mergeable {
            None => (
                t.icons.unknown,
                t.muted,
                "not known (not read for this head yet)".to_owned(),
            ),
            Some((Mergeable::Unknown, _)) => (
                t.icons.unknown,
                t.muted,
                "GitHub is still checking for conflicts".to_owned(),
            ),
            Some((Mergeable::Conflicting, _)) => {
                (t.icons.conflict, t.alert, format!("conflicts with {onto}"))
            }
            Some((Mergeable::Mergeable, _)) => {
                (t.icons.ok, t.good, format!("no conflicts with {onto}"))
            }
        };
        let mut value = vec![Span::styled(glyph, style), Span::raw(format!(" {words}"))];
        if let Some((_, at)) = mergeable {
            value.push(Span::styled(format!(" · {}", ago(ctx.now_ms, at)), t.muted));
        }
        lines.extend(fact("Base", value, cols, t));
        match row {
            Row::Member(g, _) => {
                let group = &map.groups[g];
                let others: Vec<&PrSummary> = group
                    .prs
                    .iter()
                    .map(|m| &m.pr)
                    .filter(|p| p.id != pr.id)
                    .collect();
                for (i, other) in others.iter().take(OTHERS_SHOWN).enumerate() {
                    lines.extend(fact(
                        if i == 0 { "With" } else { "" },
                        vec![
                            Span::styled(format!("#{} ", other.pr_ref.number), t.body),
                            Span::styled(clean(&other.title), t.muted),
                        ],
                        cols,
                        t,
                    ));
                }
                if others.len() > OTHERS_SHOWN {
                    lines.extend(fact(
                        "",
                        vec![Span::styled(
                            format!("and {} more", others.len() - OTHERS_SHOWN),
                            t.muted,
                        )],
                        cols,
                        t,
                    ));
                }
                lines.extend(fact(
                    "Shared",
                    vec![Span::raw(match group.paths.len() {
                        1 => "1 file".to_owned(),
                        n => format!("{n} files"),
                    })],
                    cols,
                    t,
                ));
                for p in group.paths.iter().take(PATHS_SHOWN) {
                    lines.extend(fact("", vec![Span::styled(clean(p), t.muted)], cols, t));
                }
                if group.paths.len() > PATHS_SHOWN {
                    lines.extend(fact(
                        "",
                        vec![Span::styled(
                            format!("and {} more", group.paths.len() - PATHS_SHOWN),
                            t.muted,
                        )],
                        cols,
                        t,
                    ));
                }
            }
            Row::NotKnown(i) => {
                let words = match map.not_known[i].why {
                    Why::NotRead => "not read yet".to_owned(),
                    Why::Cut { listed, total } => format!("{listed} of {total} files read"),
                    Why::NoBase => "base not known".to_owned(),
                };
                lines.extend(fact(
                    "Files",
                    vec![Span::styled(
                        format!("not known: {words} · it may overlap"),
                        t.warn,
                    )],
                    cols,
                    t,
                ));
            }
            _ => {}
        }
        if let Some(at) = files_at {
            lines.extend(super::preview::padded(
                &Line::styled(format!("files read {}", ago(ctx.now_ms, at)), t.faint),
                cols,
            ));
        }
        Top {
            title: None,
            lines,
            size: None,
            size_later: false,
        }
    }

    fn read(&self) -> Command {
        Command::Overlap(self.repo.clone())
    }

    /// A step of the `/` filter (NEX-389): the cursor stays on its PR
    /// while it shows.
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        let last = self.items.len().saturating_sub(1);
        match step {
            filter_line::Step::Changed => self.rebuild(),
            filter_line::Step::Cleared => {
                self.query = None;
                self.rebuild();
            }
            filter_line::Step::Move(KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            filter_line::Step::Move(_) => self.sel = (self.sel + 1).min(last),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    fn pr_at(&self, row: usize) -> Option<&PrSummary> {
        let map = self.map.as_ref()?;
        match self.rows.get(row)? {
            Row::Member(g, m) => Some(&map.groups[*g].prs[*m].pr),
            Row::NotKnown(i) => Some(&map.not_known[*i].pr),
            _ => None,
        }
    }

    fn chosen(&self) -> Option<&PrSummary> {
        self.items.get(self.sel).and_then(|r| self.pr_at(*r))
    }

    /// Lay out the same map's rows again: the cursor also keeps its
    /// group, as a PR can be in two (review of #557).
    fn rebuild(&mut self) {
        let before = self.chosen().map(|p| p.id.clone());
        let group = match self.chosen_row() {
            Some(Row::Member(g, _)) => Some(g),
            _ => None,
        };
        self.build(before, group);
    }

    /// Lay out the rows; keep the cursor on the PR `before`, in `group`
    /// when it is there.
    fn build(&mut self, before: Option<ngt_proto::PrId>, group: Option<usize>) {
        self.rows.clear();
        self.items.clear();
        let Some(map) = self.map.clone() else {
            return;
        };
        if map.groups.is_empty() {
            self.rows.extend([Row::NoGroup, Row::Blank]);
        }
        // The filter hides rows only: the header and the facts count the
        // whole map. A group or the heading shows with a PR that passes.
        let filter: Option<Query<OverlapPr<'_>>> = self
            .query
            .as_ref()
            .map(|q| q.applied().cast())
            .filter(|q| !q.is_empty());
        let now = self.now_ms.get();
        fn pass<'a>(f: Option<&Query<OverlapPr<'a>>>, row: &OverlapPr<'a>, now: i64) -> bool {
            f.is_none_or(|f| f.matches(row, now))
        }
        // One PR can be in two groups: count PRs, not rows.
        let mut shown = std::collections::HashSet::new();
        for (g, group) in map.groups.iter().enumerate() {
            let members: Vec<usize> = (0..group.prs.len())
                .filter(|&m| {
                    let row = OverlapPr {
                        pr: &group.prs[m].pr,
                        paths: &group.paths,
                        lower: &self.lower[g],
                    };
                    pass(filter.as_ref(), &row, now)
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            shown.extend(members.iter().map(|&m| &group.prs[m].pr.id));
            self.rows.push(Row::Group(g));
            for m in members {
                self.items.push(self.rows.len());
                self.rows.push(Row::Member(g, m));
            }
            self.rows.push(Row::Paths(g));
            self.rows.push(Row::Blank);
        }
        let not_known: Vec<usize> = (0..map.not_known.len())
            .filter(|&i| {
                let row = OverlapPr {
                    pr: &map.not_known[i].pr,
                    paths: &[],
                    lower: &[],
                };
                pass(filter.as_ref(), &row, now)
            })
            .collect();
        if !not_known.is_empty() {
            shown.extend(not_known.iter().map(|&i| &map.not_known[i].pr.id));
            self.rows.push(Row::NotKnownHead);
            for i in not_known {
                self.items.push(self.rows.len());
                self.rows.push(Row::NotKnown(i));
            }
        }
        // A PR whose files are not known is in no group.
        let all = self.counts.0 + map.not_known.len();
        let shown = shown.len();
        self.passing = (shown, all);
        if shown == 0 && all > 0 {
            self.rows.push(Row::NoMatch);
        }
        let at = |id: &ngt_proto::PrId, group: Option<usize>| {
            self.items.iter().position(|&r| {
                group.is_none_or(|g| matches!(self.rows[r], Row::Member(x, _) if x == g))
                    && self.pr_at(r).is_some_and(|p| p.id == *id)
            })
        };
        self.sel = before
            .and_then(|id| {
                group
                    .and_then(|g| at(&id, Some(g)))
                    .or_else(|| at(&id, None))
            })
            // A PR that is gone leaves the cursor in its place (NEX-257).
            .unwrap_or(self.sel)
            .min(self.items.len().saturating_sub(1));
    }

    fn header(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(map) = &self.map else {
            return vec![match &self.error {
                Some(e) => Line::styled(format!(" {} {}", t.icons.bad, clean(e)), t.alert),
                None => Line::styled(
                    self.wait
                        .label("the files of open PRs", t.icons.ellipsis, ctx.now_ms),
                    t.muted,
                ),
            }];
        };
        let scope = match &self.repo {
            Some(r) => clean(r),
            None => plural(map.repos as u64, "repo", "repos"),
        };
        let mut counts = format!(
            "{} · {} of {} overlap",
            plural(map.groups.len() as u64, "group", "groups"),
            self.counts.0,
            plural(map.prs as u64, "open PR", "open PRs"),
        );
        if !map.not_known.is_empty() {
            counts.push_str(&format!(", {} not known", map.not_known.len()));
        }
        let mut head = vec![
            Span::styled(" Overlap", t.title),
            Span::raw(format!(" in {scope} · ")),
            Span::raw(counts),
        ];
        let hidden = super::outside_scope(&self.scope, map.outside as u64, "open PR", "open PRs");
        if let Some(hidden) = hidden {
            head.push(Span::styled(format!(" · {hidden}"), t.muted));
        }
        let mut out = vec![Line::from(head)];
        // The rows stay: warn, as the list's banner (design.md); only a
        // map that cannot be read at all is in alert.
        for p in &map.problems {
            out.push(Line::styled(
                format!(" {} the last file read failed: {}", t.icons.error, clean(p)),
                t.warn,
            ));
        }
        if let Some(e) = &self.error {
            out.push(Line::styled(
                format!(" {} {} · showing what was read", t.icons.error, clean(e)),
                t.warn,
            ));
        }
        out
    }

    /// One PR: its conflict mark, number, title, author and age.
    fn pr_line(pr: &PrSummary, note: Option<String>, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let (mark, style) = match pr.details.as_ref().and_then(|d| d.mergeable) {
            Some((Mergeable::Conflicting, _)) => (t.icons.conflict, t.alert),
            Some((Mergeable::Mergeable, _)) => (" ", t.muted),
            Some((Mergeable::Unknown, _)) | None => (t.icons.unknown, t.muted),
        };
        let number = format!("#{}", pr.pr_ref.number);
        let draft = if pr.is_draft { "[draft] " } else { "" };
        let (author, author_style) =
            super::text::author_cell(pr.author_login.as_deref(), pr.author_kind, t);
        let age = ago(ctx.now_ms, pr.updated_at_ms);
        let note = note.unwrap_or_default();
        // Lead, mark, number and gaps, author (16 cells) and age (the
        // widest age, so the author column stays; NEX-288).
        let fixed = 2 + 1 + 1 + number.len() + 2 + 2 + AUTHOR_CELLS + 2 + AGO_W + 1;
        let title_w = row_cells(cols, ROW_MOST).saturating_sub(fixed + width(&note));
        Line::from(vec![
            Span::raw("  "),
            Span::styled(mark, style),
            Span::raw(" "),
            Span::styled(number, t.body),
            Span::raw("  "),
            Span::raw(title_before_note(
                &format!("{draft}{}", clean(&pr.title)),
                cols,
                title_w,
                t.icons.ellipsis,
            )),
            Span::styled(note, t.warn),
            Span::raw("  "),
            Span::styled(fit(&author, AUTHOR_CELLS, t.icons.ellipsis), author_style),
            Span::styled(format!("  {age}"), t.muted),
        ])
    }

    fn line(&self, row: Row, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let Some(map) = &self.map else {
            return Line::default();
        };
        match row {
            Row::Group(g) => {
                let group = &map.groups[g];
                // Over the glyphs, as landed's day heads (NEX-288).
                Line::from(vec![
                    Span::styled(format!("  {}", clean(&group.repo)), t.body),
                    Span::raw(format!(
                        " onto {} · {} change the same {}",
                        clean(&group.base),
                        plural(group.prs.len() as u64, "PR", "PRs"),
                        match group.paths.len() {
                            1 => "file".to_owned(),
                            n => format!("{n} files"),
                        },
                    )),
                ])
            }
            Row::Member(g, m) => Self::pr_line(&map.groups[g].prs[m].pr, None, cols, ctx),
            Row::Paths(g) => {
                let group = &map.groups[g];
                // As many whole paths as fit, then how many more; the
                // first is cut in the middle when it alone is too long.
                let lead = 4;
                let room = cols.saturating_sub(lead);
                let mut shown: Vec<String> = Vec::new();
                let mut used = 0;
                for (i, p) in group.paths.iter().take(PATHS_SHOWN).enumerate() {
                    let p = clean(p);
                    let rest = group.paths.len() - i - 1;
                    let tail = if rest > 0 {
                        format!(" and {rest} more").len()
                    } else {
                        0
                    };
                    let sep = if shown.is_empty() { 0 } else { 2 };
                    if used + sep + width(&p) + tail <= room {
                        used += sep + width(&p);
                        shown.push(p);
                    } else if shown.is_empty() {
                        shown.push(fit_middle(
                            &p,
                            room.saturating_sub(tail).max(8),
                            t.icons.ellipsis,
                        ));
                        break;
                    } else {
                        break;
                    }
                }
                let more = group.paths.len() - shown.len();
                let mut text = format!("{}{}", " ".repeat(lead), shown.join(", "));
                if more > 0 {
                    text.push_str(&format!(" and {more} more"));
                }
                Line::styled(fit(&text, cols, t.icons.ellipsis), t.muted)
            }
            Row::Blank => Line::default(),
            Row::NoMatch => Line::styled(
                format!(
                    "   No PR matches /{}. Esc clears the filter.",
                    clean(self.query.as_ref().map_or("", FilterLine::text))
                ),
                t.muted,
            ),
            Row::NoGroup => Line::styled(
                match (map.prs, map.not_known.len()) {
                    (0, _) => "   No open PR in your sections. r reads again.",
                    (_, 0) => "   No two open PRs on one base change the same file.",
                    _ => {
                        "   No two open PRs whose files are known change the same file. \
                         r reads again."
                    }
                },
                t.muted,
            ),
            // A group head in faint capitals, its count and why after it.
            Row::NotKnownHead => Line::from(vec![
                Span::styled("  NOT KNOWN", t.faint),
                Span::styled(format!("  {}", map.not_known.len()), t.warn),
                Span::styled(
                    format!(
                        " · files not read, or more than {} · they may overlap",
                        ngt_core::files::FIRST_PAGE
                    ),
                    t.muted,
                ),
            ]),
            Row::NotKnown(i) => {
                let n = &map.not_known[i];
                let note = match n.why {
                    Why::NotRead => " · not read yet".to_owned(),
                    Why::Cut { listed, total } => format!(" · {listed} of {total} files read"),
                    Why::NoBase => " · base not known".to_owned(),
                };
                Self::pr_line(&n.pr, Some(note), cols, ctx)
            }
        }
    }
}

impl Component for OverlapView {
    /// The first read on its way: its wait label's next step (NEX-259);
    /// the preview's wait label, and the end of its dwell.
    fn next_frame_ms(&self, now_ms: i64, _theme: &crate::theme::Theme) -> Option<i64> {
        let first = (self.map.is_none() && self.error.is_none())
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten();
        let preview = self
            .pane
            .next_frame_ms(self.chosen().map(super::preview::Below::Row), now_ms);
        first.into_iter().chain(preview).min()
    }

    fn take_message(&mut self) -> Option<super::status::Message> {
        self.pane.take_note()
    }

    /// The chosen PR from the cache, when the preview shows (founder,
    /// 2026-11-05).
    fn wants_preview(&mut self) -> Option<Command> {
        let want = self.chosen().map(|p| super::preview::Below::Row(p).want());
        self.pane.wants(want)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again.
    fn came_back(&mut self) {
        self.pane.came_back();
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane.share(pane);
    }

    fn name(&self) -> &'static str {
        NAME
    }

    /// NEX-291: how many open PRs overlap, in how many groups, on how
    /// many files. PRs whose files are not known may overlap: `?`.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let Some(map) = &self.map else {
            return ["overlap", "groups", "files"]
                .map(|l| Fact::new(l, NOT_KNOWN))
                .to_vec();
        };
        let (overlapping, files) = self.counts;
        let mut overlap = format!("{overlapping} of {}", plural(map.prs as u64, "PR", "PRs"));
        if !map.not_known.is_empty() {
            overlap.push_str(&format!(", {} ?", map.not_known.len()));
        }
        vec![
            Fact::new("overlap", overlap),
            Fact::new("groups", map.groups.len().to_string()),
            Fact::new("files", format!("{files} shared")),
        ]
    }

    fn crumb(&self) -> Option<super::Crumb> {
        let crumb = super::Crumb::new("overlap");
        Some(match &self.repo {
            Some(r) => crumb.with(clean(r)),
            None => crumb,
        })
    }

    fn view_key(&self) -> Option<String> {
        Some(match &self.repo {
            Some(r) => format!("overlap {r}"),
            None => "overlap".into(),
        })
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        self.chosen()
    }

    fn reopen(&self) -> Option<Command> {
        Some(self.read())
    }

    fn on_section_changed(&self) -> Option<Command> {
        Some(self.read())
    }

    fn on_scope_changed(&self) -> Option<Command> {
        Some(self.read())
    }

    /// `--repo` names one repo, read whatever the scope (NEX-321).
    fn outside_scope(&self, scope: &ngt_core::scope::Scope) -> bool {
        self.repo.as_deref().is_some_and(|r| !scope.holds(r))
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn typing_hints(&self) -> Option<&'static [Entry]> {
        self.query
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.query.as_ref().is_some_and(FilterLine::editing)
    }

    fn handle_key(&mut self, key: crossterm::event::KeyEvent) -> Action {
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.key(key, &self.values);
                self.filter_step(step)
            }
            None => crate::keys::dispatch(self, key),
        }
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        match self.query.as_mut().filter(|q| q.editing()) {
            Some(q) => {
                let step = q.paste(text);
                self.filter_step(step)
            }
            None => Action::None,
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(q) = self.query.as_ref().filter(|_| self.map.is_some()) {
            let above = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            q.render_popup(frame, above, ctx.theme, &self.values);
        }
    }

    fn available(&self, index: usize) -> bool {
        match index {
            SYNC => true,
            FILTER => self.map.is_some(),
            CLEAR => self.query.is_some(),
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.pane.on() && self.chosen().is_some(),
            _ => self.chosen().is_some(),
        }
    }

    /// As old as the oldest PR row it groups (NEX-157): heads and states
    /// come from the section syncs.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let failed = if self.error.is_some() {
            Some(super::status::READ_FAILED)
        } else if self.map.as_ref().is_some_and(|m| !m.problems.is_empty()) {
            Some(super::status::SYNC_FAILED)
        } else {
            None
        };
        Fresh {
            at_ms: self.map.as_ref().and_then(|m| m.oldest_row_ms),
            reading: self.syncing,
            connecting: false,
            failed,
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        let last = self.items.len().saturating_sub(1);
        match (index, key.code) {
            (MOVE, KeyCode::Char('k') | KeyCode::Up) => self.sel = self.sel.saturating_sub(1),
            (MOVE, _) => self.sel = (self.sel + 1).min(last),
            (ENDS, KeyCode::Char('g') | KeyCode::Home) => self.sel = 0,
            (ENDS, _) => self.sel = last,
            (PAGE, KeyCode::PageUp) => self.sel = self.sel.saturating_sub(self.page.get()),
            (PAGE, _) => self.sel = (self.sel + self.page.get()).min(last),
            (OPEN, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |p| Action::Open(Box::new(p.clone())));
            }
            (DIFF, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |p| Action::Diff(Box::new(p.clone())));
            }
            (CHECKS, _) => {
                return self
                    .chosen()
                    .map_or(Action::Consumed, |p| Action::Ci(Box::new(p.clone())));
            }
            (SYNC, _) => return Action::Send(Command::SyncSections),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.rebuild();
            }
            (PREVIEW, _) => return Action::Send(self.pane.toggle('p')),
            (SCROLL_PREVIEW, code) => self.pane.scroll(code == KeyCode::Char('J')),
            (BROWSE, _) => {
                return self.chosen().map_or(Action::Consumed, |p| {
                    Action::Send(Command::Browse(Page::Pr {
                        repo: p.pr_ref.full_name.clone(),
                        number: p.pr_ref.number,
                        files: true,
                    }))
                });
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
            Update::Overlap(map) => {
                // The rows index the map on screen: read the chosen PR
                // before it changes.
                let before = self.chosen().map(|p| p.id.clone());
                self.map = Some(Arc::clone(map));
                self.error = None;
                // Once per map, not on each key of `/` (NEX-389).
                let files: std::collections::HashSet<(&str, &str)> = map
                    .groups
                    .iter()
                    .flat_map(|g| g.paths.iter().map(|p| (g.repo.as_str(), p.as_str())))
                    .collect();
                self.counts = (map.overlapping(), files.len());
                self.lower = map
                    .groups
                    .iter()
                    .map(|g| g.paths.iter().map(|p| p.to_lowercase()).collect())
                    .collect();
                self.build(before, None);
            }
            Update::OverlapFailed(e) => self.error = Some(e.clone()),
            Update::Syncing(on) => self.syncing = *on,
            Update::Scope(scope) => self.scope = scope.clone(),
            _ => {}
        }
        self.pane.update(event);
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(ctx)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        if self.map.is_none() {
            return;
        }
        let t = ctx.theme;
        self.now_ms.set(ctx.now_ms);
        // The filter's row at the bottom, as the lists' (NEX-159): what it
        // hides is always counted.
        let body = match &self.query {
            Some(q) if q.shown() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(frame, row, t, &self.values, self.passing);
                body
            }
            _ => body,
        };
        // The preview beside the rows (founder, 2026-11-05).
        let body = match (self.chosen_row(), self.chosen()) {
            (Some(row), Some(pr)) if self.pane.on() => self.pane.render(
                frame,
                body,
                |w| self.preview_top(row, ctx, w),
                super::preview::Below::Row(pr),
                ctx,
            ),
            _ => body,
        };
        let cols = usize::from(body.width.max(1));
        let height = usize::from(body.height);
        self.page.set(height.saturating_sub(1).max(1));
        if height == 0 || self.rows.is_empty() {
            return;
        }
        // Keep the chosen row on screen, with its group's heading when it
        // is the group's first PR; only the rows on screen are drawn.
        let chosen = self.items.get(self.sel).copied();
        let mut top_row = self.top.get().min(self.rows.len() - 1);
        if let Some(c) = chosen {
            if c < top_row {
                top_row = c;
                if top_row > 0
                    && matches!(self.rows[top_row - 1], Row::Group(_) | Row::NotKnownHead)
                {
                    top_row -= 1;
                }
            } else if c >= top_row + height {
                top_row = c + 1 - height;
            }
        }
        self.top.set(top_row);
        let end = (top_row + height).min(self.rows.len());
        let lines: Vec<Line<'static>> = (top_row..end)
            .map(|i| {
                let mut line = self.line(self.rows[i], cols, ctx);
                if Some(i) == chosen {
                    // The cursor in the accent in the first cell, as in the
                    // list (NEX-259, NEX-288).
                    if let Some(lead) = line.spans.first_mut().filter(|s| s.content == "  ") {
                        *lead = Span::styled(format!("{} ", t.icons.cursor), t.accent);
                    }
                    line.style(t.selected)
                } else {
                    line
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), body);
        if let Some(c) = chosen {
            ctx.select_row(body, c - top_row);
        }
    }
}
