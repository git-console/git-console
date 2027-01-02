//! `:ci` alone (NEX-31, NEX-162): what is red in my work, whatever
//! section is on screen. Three parts: my open PRs whose CI fails, runs or
//! waits for approval (failing first), each with the checks that fail or
//! run as its last detail read them; the default branches of my world
//! that are red now, with since when; my PRs in a merge queue, with their
//! place. One fixed board, no section filter (NEX-162: the founder left
//! it open; a filter brought back the "depends on where I open it"
//! confusion). Only the cache: `r` reads it again, and `:next`'s searches
//! and my world's sync keep it fresh in the background. Enter opens a
//! PR, or a branch's red commit in `:landed`; `C` a PR's checks.

use std::cell::Cell;
use std::sync::Arc;

use crossterm::event::KeyCode;
use gic_core::cache::CheckRecord;
use gic_core::changes::Change;
use gic_core::checks::Outcome;
use gic_core::checks::Runs;
use gic_core::ci::{
    BoardRow, BranchRow, CiBoard, CiNow, QueueRow, QuietBranch, RedSince, Unfinished,
};
use gic_core::filter::{BoardItem, Query, QuietItem};
use gic_core::landed::PrLink;
use gic_core::records::CheckCounts;
use gic_core::scope::People;
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use gic_proto::CiState;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::checks;
use super::columns::{self, Col, Grid, Repos};
use super::facets;
use super::filter_line::{self, FilterLine};
use super::landed::{REPO_W, WIDE};
use super::rows::{Gone, Kind, Rows};
use super::status::{Fresh, Message, NOT_KNOWN, count as plural, filter_fact, mains};
use super::text::{cell, clean, width, wrap_indented};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{AGO_W, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

pub const NAME: &str = "CI board";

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
        // From GitHub: my PRs with `:next`'s searches, and the default
        // branches (founder, 2026-11-02, NEX-278).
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
    // NEX-159: the list's `/`, with `kind:` and `ci:`.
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
    crate::keys::COPY,
    // NEX-441 (founder, 2026-11-24): the lists' keys. Enter opens the PR
    // (or a branch's commit), `C` the checks, `p` the preview.
    crate::keys::CHECKS,
    // NEX-289: a PR's diff, as in the list.
    crate::keys::DIFF,
    // The preview's scroll, as the list's (founder, 2026-11-05).
    crate::keys::SCROLL_PREVIEW,
    crate::keys::PREVIEW,
    crate::keys::ROW_XRAY,
    // The preview's key before NEX-441, for one release.
    Entry {
        keys: &[Key::char('P')],
        hint: "P",
        label: "preview: p from the next release on",
        priority: crate::keys::HELP_ONLY,
        group: Group::View,
        short: "preview",
    },
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const ENDS: usize = 2;
const PAGE: usize = 3;
const SYNC: usize = 4;
const BROWSE: usize = 5;
const FILTER: usize = 6;
const CLEAR: usize = 7;
const FACETS: usize = 8;
const CHECKS: usize = 10;
const DIFF: usize = 11;
const SCROLL_PREVIEW: usize = 12;
const PREVIEW: usize = 13;
const XRAY: usize = 14;
const OLD_PREVIEW: usize = 15;

/// Free the board before on its own thread. The view holds the
/// last reference, and at the list limit the free alone took 3 of the 5 ms
/// of an arrival. With no thread to have, it is freed here.
fn free_off_the_loop(old: Option<Arc<CiBoard>>) {
    if let Some(old) = old {
        let free = std::thread::Builder::new().name("free-board".into());
        let _ = free.spawn(move || drop(old));
    }
}

/// My PRs were read once: a first sync that failed read none.
fn mine_read(b: &CiBoard) -> bool {
    let sync = b.mine_sync.as_ref();
    sync.is_some_and(|s| s.last_synced_at_ms.is_some())
}

/// Checks shown under one PR; the rest are counted.
const CHECKS_SHOWN: usize = 5;

/// The cursor's cell, the item's glyph and a space before the first
/// column (NEX-288).
const LEAD: usize = 3;

/// STATE gives its cells over this many to a short title, after the repo
/// gave its own.
const STATE_MIN: usize = 16;

/// In STATE, a PR's word with its gap, then the cells of its checks'
/// counts: `✗ 12 ◉ 3 ✓ 120` and a little more.
const STATE_WORD: usize = 9;
const COUNTS: usize = 17;
/// The age of the counts' read after them: ` (11mo ago)`.
const COUNTS_AGE: usize = AGO_W + 3;

/// What each kind of item's time is, in WHEN or in its part's head.
const UPDATED: &str = "updated";
const LANDED: &str = "landed";
const READ: &str = "read";

/// The repo gives its cells over this many to a short title (founder,
/// 2026-11-04).
const REPO_NARROW: usize = 10;

/// The most cells of STATE before the title has cells to spare.
const STATE_CAP: usize = 40;

/// The widest value of each column, measured from the board's items when
/// a board arrives (NEX-288): never in `render`.
#[derive(Debug, Clone, Default)]
struct Widths {
    repos: Repos,
    refs: usize,
    state: usize,
    when: usize,
    /// A PR has checks for its head: their counts go after its state.
    counts: bool,
}

/// Cells of each column of an item's line; 0: not shown. One grid for
/// the three parts, so titles line up (NEX-288).
#[derive(Debug, Clone, Copy)]
struct Columns {
    repo: usize,
    refs: usize,
    title: usize,
    state: usize,
    when: usize,
    /// WHEN holds bare ages; the part heads say what the time is.
    bare: bool,
}

impl Columns {
    /// The widest values (`columns::fit`). REPO gives its cells first
    /// (founder, 2026-11-04), then STATE; the repo, then the time drop. The PR's number or
    /// the commit never gives way. Below `WIDE` (founder, 2026-11-04)
    /// WHEN holds bare ages, so the title gets the room. The counts of a
    /// PR's checks come last: STATE grows for them only where the title
    /// reads well without a cell of another column (founder, 2026-12-10).
    fn new(cols: usize, w: &Widths) -> Self {
        let bare = cols < WIDE;
        let when = match w.when {
            0 => 0,
            _ if bare => AGO_W,
            n => n,
        };
        let grid = |state: usize| {
            columns::fit(
                cols,
                cols,
                LEAD,
                [
                    Col::new(w.repos.widest(), "REPO".len(), REPO_W)
                        .shrinks(REPO_NARROW)
                        .least(),
                    Col::new(state, "STATE".len(), STATE_CAP)
                        .shrinks(STATE_MIN)
                        .last(),
                    // The last one ends the row.
                    Col::new(when, "WHEN".len(), when).gap(1).least(),
                    Col::new(w.refs, "REF".len(), w.refs),
                ],
            )
        };
        let mut placed = grid(w.state);
        // With room for the counts' age, else for the counts of a new read.
        for counts in [COUNTS + COUNTS_AGE, COUNTS] {
            let state = STATE_WORD + counts;
            if !w.counts || w.state >= state {
                break;
            }
            let wide = grid(state);
            let others = |g: &Grid<4>| (g.cols[0], g.cols[2], g.cols[3]);
            if wide.title >= columns::TITLE_GOOD
                && wide.cols[1] == state + columns::GAP
                && others(&wide) == others(&placed)
            {
                placed = wide;
                break;
            }
        }
        let Grid {
            title,
            cols: [repo, state, when, refs],
        } = placed;
        Self {
            repo,
            refs,
            title,
            state,
            when,
            bare,
        }
    }

    /// The column heads, faint, as landed's.
    fn heads(&self, t: &crate::theme::Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = " ".repeat(LEAD);
        for (w, name) in [
            (self.repo, "REPO"),
            (self.refs, "REF"),
            (self.title, "TITLE"),
            (self.state, "STATE"),
            (self.when, "WHEN"),
        ] {
            if w > 0 {
                text.push_str(&cell(name, w, ell));
            }
        }
        Line::styled(text, t.faint)
    }

    /// The cells for the counts after a PR's state; 0: none. A narrow
    /// row loses them first, on every row of the board.
    fn counts(&self) -> usize {
        let room = self.state.saturating_sub(columns::GAP + STATE_WORD);
        if room >= COUNTS { room } else { 0 }
    }

    /// An item's line: the glyph, then its values in the columns. The
    /// first span is the cursor's cell. `state`: its words, and for a PR
    /// the counts of its checks, at most `counts` cells.
    fn line(
        &self,
        mark: (&'static str, Style),
        (repos, repo): (&Repos, &str),
        [refs, title]: [&str; 2],
        (state, tone, counts): (String, Style, Vec<Span<'static>>),
        when: (&str, String),
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let (verb, age) = when;
        let mut spans = vec![Span::raw(" "), Span::styled(mark.0, mark.1), Span::raw(" ")];
        if self.repo > 0 {
            let repo = repos.cell(repo, self.repo - 1, ell);
            spans.push(Span::styled(format!("{repo} "), t.muted));
        }
        if self.refs > 0 {
            spans.push(Span::styled(cell(refs, self.refs, ell), t.muted));
        }
        if self.title > 0 {
            spans.push(Span::raw(cell(title, self.title, ell)));
        }
        if self.state > 0 && counts.is_empty() {
            spans.push(Span::styled(cell(&state, self.state, ell), tone));
        } else if self.state > 0 {
            let used: usize = counts.iter().map(super::text::span_width).sum();
            let blank = self.state.saturating_sub(STATE_WORD + used);
            spans.push(Span::styled(cell(&state, STATE_WORD, ell), tone));
            spans.extend(counts);
            spans.push(Span::raw(" ".repeat(blank)));
        }
        if self.when > 0 {
            let text = if self.bare {
                age
            } else {
                format!("{verb} {age}")
            };
            spans.push(Span::styled(cell(&text, self.when, ell), t.muted));
        }
        Line::from(spans)
    }
}

/// One row of the board: a part's heading, what a part says when it has
/// nothing, or an item the cursor can be on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Heading(Part),
    Empty(Part),
    /// The part has items, and the filter hides them all: how many.
    Hidden(Part, usize),
    /// A default branch with no landing in reach (#908): why its CI is
    /// not known. A line, not an item.
    Quiet(usize),
    /// The quiet branches the filter passes after the first
    /// `QUIET_LINES`: how many.
    QuietMore(usize),
    Mine(usize),
    Red(usize),
    Retried(usize),
    Queue(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Mine,
    Branches,
    Queue,
}

impl Row {
    fn item(self) -> bool {
        self.kind() == Kind::Item
    }

    fn kind(self) -> Kind {
        match self {
            Row::Heading(_) => Kind::Head,
            Row::Empty(_) | Row::Hidden(..) | Row::Quiet(_) | Row::QuietMore(_) => Kind::Text,
            Row::Mine(_) | Row::Red(_) | Row::Retried(_) | Row::Queue(_) => Kind::Item,
        }
    }
}

/// The quiet branches the board names one by one (#908); one line counts
/// the rest, so a world of many quiet repos does not push the merge
/// queue down.
const QUIET_LINES: usize = 5;

/// The item the cursor is on, to keep it there when the board changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Kept {
    Pr(gic_proto::PrId, bool),
    Branch(String),
}

/// Its `Component::view_key`.
pub const VIEW_KEY: &str = "ci";

pub struct CiBoardView {
    board: Option<Arc<CiBoard>>,
    rows: Vec<Row>,
    error: Option<String>,
    /// `:next`'s searches or my world's sync run now (NEX-157).
    next_syncing: bool,
    feeds_reading: bool,
    /// The chosen item and the scroll (NEX-441).
    list: Rows<Kept>,
    /// The last draw's theme, time, width and header form: a page key
    /// counts the lines of the rows it skips as that draw did.
    drawn: Cell<Option<(crate::theme::Theme, i64, usize, bool)>>,
    /// The time of the last frame, for the landed view Enter opens and
    /// for `ci:` on a queued PR.
    now_ms: Cell<i64>,
    tz: TimeZone,
    /// The `/` filter (NEX-159), and the items that pass it of all.
    query: Option<FilterLine<BoardItem<'static>>>,
    facets: facets::Picker,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<gic_core::complete::Values>,
    /// The scope (NEX-321): the session reads the board under it.
    scope: gic_core::scope::Active,
    /// The scope the board on screen was read under.
    read_under: gic_core::scope::Active,
    passing: (usize, usize),
    /// Items a new read changed, not chosen yet, and their tints (NEX-259,
    /// founder 2026-11-02: the list's change marks, NEX-255).
    marks: std::collections::HashSet<Kept>,
    tints: std::collections::HashMap<Kept, (Change, Cell<Option<i64>>)>,
    /// The last known conflict answer of each PR's head (NEX-412).
    merges: gic_core::changes::Merges,
    /// The last read changed more items than `TINTS_AT_MOST`.
    burst: bool,
    /// The first read on its way (NEX-259).
    wait: super::status::Wait,
    /// The columns' widest values, from the last board (NEX-288).
    widths: Widths,
    /// The chosen item's preview beside the rows, from 120x30 (founder,
    /// 2026-11-05).
    pane: super::preview::Pane,
    /// What the last key says, before the pane's own note.
    note: Option<Message>,
    /// `p` said what it is now (NEX-441).
    told: bool,
    /// The rows prefetch reads (NEX-94, #460).
    prefetch: super::prefetch::Prefetch,
}

/// More changed items than this at once: no tints, a count (doc 39 §10).
const TINTS_AT_MOST: usize = 8;

impl CiBoardView {
    /// A key, before the chosen item counts as seen.
    fn key(&mut self, key: crossterm::event::KeyEvent) -> Action {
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

    /// What a new read changed (NEX-259): my PRs by the list's rules
    /// (`changes::of`), a PR new to a merge queue, and a default branch
    /// newly red, which escalates. Nothing on a first read.
    fn note_changes(&mut self, board: &CiBoard) {
        let Some(old) = &self.board else {
            self.merges.keep(board.mine.iter().map(|r| &r.pr));
            return;
        };
        // A read before its source had a whole sync is part of the first
        // load and marks nothing (NEX-278, H2): my PRs and the merge queue
        // wait for the author search, branches for every repo's landed
        // sync (until then a red repo may just be read for the first time).
        let mut changed: Vec<(Kept, Change)> = Vec::new();
        if old
            .mine_sync
            .as_ref()
            .is_some_and(|s| s.last_synced_at_ms.is_some())
        {
            changed.extend(
                gic_core::changes::of(
                    old.mine.iter().map(|r| &r.pr),
                    board.mine.iter().map(|r| &r.pr),
                    self.now_ms.get(),
                    &mut self.merges,
                )
                .into_iter()
                .map(|(id, c)| (Kept::Pr(id, false), c)),
            );
            changed.extend(
                board
                    .queue
                    .iter()
                    .filter(|q| !old.queue.iter().any(|o| o.pr.id == q.pr.id))
                    .map(|q| (Kept::Pr(q.pr.id.clone(), true), Change::Update)),
            );
        } else {
            // Not compared, but its answers stay known (NEX-412).
            self.merges.keep(board.mine.iter().map(|r| &r.pr));
        }
        if old.landed_synced_at_ms.is_some() {
            changed.extend(
                board
                    .red
                    .iter()
                    .filter(|r| !old.red.iter().any(|o| o.tip.repo == r.tip.repo))
                    .map(|r| (Kept::Branch(r.tip.repo.clone()), Change::Escalation)),
            );
        }
        let listed: std::collections::HashSet<Kept> = board
            .mine
            .iter()
            .map(|r| Kept::Pr(r.pr.id.clone(), false))
            .chain(board.queue.iter().map(|q| Kept::Pr(q.pr.id.clone(), true)))
            .chain(
                board
                    .red
                    .iter()
                    .chain(&board.retried)
                    .map(|r| Kept::Branch(r.tip.repo.clone())),
            )
            .collect();
        self.marks.retain(|k| listed.contains(k));
        self.tints.retain(|k, _| listed.contains(k));
        let tinted = changed.len() <= TINTS_AT_MOST;
        self.burst = !tinted || (self.burst && !self.marks.is_empty());
        for (key, change) in changed {
            if tinted {
                self.tints.insert(key.clone(), (change, Cell::new(None)));
            }
            self.marks.insert(key);
        }
    }

    /// The chosen item is seen: its mark goes (NEX-255).
    fn chosen_is_seen(&mut self) {
        if let Some(key) = self.list.key() {
            self.marks.remove(key);
            if self.marks.is_empty() {
                self.burst = false;
            }
        }
    }

    /// An item's tint now, from the first frame that draws it.
    fn tint_now(
        &self,
        key: &Kept,
        under: Option<ratatui::style::Color>,
        ctx: &Ctx<'_>,
    ) -> Option<ratatui::style::Color> {
        let (change, since) = self.tints.get(key)?;
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        crate::fx::tint(*change, start, ctx.now_ms, under, ctx.theme).colour
    }

    pub fn new(tz: TimeZone) -> Self {
        Self {
            board: None,
            rows: Vec::new(),
            error: None,
            next_syncing: false,
            feeds_reading: false,
            list: Rows::default(),
            drawn: Cell::new(None),
            now_ms: Cell::new(0),
            tz,
            query: None,
            facets: facets::Picker::default(),
            values: std::sync::Arc::default(),
            scope: gic_core::scope::Active::Off,
            read_under: gic_core::scope::Active::Off,
            passing: (0, 0),
            marks: Default::default(),
            tints: Default::default(),
            merges: Default::default(),
            burst: false,
            wait: super::status::Wait::default(),
            widths: Widths::default(),
            pane: super::preview::Pane::default(),
            note: None,
            told: false,
            prefetch: Default::default(),
        }
    }

    /// What the preview shows under the item's top block: a PR's own
    /// row; a branch's PR by number, else its commit's runs, as landed.
    fn below(&self, row: Row) -> Option<super::preview::Below<'_>> {
        use super::preview::Below;
        if let Some(pr) = self.pr_of(row) {
            return Some(Below::Row(pr));
        }
        let b = self.branch_of(row)?;
        Some(Below::Key(super::landed::LandedView::preview_key(&b.tip)))
    }

    /// The preview's top block (founder, 2026-11-05): the CI facts the
    /// item holds, at `cols`. A PR: its state on the board, the checks
    /// that need a look with since when, workflows that wait. A branch:
    /// since when it is red or that it passed on a retry, what fails,
    /// and landings not settled yet. In a merge queue: its place.
    fn preview_top(
        &self,
        row: Row,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> super::preview::Top {
        use super::preview::{Top, fact, padded};
        let cols = widths.fact;
        let t = ctx.theme;
        let now = ctx.now_ms;
        let Some(b) = &self.board else {
            return Top::default();
        };
        let mut lines = Vec::new();
        match row {
            Row::Mine(i) => {
                let r = &b.mine[i];
                lines.extend(super::preview::ref_line(&r.pr, ctx, widths.whole));
                lines.push(Line::raw(""));
                // From the row's own facts, as the pane's CI line below
                // reads them, so the two never disagree; none when they
                // no longer put the PR on the board.
                let ci = r.pr.details.as_ref().map(|d| d.ci(now));
                if let Some((_, ci)) = ci.and_then(gic_core::ci::board_rank) {
                    let runs = r.pr.details.as_ref().and_then(|d| d.runs);
                    let (_, word) = Self::pr_state(ci, runs);
                    let (mark, style) = Self::pr_mark(ci, runs, t);
                    lines.extend(fact(
                        "Board",
                        vec![Span::styled(format!("{mark} {word}"), style)],
                        cols,
                        t,
                    ));
                }
                if let Some(d) = &r.detail {
                    let (sorted, _) = checks::newest_sorted(d);
                    let bad: Vec<_> = sorted.iter().filter(|(o, _)| o.needs_look()).collect();
                    for (k, (o, c)) in bad.iter().take(CHECKS_SHOWN).enumerate() {
                        let (mark, style) = checks::mark(*o, t);
                        let workflow = c
                            .workflow
                            .as_deref()
                            .map_or(String::new(), |w| format!(" · {}", clean(w)));
                        lines.extend(fact(
                            if k == 0 { "Checks" } else { "" },
                            vec![
                                Span::styled(mark, style),
                                Span::raw(format!(" {}{workflow} ", clean(&c.name))),
                                Span::styled(Self::status(*o, c, now), t.muted),
                            ],
                            cols,
                            t,
                        ));
                    }
                    if bad.len() > CHECKS_SHOWN {
                        lines.extend(fact(
                            "",
                            vec![Span::styled(
                                format!("and {} more", bad.len() - CHECKS_SHOWN),
                                t.muted,
                            )],
                            cols,
                            t,
                        ));
                    }
                }
                // The row knows this without a detail read (NEX-89).
                if let Some(line) = checks::waiting_note(r.pr.details.as_ref(), t) {
                    let spans = line.spans.into_iter().skip(1).collect();
                    lines.extend(fact("Waits", spans, cols, t));
                }
                // How old the checks are, as the row's notes say it.
                let (label, words, style) = match &r.detail {
                    Some(_) if Self::older(r) => (
                        "",
                        "for an older commit; C reads them again".to_owned(),
                        t.warn,
                    ),
                    Some(d) => ("", format!("read {}", ago(now, d.checks_at_ms)), t.faint),
                    None => ("Checks", "not read yet; C reads them".to_owned(), t.muted),
                };
                lines.extend(fact(label, vec![Span::styled(words, style)], cols, t));
                Top {
                    title: None,
                    lines,
                    size: None,
                    size_later: false,
                }
            }
            Row::Queue(i) => {
                let q = &b.queue[i];
                lines.extend(super::preview::ref_line(&q.pr, ctx, widths.whole));
                lines.push(Line::raw(""));
                lines.extend(fact(
                    "Queue",
                    vec![
                        Span::styled(t.icons.pending, t.pending),
                        Span::styled(format!(" {}", Self::queue_state(q)), t.pending),
                        Span::styled(format!(" · read {}", ago(now, q.read_at_ms)), t.muted),
                    ],
                    cols,
                    t,
                ));
                Top {
                    title: None,
                    lines,
                    size: None,
                    size_later: false,
                }
            }
            Row::Red(_) | Row::Retried(_) => {
                let red = matches!(row, Row::Red(_));
                let Some(br) = self.branch_of(row) else {
                    return Top::default();
                };
                let tip = &br.tip;
                let short: String = tip.oid.chars().take(7).collect();
                let mut head = vec![match tip.pr {
                    gic_core::landed::PrLink::Pr(n) => format!("{}#{n}", clean(&tip.repo)),
                    _ => format!("{} {short}", clean(&tip.repo)),
                }];
                // The PR's author as landed names it, and its kind (NEX-376):
                // a commit's author without PR facts is not known.
                let (who, kind) = tip.pr_facts.as_ref().map_or(
                    (tip.author_login.as_deref(), gic_proto::AuthorKind::Unknown),
                    |f| (f.author_login.as_deref(), f.author_kind),
                );
                head.push(super::text::author(who, kind, ctx.me));
                head.push(format!("landed {}", ago(now, tip.landed_at_ms)));
                lines.extend(padded(
                    &Line::styled(head.join(" · "), t.muted),
                    widths.whole,
                ));
                lines.push(Line::raw(""));
                let (mark, mark_style, style) = if red {
                    (t.icons.bad, t.alert, t.alert)
                } else {
                    (t.icons.ok, t.good, t.notable)
                };
                lines.extend(fact(
                    "Branch",
                    vec![
                        Span::styled(mark, mark_style),
                        Span::styled(
                            format!(" {}", Self::branch_state(br, red, &|at| ago(now, at))),
                            style,
                        ),
                    ],
                    cols,
                    t,
                ));
                let (label, names, style) = if red {
                    ("Failing", &tip.failed, t.alert)
                } else {
                    ("Retried", &tip.passed_on_retry, t.notable)
                };
                if !names.is_empty() {
                    let names: Vec<String> = names.iter().map(|n| clean(n)).collect();
                    lines.extend(fact(
                        label,
                        vec![Span::styled(names.join(", "), style)],
                        cols,
                        t,
                    ));
                }
                if br.newer > 0 {
                    lines.extend(fact(
                        "After",
                        vec![Span::styled(
                            format!(
                                "{}, CI not settled yet",
                                plural(br.newer as u64, "landing", "landings")
                            ),
                            t.muted,
                        )],
                        cols,
                        t,
                    ));
                }
                let title = tip
                    .pr_facts
                    .as_ref()
                    .map_or_else(|| tip.headline.clone(), |f| f.title.clone());
                Top {
                    title: Some(title),
                    lines,
                    size: tip.size,
                    size_later: false,
                }
            }
            _ => Top::default(),
        }
    }

    fn facet_data(&self) -> gic_core::filter::Facets {
        let mut items = Vec::new();
        if let Some(b) = &self.board {
            for row in &self.rows {
                let item = match *row {
                    Row::Mine(i) => BoardItem::Mine(&b.mine[i]),
                    Row::Queue(i) => BoardItem::Queue(&b.queue[i]),
                    Row::Red(i) => BoardItem::Branch {
                        row: &b.red[i],
                        red: true,
                    },
                    Row::Retried(i) => BoardItem::Branch {
                        row: &b.retried[i],
                        red: false,
                    },
                    _ => continue,
                };
                items.push(item);
            }
        }
        gic_core::filter::Facets::for_rows(&items, self.now_ms.get())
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

    fn chosen(&self) -> Option<Row> {
        self.rows.get(self.list.at()).copied().filter(|r| r.item())
    }

    fn pr_of(&self, row: Row) -> Option<&gic_core::cache::PrSummary> {
        let b = self.board.as_ref()?;
        match row {
            Row::Mine(i) => b.mine.get(i).map(|r| &r.pr),
            Row::Queue(i) => b.queue.get(i).map(|r| &r.pr),
            _ => None,
        }
    }

    fn branch_of(&self, row: Row) -> Option<&BranchRow> {
        let b = self.board.as_ref()?;
        match row {
            Row::Red(i) => b.red.get(i),
            Row::Retried(i) => b.retried.get(i),
            _ => None,
        }
    }

    fn key_of(&self, row: Row) -> Option<Kept> {
        match row {
            Row::Mine(_) | Row::Queue(_) => self
                .pr_of(row)
                .map(|p| Kept::Pr(p.id.clone(), matches!(row, Row::Queue(_)))),
            Row::Red(_) | Row::Retried(_) => self
                .branch_of(row)
                .map(|b| Kept::Branch(b.tip.repo.clone())),
            _ => None,
        }
    }

    /// The parts, each with a heading; a part with nothing says so. The
    /// cursor stays on its item, wherever it moved, else `gone` says.
    fn build(&mut self, gone: Gone) {
        let Some(b) = &self.board else {
            return;
        };
        let filter: Option<Query<BoardItem<'_>>> = self.query.as_ref().map(|q| q.applied().cast());
        let now = self.now_ms.get();
        let pass = |item| filter.as_ref().is_none_or(|f| f.matches(&item, now));
        let mine: Vec<Row> = (0..b.mine.len())
            .filter(|&i| pass(BoardItem::Mine(&b.mine[i])))
            .map(Row::Mine)
            .collect();
        let red: Vec<Row> = (0..b.red.len())
            .filter(|&i| {
                pass(BoardItem::Branch {
                    row: &b.red[i],
                    red: true,
                })
            })
            .map(Row::Red)
            .collect();
        let retried: Vec<Row> = (0..b.retried.len())
            .filter(|&i| {
                pass(BoardItem::Branch {
                    row: &b.retried[i],
                    red: false,
                })
            })
            .map(Row::Retried)
            .collect();
        let queue: Vec<Row> = (0..b.queue.len())
            .filter(|&i| pass(BoardItem::Queue(&b.queue[i])))
            .map(Row::Queue)
            .collect();
        // #908: lines, not items, by the same filter.
        let quiet_filter: Option<Query<QuietItem<'_>>> = filter.as_ref().map(|f| f.cast());
        let quiet: Vec<usize> = (0..b.quiet.len())
            .filter(|&i| {
                let item = QuietItem(&b.quiet[i]);
                quiet_filter.as_ref().is_none_or(|f| f.matches(&item, now))
            })
            .collect();
        let all = b.mine.len() + b.red.len() + b.retried.len() + b.queue.len();
        self.passing = (mine.len() + red.len() + retried.len() + queue.len(), all);
        let mut rows = vec![Row::Heading(Part::Mine)];
        if b.mine.is_empty() {
            rows.push(Row::Empty(Part::Mine));
        } else if mine.is_empty() {
            rows.push(Row::Hidden(Part::Mine, b.mine.len()));
        }
        rows.extend(mine);
        rows.push(Row::Heading(Part::Branches));
        let branches = b.red.len() + b.retried.len();
        if branches == 0 {
            rows.push(Row::Empty(Part::Branches));
        } else if red.is_empty() && retried.is_empty() {
            rows.push(Row::Hidden(Part::Branches, branches));
        }
        rows.extend(red);
        rows.extend(retried);
        rows.extend(quiet.iter().copied().take(QUIET_LINES).map(Row::Quiet));
        if quiet.len() > QUIET_LINES {
            rows.push(Row::QuietMore(quiet.len() - QUIET_LINES));
        }
        rows.push(Row::Heading(Part::Queue));
        if b.queue.is_empty() {
            rows.push(Row::Empty(Part::Queue));
        } else if queue.is_empty() {
            rows.push(Row::Hidden(Part::Queue, b.queue.len()));
        }
        rows.extend(queue);
        self.rows = rows;
        let at = self.list.placed(
            gone,
            self.rows.len(),
            |i| self.rows[i].kind(),
            |k| self.rows.iter().position(|r| self.is(*r, k)),
        );
        self.go(at);
    }

    /// The row is item `k`.
    fn is(&self, row: Row, k: &Kept) -> bool {
        match k {
            Kept::Pr(id, queued) => {
                matches!(row, Row::Queue(_)) == *queued
                    && self.pr_of(row).is_some_and(|p| p.id == *id)
            }
            Kept::Branch(repo) => self.branch_of(row).is_some_and(|b| b.tip.repo == *repo),
        }
    }

    /// The cursor on row `at`.
    fn go(&mut self, at: Option<usize>) {
        let key = at.and_then(|i| self.key_of(self.rows[i]));
        self.list.put(at, key);
    }

    /// `j`, `k`, the ends and the pages.
    fn move_by(&mut self, code: KeyCode) {
        let len = self.rows.len();
        let kind = |i: usize| self.rows[i].kind();
        let at = match code {
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::Char(' ') => {
                let down = code != KeyCode::PageUp;
                Rows::<Kept>::near(self.page_from(down), down, len, kind)
            }
            _ => self.list.moved(code, len, kind),
        };
        self.go(at);
    }

    /// The item a page from the cursor, down or up (NEX-231): the rows
    /// passed fill one screen of lines, as the last draw counted them. A
    /// PR row takes its line and up to 5 check lines. The page stops on
    /// the last item it reaches, never past it on a heading: else PgUp
    /// counts the heading's lines that PgDn skipped, and stops short
    /// (NEX-264).
    fn page_from(&self, down: bool) -> usize {
        let here = self.list.at();
        let room = self.list.page();
        let Some((theme, now_ms, cols, narrow)) = self.drawn.get() else {
            return if down {
                here + room
            } else {
                here.saturating_sub(room)
            };
        };
        let links = super::Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            theme: &theme,
            now_ms,
            // A name moves no line.
            me: None,
            account: None,
            narrow,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        let c = Columns::new(cols, &self.widths);
        let lines = |i: usize| self.lines(self.rows[i], &c, &ctx).len().max(1);
        let (mut at, mut used, mut to) = (here, 0, None);
        if down {
            while at + 1 < self.rows.len() && used + lines(at) <= room {
                used += lines(at);
                at += 1;
                if self.rows[at].item() {
                    to = Some(at);
                }
            }
        } else {
            while at > 0 && used + lines(at - 1) <= room {
                used += lines(at - 1);
                at -= 1;
                if self.rows[at].item() {
                    to = Some(at);
                }
            }
        }
        // No item within a page (a row taller than the screen): the page
        // still moves to the next item.
        to.unwrap_or(if down {
            here + 1
        } else {
            here.saturating_sub(1)
        })
    }

    /// The widest value of each column over every item of `b`, the
    /// filter's hidden ones too, so the grid stays while the filter
    /// changes (as landed's REPO). Ages count as `AGO_W` cells.
    fn measure(b: &CiBoard) -> Widths {
        let numbers = b.mine.iter().map(|r| r.pr.pr_ref.number);
        let numbers = numbers.chain(b.queue.iter().map(|q| q.pr.pr_ref.number));
        let refs = numbers.map(|n| format!("#{n}").len()).max().unwrap_or(0);
        // A short commit ID.
        let refs = if b.red.is_empty() && b.retried.is_empty() {
            refs
        } else {
            refs.max(7)
        };
        let branches = b.red.iter().map(|r| (r, true));
        let branches = branches.chain(b.retried.iter().map(|r| (r, false)));
        let repos = b.mine.iter().map(|r| r.pr.pr_ref.full_name.as_str());
        let repos = repos.chain(b.queue.iter().map(|q| q.pr.pr_ref.full_name.as_str()));
        let repos = repos.chain(b.red.iter().chain(&b.retried).map(|r| r.tip.repo.as_str()));
        let states = b.mine.iter().map(|r| {
            Self::pr_state(r.ci, r.pr.details.as_ref().and_then(|d| d.runs))
                .1
                .len()
        });
        let states = states.chain(branches.map(|(r, red)| {
            super::text::width(&Self::branch_state(r, red, &|_| "m".repeat(AGO_W)))
        }));
        let states = states.chain(
            b.queue
                .iter()
                .map(|q| super::text::width(&Self::queue_state(q))),
        );
        // Each kind of item says what its time is (`WHEN`).
        let when = [
            (!b.mine.is_empty(), UPDATED),
            (!b.red.is_empty() || !b.retried.is_empty(), LANDED),
            (!b.queue.is_empty(), READ),
        ]
        .into_iter()
        .filter_map(|(any, verb)| any.then_some(verb.len() + 1 + AGO_W))
        .max()
        .unwrap_or(0);
        let counts = b.mine.iter().any(|r| Self::counted(r).is_some());
        Widths {
            counts,
            repos: Repos::of(repos),
            refs,
            state: states.max().unwrap_or(0),
            when,
        }
    }

    /// The lines of one row in the columns `c`: an item's own
    /// line and its notes.
    fn lines(&self, row: Row, c: &Columns, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(b) = &self.board else {
            return Vec::new();
        };
        match row {
            Row::Heading(part) => {
                // Faint capitals, as the other views' heads (NEX-259), over
                // the first column after the cursor (NEX-288).
                let (name, verb, any) = match part {
                    Part::Mine => ("  MY PRS", UPDATED, !b.mine.is_empty()),
                    Part::Branches => (
                        "  DEFAULT BRANCHES",
                        LANDED,
                        !b.red.is_empty() || !b.retried.is_empty(),
                    ),
                    Part::Queue => ("  MERGE QUEUE", READ, !b.queue.is_empty()),
                };
                let mut spans = vec![Span::styled(name, t.head())];
                // A branch has no author and no label: a people or a label
                // term never hides a red one (founder, 2026-11-24).
                let people = match part {
                    Part::Branches => People::NONE,
                    Part::Mine | Part::Queue => People::PRS,
                };
                let not_here = super::not_here(self.scope.scope(), people);
                // Bare ages: the head says what the time is (founder,
                // 2026-11-04), muted, as `:next`'s lane heads.
                if c.bare && c.when > 0 && any {
                    spans.push(Span::styled(format!(" · {verb}"), t.muted));
                }
                if let Some(text) = not_here {
                    spans.push(Span::styled(format!(" · {text}"), t.muted));
                }
                // The part lists the branches to look at: the others are
                // counted, so that the sum is the title's.
                let listed = b.red.len() + b.retried.len() + b.branches_unknown;
                let pass = b.branches.saturating_sub(listed);
                if part == Part::Branches && pass > 0 && any {
                    spans.push(Span::styled(format!(" · {pass} more pass"), t.muted));
                }
                vec![Line::from(spans)]
            }
            Row::Empty(part) => {
                // What the scope hides of this part (NEX-321).
                let hidden = match part {
                    Part::Mine => Some((b.mine_outside as u64, "PR", "PRs")),
                    Part::Branches => Some((b.outside as u64, "repo", "repos")),
                    // Not known which of my hidden PRs are in a queue.
                    Part::Queue => None,
                };
                let hidden = hidden.and_then(|h| super::outside_scope(&self.scope, &[h]));
                let text = match part {
                    Part::Mine if !mine_read(b) => (
                        "not read yet",
                        Some(("r", "reads your open PRs with the searches of :next")),
                    ),
                    Part::Mine => ("none failing, running or waiting", None),
                    Part::Branches if b.branches == 0 && hidden.is_some() => {
                        ("none in the scope", None)
                    }
                    // My searches were read, and name no repo.
                    Part::Branches if b.branches == 0 && mine_read(b) => (
                        "no repo to read yet",
                        Some((":landed --repo owner/name", "then r reads one")),
                    ),
                    Part::Branches if b.branches == 0 => (
                        "not read yet",
                        Some(("r", "reads the repos of your sections and of :next")),
                    ),
                    Part::Branches => ("none red", None),
                    Part::Queue => ("none known to be in a merge queue", None),
                };
                let (text, hint) = text;
                let text = match hidden {
                    Some(h) => format!("{text} · {h}"),
                    None => text.to_owned(),
                };
                vec![super::form::says(&text, hint.as_slice(), t)]
            }
            Row::Hidden(_, n) => vec![Line::styled(
                format!(
                    "   {} hidden by the filter",
                    plural(n as u64, "item", "items")
                ),
                t.muted,
            )],
            Row::Quiet(i) => vec![Self::quiet_line(&b.quiet[i], ctx)],
            Row::QuietMore(n) => vec![Line::styled(
                format!(
                    "   {}",
                    plural(n as u64, "more quiet branch", "more quiet branches")
                ),
                t.muted,
            )],
            Row::Mine(i) => {
                let r = &b.mine[i];
                let sorted = r.detail.as_ref().map(|d| checks::newest_sorted(d).0);
                let sorted = sorted.unwrap_or_default();
                let mut out = vec![Self::pr_line(r, &sorted, c, &self.widths.repos, ctx)];
                out.extend(Self::notes(r, &sorted, ctx));
                out
            }
            Row::Red(i) => Self::branch_lines(&b.red[i], true, c, &self.widths.repos, ctx),
            Row::Retried(i) => Self::branch_lines(&b.retried[i], false, c, &self.widths.repos, ctx),
            Row::Queue(i) => vec![Self::queue_line(&b.queue[i], c, &self.widths.repos, ctx)],
        }
    }

    /// The lines under a PR: the checks that need a look
    /// (`Outcome::needs_look`: a cancelled one can be why CI fails,
    /// NEX-308), workflows that wait for approval, or why that is not
    /// known. `sorted`: `newest_sorted` of its stored checks.
    fn notes(
        row: &BoardRow,
        sorted: &[(Outcome, &CheckRecord)],
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out: Vec<Line<'static>> = Vec::new();
        let bad: Vec<_> = sorted.iter().filter(|(o, _)| o.needs_look()).collect();
        out.extend(bad.iter().take(CHECKS_SHOWN).map(|(o, c)| {
            let (mark, style) = checks::mark(*o, t);
            let workflow = c
                .workflow
                .as_deref()
                .map_or(String::new(), |w| format!(" · {}", clean(w)));
            Line::from(vec![
                Span::raw("      "),
                Span::styled(mark, style),
                Span::raw(format!(" {}{workflow} ", clean(&c.name))),
                Span::styled(Self::status(*o, c, ctx.now_ms), t.muted),
            ])
        }));
        if bad.len() > CHECKS_SHOWN {
            out.push(Line::styled(
                format!("      and {} more", bad.len() - CHECKS_SHOWN),
                t.muted,
            ));
        }
        // The row knows this without a detail read (NEX-89).
        if let Some(mut line) = checks::waiting_note(row.pr.details.as_ref(), t) {
            line.spans.insert(0, Span::raw("   "));
            out.push(line);
        }
        match &row.detail {
            Some(_) if Self::older(row) => {
                out.push(Line::styled(
                    "      these checks are for an older commit; C reads them again",
                    t.warn,
                ));
            }
            _ if !out.is_empty() => {}
            None => out.push(Line::styled(
                "      its checks were not read yet; C reads them",
                t.muted,
            )),
            Some(d) => out.push(Line::styled(
                format!(
                    "      the last detail read ({}) shows none failing: C reads them again",
                    ago(ctx.now_ms, d.checks_at_ms)
                ),
                t.muted,
            )),
        }
        out
    }

    /// The detail whose checks the row may count (founder, 2026-12-10):
    /// read for the head and the CI state the row shows (as the preview's
    /// counts, `preview::current`), and not cut. Else no count: a count
    /// of other checks, or of a part of them, is not the PR's. While CI is
    /// pending the checks move, so a read older than the row's CI counts
    /// none, as the cache then does not say `running` (`runs_of_head!`).
    fn counted(row: &BoardRow) -> Option<&gic_core::cache::PrDetailView> {
        let facts = row.pr.details.as_ref()?;
        let pending = facts.ci_state == Some(CiState::Pending);
        super::preview::current(&row.pr, row.detail.as_ref())
            .filter(|d| d.checks.len() as u64 >= d.checks_total)
            .filter(|d| !pending || d.checks_at_ms >= facts.ci_at_ms)
    }

    /// `✗ 2 ◉ 1 ✓ 41`, worst first: the checks by their marks, the
    /// numbers that `gic ci <PR>` gives. Checks that run, wait or are
    /// pending share a mark and a number; a skipped check has no result
    /// and no number. What does not fit `room` cells is a `⋯`. `age`: the
    /// counts of an old read end in ` (1h ago)`, in warn; where it does
    /// not fit, the counts go with it.
    fn counts(
        n: &CheckCounts,
        age: Option<String>,
        room: usize,
        t: &crate::theme::Theme,
    ) -> Vec<Span<'static>> {
        let parts: Vec<(Outcome, usize)> = [
            (Outcome::Failed, n.failing),
            (Outcome::Running, n.running + n.waiting + n.pending),
            (Outcome::Unknown, n.unknown),
            (Outcome::Cancelled, n.cancelled),
            (Outcome::Passed, n.passing),
        ]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .collect();
        let mut out: Vec<Span<'static>> = Vec::new();
        let mut used = 0;
        for (k, (o, n)) in parts.iter().enumerate() {
            let (mark, style) = checks::mark(*o, t);
            let gap = if k > 0 { " " } else { "" };
            let text = format!("{gap}{mark} {n}");
            // Room for the `⋯` of the parts after it.
            let after = if k + 1 < parts.len() { 2 } else { 0 };
            if age.is_none() && used + width(&text) + after > room {
                out.push(Span::styled(format!("{gap}{}", t.icons.ellipsis), t.muted));
                break;
            }
            used += width(&text);
            out.push(Span::styled(text, style));
        }
        match age.map(|age| format!(" ({age})")) {
            Some(_) if out.is_empty() => out,
            Some(age) if used + width(&age) > room => Vec::new(),
            Some(age) => {
                out.push(Span::styled(age, t.warn));
                out
            }
            None => out,
        }
    }

    /// The row's stored checks are for another commit than its head:
    /// both heads known and not the same.
    fn older(row: &BoardRow) -> bool {
        let head = row.pr.details.as_ref().and_then(|x| x.head_sha.as_deref());
        let snap = row.detail.as_ref().and_then(|d| d.head_sha.as_deref());
        head.is_some() && snap.is_some() && snap != head
    }

    /// `failed 2m ago`, `running, started 2m ago`.
    fn status(o: Outcome, c: &gic_core::cache::CheckRecord, now: i64) -> String {
        let (word, when) = (checks::word(o, c), checks::when(o, c, now));
        match (o, when.is_empty()) {
            (_, true) => word,
            (Outcome::Running | Outcome::Pending, false) => format!("{word}, {when}"),
            _ => format!("{word} {when}"),
        }
    }

    /// A PR's CI: whether it fails, and the word for it. `running` and
    /// `waiting` only where a check run's own status says so (#876);
    /// else `pending`.
    fn pr_state(ci: CiState, runs: Option<Runs>) -> (bool, &'static str) {
        match (ci, gic_core::ci::unfinished(CiNow::Known(Some(ci)), runs)) {
            (CiState::Failure | CiState::Error, _) => (true, "failing"),
            (_, Some(u)) => (false, u.word()),
            (_, None) => (false, "pending"),
        }
    }

    /// The mark of a PR's CI on the board: waiting has its own (#876).
    fn pr_mark(ci: CiState, runs: Option<Runs>, t: &crate::theme::Theme) -> (&'static str, Style) {
        match gic_core::ci::unfinished(CiNow::Known(Some(ci)), runs) {
            _ if Self::pr_state(ci, runs).0 => (t.icons.bad, t.alert),
            Some(Unfinished::Waiting) => (t.icons.expected, t.pending),
            _ => (t.icons.pending, t.pending),
        }
    }

    fn pr_line(
        row: &BoardRow,
        sorted: &[(Outcome, &CheckRecord)],
        c: &Columns,
        repos: &Repos,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        let runs = row.pr.details.as_ref().and_then(|d| d.runs);
        let state = Self::pr_state(row.ci, runs);
        let (mark, style) = Self::pr_mark(row.ci, runs, t);
        let number = format!("#{}", row.pr.pr_ref.number);
        let counts = match (c.counts(), Self::counted(row)) {
            (room, Some(d)) if room > 0 => {
                let old = ctx.now_ms - d.checks_at_ms > super::pr_list::STALE_AFTER_MS;
                let age = old.then(|| ago(ctx.now_ms, d.checks_at_ms));
                Self::counts(&CheckCounts::of(sorted), age, room, t)
            }
            _ => Vec::new(),
        };
        c.line(
            (mark, style),
            (repos, &row.pr.pr_ref.full_name),
            [&number, &row.pr.title],
            (state.1.to_owned(), style, counts),
            (UPDATED, ago(ctx.now_ms, row.pr.updated_at_ms)),
            t,
        )
    }

    /// Since when a branch is red, in words; `ago` words a time.
    fn red_since(b: &BranchRow, ago: &dyn Fn(i64) -> String) -> String {
        let short = |s: &str| s.chars().take(7).collect::<String>();
        match &b.red_since {
            RedSince::Commit { oid, at_ms } => {
                // The PR says more than its commit, but it reads as the
                // cause: only where it is the one change since green.
                let pr = (b.tip.red.iter())
                    .filter(|w| w.changes_total == 1)
                    .flat_map(|w| &w.changes)
                    .find(|c| c.oid == *oid)
                    .and_then(|c| match c.pr {
                        PrLink::Pr(n) => Some(format!("#{n}")),
                        _ => None,
                    });
                let first = if *oid == b.tip.oid {
                    String::new()
                } else {
                    format!(" at {}", pr.unwrap_or_else(|| short(oid)))
                };
                match at_ms {
                    Some(at) => format!("red since {}{first}", ago(*at)),
                    None => format!("red since {}", short(oid)),
                }
            }
            RedSince::NoGreenSince(Some(at)) => {
                format!("no green run stored since {}", ago(*at))
            }
            RedSince::NoGreenSince(None) => "no green run stored".into(),
            RedSince::Unknown => "red since: not known".into(),
        }
    }

    /// A default branch: its repo and the commit whose CI settled, then
    /// since when it is red (or that it passed on a retry), its PR title
    /// or headline; under it, what fails and newer landings that are not
    /// settled yet.
    /// Since when a branch is red, or which checks passed on a retry.
    /// The names of the checks go on a note line, as the failing ones do:
    /// a long list would widen STATE for every row (NEX-288).
    fn branch_state(b: &BranchRow, red: bool, ago: &dyn Fn(i64) -> String) -> String {
        if red {
            clean(&Self::red_since(b, ago))
        } else {
            "passed on retry".to_owned()
        }
    }

    fn branch_lines(
        b: &BranchRow,
        red: bool,
        c: &Columns,
        repos: &Repos,
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let tip = &b.tip;
        // A retry that passed: the mark says pass, the words are worth a
        // look (NEX-231).
        let (mark, mark_style, style) = if red {
            (t.icons.bad, t.alert, t.alert)
        } else {
            (t.icons.ok, t.good, t.notable)
        };
        let state = Self::branch_state(b, red, &|at| ago(ctx.now_ms, at));
        let oid: String = tip.oid.chars().take(7).collect();
        let what = tip
            .pr_facts
            .as_ref()
            .map_or_else(|| tip.headline.clone(), |f| f.title.clone());
        let mut out = vec![c.line(
            (mark, mark_style),
            (repos, &tip.repo),
            [&oid, &what],
            (state, style, Vec::new()),
            (LANDED, ago(ctx.now_ms, tip.landed_at_ms)),
            t,
        )];
        if red && !tip.failed.is_empty() {
            let names: Vec<String> = tip.failed.iter().map(|n| clean(n)).collect();
            out.push(Line::styled(
                format!("      failing: {}", names.join(", ")),
                t.alert,
            ));
        }
        if !red && !tip.passed_on_retry.is_empty() {
            let names: Vec<String> = tip.passed_on_retry.iter().map(|n| clean(n)).collect();
            out.push(Line::styled(
                format!("      passed on retry: {}", names.join(", ")),
                t.notable,
            ));
        }
        if b.newer > 0 {
            out.push(Line::styled(
                format!(
                    "      {} after it, CI not settled yet",
                    plural(b.newer as u64, "landing", "landings")
                ),
                t.muted,
            ));
        }
        out
    }

    /// A default branch with no landing in reach (#908): its CI is not
    /// known, and how old its tip is says why. The tip's commit time, as
    /// the host said it: not when it was pushed.
    fn quiet_line(q: &QuietBranch, ctx: &Ctx<'_>) -> Line<'static> {
        let days = gic_core::landed::REACH.as_secs() / 86_400;
        Line::styled(
            format!(
                "   {} · not known: no landing in {days} days · last commit {}",
                clean(&q.repo),
                ago(ctx.now_ms, q.tip_at_ms)
            ),
            ctx.theme.muted,
        )
    }

    /// A PR in a merge queue: its place, the queue's state for it, and
    /// GitHub's estimate.
    fn queue_state(q: &QueueRow) -> String {
        let mut state = format!(
            "#{} in queue · {}",
            q.entry.position,
            clean(&q.entry.state.to_ascii_lowercase().replace('_', " "))
        );
        if let Some(eta) = q.entry.eta_secs {
            state.push_str(&format!(
                " · about {}",
                gic_core::time::age(eta.saturating_mul(1000) as i64, 0)
            ));
        }
        state
    }

    fn queue_line(q: &QueueRow, c: &Columns, repos: &Repos, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let number = format!("#{}", q.pr.pr_ref.number);
        c.line(
            (t.icons.pending, t.pending),
            (repos, &q.pr.pr_ref.full_name),
            [&number, &q.pr.title],
            (Self::queue_state(q), t.pending, Vec::new()),
            (READ, ago(ctx.now_ms, q.read_at_ms)),
            t,
        )
    }

    fn header(&self, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let Some(b) = &self.board else {
            return vec![match &self.error {
                Some(e) => super::form::failed(e, t),
                None => super::form::waiting(&self.wait, "the board", ctx),
            }];
        };
        // Each row's word (#876): `running` and `waiting` only from a
        // check run's own status, else `pending`.
        let count = |word: &str| {
            b.mine
                .iter()
                .filter(|r| {
                    Self::pr_state(r.ci, r.pr.details.as_ref().and_then(|d| d.runs)).1 == word
                })
                .count()
        };
        let [failing, running, waiting, pending] =
            ["failing", "running", "waiting", "pending"].map(count);
        let words = |say: Say| {
            // "N ?" for "N not known", as the context panel says it.
            let unknown = |n: usize| {
                if say == Say::Long {
                    format!("{n} not known")
                } else {
                    format!("{n} ?")
                }
            };
            let mine = if !mine_read(b) {
                "my PRs not read yet".to_owned()
            } else {
                let going = [
                    (running, "running"),
                    (waiting, "waiting"),
                    (pending, "pending"),
                ];
                let mut parts = vec![(failing, "failing")];
                if say == Say::Together && going.iter().filter(|(n, _)| *n > 0).count() > 1 {
                    parts.push((running + waiting + pending, "not finished"));
                } else {
                    parts.extend(going);
                }
                // Only the parts that are not 0 (#881), so the line fits.
                let mut said: Vec<String> = parts
                    .iter()
                    .filter(|(n, _)| *n > 0)
                    .map(|(n, w)| format!("{n} {w}"))
                    .collect();
                if b.mine_unknown > 0 {
                    said.push(unknown(b.mine_unknown));
                }
                let said = if said.is_empty() {
                    "none failing, running or waiting".to_owned()
                } else {
                    said.join(", ")
                };
                let prs = if b.mine_total == 1 { "PR" } else { "PRs" };
                format!("my {prs}: {said}")
            };
            let mut branches = if b.branches == 0 {
                "no default branch read yet".to_owned()
            } else {
                format!(
                    "{} of {} red",
                    b.red.len(),
                    plural(b.branches as u64, "branch", "branches")
                )
            };
            if b.branches_unknown > 0 {
                branches.push_str(&format!(", {}", unknown(b.branches_unknown)));
            }
            (branches, mine)
        };
        // What follows "my PRs", in order.
        let tail = |say: Say| {
            let mut tail = Vec::new();
            // The row's own words when short: "#2 in queue". Narrower,
            // the board's MERGE QUEUE part lists them.
            match say {
                _ if b.queue.is_empty() => {}
                Say::Long => tail.push(Span::raw(format!(" · {} in a merge queue", b.queue.len()))),
                Say::Short => tail.push(Span::raw(format!(" · {} in queue", b.queue.len()))),
                Say::NoQueue | Say::Together => {}
            }
            // What the scope leaves off the board (NEX-321).
            let hidden = [
                (b.outside as u64, "repo", "repos"),
                (b.mine_outside as u64, "PR", "PRs"),
            ];
            if let Some(hidden) = super::outside_scope(&self.scope, &hidden) {
                tail.push(Span::styled(format!(" · {hidden}"), t.muted));
            }
            // NEX-255: a read changed too many items to tint them.
            if self.burst && !self.marks.is_empty() {
                tail.push(Span::styled(
                    format!(" · {} {} new", t.icons.mark, self.marks.len()),
                    t.new,
                ));
            }
            tail
        };
        let mut spans = vec![Span::styled(" CI", t.title), Span::raw(" · ")];
        let start: usize = spans.iter().map(super::text::span_width).sum();
        // The first form that fits on one line (#881); each is shorter
        // than the one before. Wider than all of them, the last wraps.
        let mut say = Say::Long;
        let ((branches, mine), tail) = loop {
            let (words, tail) = (words(say), tail(say));
            let width = start
                + super::text::width(&words.0)
                + super::text::width(" · ")
                + super::text::width(&words.1)
                + tail.iter().map(super::text::span_width).sum::<usize>();
            match say.shorter() {
                Some(next) if width > cols => say = next,
                _ => break (words, tail),
            }
        };
        // Red first, so a narrow terminal cuts the rest, not this.
        if !b.red.is_empty() {
            spans.push(Span::styled(branches, t.alert));
        } else {
            spans.push(Span::raw(branches));
        }
        spans.push(Span::raw(format!(" · {mine}")));
        spans.extend(tail);
        let mut out = vec![Line::from(spans)];
        // The header says it failed; here is why, and how long a rate
        // limit holds the next sync.
        if let Some(e) = &self.error {
            out.push(super::form::failed(e, t));
        } else if let Some(s) = b.mine_sync.as_ref().filter(|_| ctx.blocked.is_none()) {
            let held = s.next_allowed_at_ms.filter(|at| *at > ctx.now_ms);
            let why = super::form::sync_failed(s, ctx.now_ms, t);
            let why = why.or(held.map(|at| format!(" {}", super::form::held(at, ctx.now_ms))));
            out.extend(why.map(|why| Line::styled(why, t.warn)));
        }
        out
    }
}

/// How the header says its counts (#881), longest first. A form is used
/// only where the one before it does not fit on one line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Say {
    /// "N not known", "N in a merge queue".
    Long,
    /// "N ?" for "N not known", "N in queue".
    Short,
    /// Short, and no merge-queue count: the board's MERGE QUEUE part
    /// lists those PRs.
    NoQueue,
    /// NoQueue, and running, waiting and pending as one "N not finished"
    /// where more than one of them is not 0. `failing` stays apart.
    Together,
}

impl Say {
    fn shorter(self) -> Option<Self> {
        match self {
            Self::Long => Some(Self::Short),
            Self::Short => Some(Self::NoQueue),
            Self::NoQueue => Some(Self::Together),
            Self::Together => None,
        }
    }
}

impl Component for CiBoardView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("ci"))
    }

    /// NEX-291: the default branches as landed says them, how many of my
    /// PRs fail, and the filter.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let filter = filter_fact(self.query.as_ref().map(FilterLine::text));
        let Some(b) = &self.board else {
            return vec![
                Fact::new("main", NOT_KNOWN.to_owned()),
                Fact::new("my PRs", NOT_KNOWN.to_owned()),
                Fact::new("filter", filter),
            ];
        };
        let main = mains(
            b.red.len() as u64,
            b.branches as u64,
            b.branches_unknown as u64,
        );
        let mine = if !mine_read(b) {
            NOT_KNOWN.to_owned()
        } else {
            let failing = b
                .mine
                .iter()
                .filter(|r| matches!(r.ci, CiState::Failure | CiState::Error))
                .count();
            let mut mine = format!("{failing} of {} failing", b.mine_total);
            if b.mine_unknown > 0 {
                mine.push_str(&format!(", {} ?", b.mine_unknown));
            }
            mine
        };
        vec![
            // The header counts the red ones and what is not known.
            Fact::new("main", main).rest_on_screen(),
            Fact::new("my PRs", mine).rest_on_screen(),
            Fact::new("filter", filter),
        ]
    }

    /// Once with what opens the PR now (NEX-441); `P` too.
    fn no_room(&mut self, key: &crossterm::event::KeyEvent) -> Option<Message> {
        let i = crate::keys::find(KEYS, key)?;
        if !matches!(i, PREVIEW | OLD_PREVIEW) || self.typing() {
            return None;
        }
        let none = super::preview::NO_ROOM;
        Some(if std::mem::replace(&mut self.told, true) {
            Message::info(none)
        } else {
            Message::info(format!("{none}: enter opens the PR"))
        })
    }

    fn place_note(&self, now_ms: i64, scope: &gic_core::scope::Active) -> Option<String> {
        let b = self.board.as_ref().filter(|_| self.read_under == *scope)?;
        let at = super::status::whole(b.mine_sync.as_ref())?;
        let failing = (b.mine.iter())
            .filter(|r| matches!(r.ci, CiState::Failure | CiState::Error))
            .count();
        // CI that is not known is not passing.
        let unknown = match b.mine_unknown {
            0 => String::new(),
            n => format!(", {n} ?"),
        };
        Some(format!(
            "{failing} of my PRs failing{unknown}, {}",
            ago(now_ms, at)
        ))
    }

    fn view_key(&self) -> Option<String> {
        Some(VIEW_KEY.to_owned())
    }

    fn chosen_pr(&self) -> Option<&gic_core::cache::PrSummary> {
        self.chosen().and_then(|r| self.pr_of(r))
    }

    fn reopen(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    /// A stored detail or a sync of my PRs (NEX-31).
    fn on_section_changed(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    fn on_scope_changed(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    /// `:next`'s searches synced: my PRs may have changed (NEX-162).
    fn on_next_changed(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    /// New landings or runs: a default branch may have changed.
    fn on_events_changed(&self) -> Option<Command> {
        Some(Command::CiBoard)
    }

    fn share_facet_memory(&mut self, memory: &super::facets::Shared) {
        self.facets.share(memory);
    }

    fn subject(&self) -> Subject<'_> {
        let Some(row) = self.chosen() else {
            return Subject::default();
        };
        if let Some(pr) = self.pr_of(row) {
            return Subject::of_pr(pr);
        }
        let tip = self.branch_of(row).map(|b| &b.tip);
        Subject {
            landed: tip,
            ..Subject::default()
        }
    }

    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        &[
            (DIFF, Goal::Diff),
            (CHECKS, Goal::Checks),
            (XRAY, Goal::Xray),
        ]
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn take_message(&mut self) -> Option<super::status::Message> {
        // The pane's own note goes with it: one message per key.
        let pane = self.pane.take_note();
        self.note.take().or(pane)
    }

    /// The chosen row and the rows ahead of it, PRs only (NEX-94, #460):
    /// a branch row has no PR to read.
    fn wants_prefetch(&mut self) -> Option<Command> {
        use gic_core::cache::PrefetchWant;
        let ahead = self.prefetch.rows(Some(self.list.at()), self.rows.len());
        let want: Vec<PrefetchWant> = ahead
            .into_iter()
            .filter_map(|k| self.rows.get(k).and_then(|&r| self.pr_of(r)))
            .map(|p| PrefetchWant::Id(p.id.clone()))
            .collect();
        self.prefetch.ask(want)
    }

    /// The chosen item's PR or commit, when the preview shows (founder,
    /// 2026-11-05).
    fn wants_preview(&mut self) -> Option<Command> {
        let want = self.chosen().and_then(|r| self.below(r)).map(|b| b.want());
        self.pane.wants(want)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again.
    fn came_back(&mut self) {
        self.pane.came_back();
        self.prefetch.came_back();
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane.share(pane);
    }

    fn available(&self, index: usize) -> bool {
        match index {
            SYNC | FILTER | FACETS => true,
            CLEAR => self.query.is_some(),
            PREVIEW | OLD_PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.pane.on() && self.chosen().is_some(),
            _ => self.chosen().is_some(),
        }
    }

    /// `C` on a branch still opens its commit in landed, as Enter.
    fn answers(&self, index: usize) -> bool {
        match index {
            CHECKS => !self.typing() && self.chosen().is_some(),
            _ => false,
        }
    }

    /// `C`, `d` and `T` keep their cells on a branch's row while a PR's
    /// row is on the board (NEX-289): else the keys after them move.
    fn reserved(&self, index: usize) -> bool {
        matches!(index, CHECKS | DIFF | XRAY) && self.rows.iter().any(|r| self.pr_of(*r).is_some())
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
        let done = self.key(key);
        self.chosen_is_seen();
        done
    }

    /// What changed since the last read is tinted until its fade ends
    /// (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        // The first read on its way: its wait label's next step.
        if self.board.is_none() && self.error.is_none() {
            return self.wait.next_frame_ms(now_ms);
        }
        // The preview's wait label, and the end of its dwell.
        let preview = self
            .pane
            .next_frame_ms(self.chosen().and_then(|r| self.below(r)), now_ms);
        self.tints
            .values()
            .filter_map(|(change, since)| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .chain(preview)
            .min()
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

    /// The stalest of its two sources: my PRs' search and my world's
    /// landed sync (NEX-157). A failed read of the board says why.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let b = self.board.as_ref();
        let mine = b.and_then(|b| b.mine_sync.as_ref());
        let failed = if self.error.is_some() {
            Some(super::status::READ_FAILED)
        } else {
            mine.and_then(|s| s.last_error.as_ref())
                .map(|_| super::status::SYNC_FAILED)
        };
        let at_ms = match (
            mine.and_then(|s| s.last_synced_at_ms),
            b.and_then(|b| b.landed_synced_at_ms),
        ) {
            (Some(a), Some(l)) => Some(a.min(l)),
            _ => None,
        };
        Fresh {
            at_ms,
            reading: self.next_syncing || self.feeds_reading,
            connecting: false,
            failed,
            stale_after_ms: super::pr_list::STALE_AFTER_MS,
            ended_ms: None,
            no_age: b.map(|_| "not all synced yet"),
            no_age_short: None,
        }
        .line(ctx)
    }

    fn run(&mut self, index: usize, key: crossterm::event::KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => self.move_by(code),
            (OPEN | CHECKS, _) => {
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                if let Some(pr) = self.pr_of(row) {
                    return Action::Open(Box::new(pr.clone()));
                }
                // The commit whose CI settled, in `:landed`: its footer
                // says what changed since each workflow was green.
                if let Some(b) = self.branch_of(row) {
                    return Action::Push(Box::new(super::landed::LandedView::at(
                        &b.tip.repo,
                        &b.tip.oid,
                        b.tip.landed_at_ms,
                        self.now_ms.get(),
                        self.tz.clone(),
                    )));
                }
            }
            (SYNC, _) => {
                self.pane.retry();
                return Action::Send(Command::SyncBoard);
            }
            (PREVIEW, _) => {
                let cmd = self.pane.toggle('p');
                if !std::mem::replace(&mut self.told, true) {
                    self.note = Some(Message::info("p is the preview now: enter opens the PR"));
                }
                return Action::Send(cmd);
            }
            (OLD_PREVIEW, _) => {
                let cmd = self.pane.toggle('p');
                self.note = Some(Message::info(
                    "P goes in the next release: p is the preview",
                ));
                return Action::Send(cmd);
            }
            (SCROLL_PREVIEW, code) => self.pane.scroll(code == KeyCode::Char('J')),
            (FACETS, _) => self.facets.open(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            ),
            (FILTER, _) => self.query.get_or_insert_with(FilterLine::new).edit(),
            (CLEAR, _) => {
                self.query = None;
                self.build(Gone::Place);
            }
            (BROWSE, _) => {
                let Some(row) = self.chosen() else {
                    return Action::Consumed;
                };
                if let Some(pr) = self.pr_of(row) {
                    return Action::Send(Command::Browse(Page::Checks {
                        repo: pr.pr_ref.full_name.clone(),
                        number: pr.pr_ref.number,
                        check_run: None,
                    }));
                }
                if let Some(b) = self.branch_of(row) {
                    return Action::Send(Command::Browse(Page::Commit {
                        repo: b.tip.repo.clone(),
                        oid: b.tip.oid.clone(),
                    }));
                }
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
            Update::CiBoard(board) => {
                self.pane.refresh();
                self.note_changes(board);
                self.widths = Self::measure(board);
                free_off_the_loop(self.board.replace(Arc::clone(board)));
                self.read_under = self.scope.clone();
                self.error = None;
                self.build(Gone::Place);
            }
            Update::CiBoardFailed(e) => self.error = Some(e.clone()),
            Update::Next { syncing, .. } => self.next_syncing = *syncing,
            Update::Reading(r) => self.feeds_reading = r.feeds,
            Update::Scope(scope) => self.scope = scope.clone(),
            _ => {}
        }
        if self.facets.is_open() && matches!(event, Update::CiBoard(_)) {
            self.facets.refresh(
                self.facet_data(),
                self.query.as_ref().map_or("", FilterLine::text),
            );
        }
        self.pane.update(event);
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(q) = self.query.as_ref().filter(|_| self.board.is_some()) {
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
        self.now_ms.set(ctx.now_ms);
        let cols = usize::from(area.width.max(1));
        let head: Vec<Line<'static>> = self
            .header(ctx, cols)
            .iter()
            .flat_map(|l| wrap_indented(l, cols))
            .collect();
        let head_h = u16::try_from(head.len() + 1).unwrap_or(u16::MAX);
        let [top, body] =
            Layout::vertical([Constraint::Length(head_h), Constraint::Fill(1)]).areas(area);
        frame.render_widget(Paragraph::new(head), top);
        // The filter's row at the bottom (NEX-159): what it hides is
        // always counted.
        let body = match &self.query {
            Some(q) if q.shown() && self.board.is_some() => {
                let [body, row] =
                    Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(body);
                q.render_row(frame, row, ctx.theme, &self.values, self.passing);
                body
            }
            _ => body,
        };
        // The preview of the chosen row (founder, 2026-11-05); the column
        // heads stay over the rows.
        let body = match self.chosen() {
            Some(row) if self.pane.on() => match self.below(row) {
                Some(below) => {
                    self.pane
                        .render(frame, body, |w| self.preview_top(row, ctx, w), below, ctx)
                }
                None => body,
            },
            _ => body,
        };
        let cols = usize::from(body.width.max(1));
        // Once a frame: every row has the same.
        let c = Columns::new(cols, &self.widths);
        // The column heads over the parts, as landed's (NEX-288).
        let body = if self.board.is_some() && self.rows.iter().any(|r| r.item()) {
            let [heads, body] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
            frame.render_widget(crate::components::text::Row(c.heads(ctx.theme)), heads);
            body
        } else {
            body
        };
        let height = usize::from(body.height);
        self.drawn
            .set(Some((*ctx.theme, ctx.now_ms, cols, ctx.narrow)));
        if self.board.is_none() || height == 0 {
            return;
        }
        let t = ctx.theme;
        // Each row with its lines: only rows on screen are built. The
        // chosen item and its lines stay on screen, and its line is kept
        // for the cursor (NEX-85).
        let window = self.list.window(
            height,
            self.rows.len(),
            |i| self.rows[i].kind(),
            |i| self.lines(self.rows[i], &c, ctx).len(),
        );
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut chosen = None;
        for i in window {
            let r = &self.rows[i];
            let mut own = self.lines(*r, &c, ctx).into_iter();
            let key = self.key_of(*r);
            let picked = i == self.list.at() && r.item();
            if picked {
                chosen = Some(lines.len());
            }
            if let Some(mut first) = own.next() {
                let lead = first.spans.first_mut().filter(|s| s.content == " ");
                let mark = key.as_ref().is_some_and(|k| self.marks.contains(k));
                // The cursor in the first cell, as in the list; else
                // the mark of a change not seen yet (NEX-255).
                match lead {
                    Some(lead) if picked => *lead = Span::styled(t.icons.cursor, t.accent),
                    Some(lead) if mark => *lead = Span::styled(t.icons.mark, t.new),
                    _ => {}
                }
                let first = if picked {
                    first.style(t.selected)
                } else {
                    first
                };
                let under = if picked { t.selected.bg } else { None };
                let tint = key.as_ref().and_then(|k| self.tint_now(k, under, ctx));
                lines.push(match tint {
                    Some(colour) => {
                        let style = first.style.bg(colour);
                        first.style(style)
                    }
                    None => first,
                });
            }
            lines.extend(own);
        }
        lines.truncate(height);
        frame.render_widget(Paragraph::new(lines), body);
        if let Some(at) = chosen {
            ctx.select_row(body, at);
        }
    }
}
