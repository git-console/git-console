//! The review queue: the first screen (NEX-11).
//!
//! Layout and wording follow `docs/research/engineering/15-pr-list-ux.md`
//! and the founder's choices: glyph columns for CI and review, recently
//! updated first, stale mark after two missed polls. Data accuracy rules
//! (AGENTS.md): unknown is `?`, never a state; "nothing waiting" only after a
//! successful sync; old data stays on screen with its age after a failure.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use gic_core::cache::{PrSummary, SectionView, SyncStatus};
use gic_core::filter::Facets;
use gic_core::prefs::Prefs;
use gic_core::scope::{People, Who};
use gic_core::session::{Command, LIST_LIMIT, Section, Update, schedule};
use gic_core::sort::{By, Order};
use gic_core::web::Page;
use gic_proto::{Mergeable, PrId, PrState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use std::cell::Cell;

use super::columns::{self, Col, Grid, Repos, Sizes};
use super::facets;
use super::filter_line::{self, FilterLine};
use super::form;
use super::list_view::{ListCursor, Viewport};
use super::popup::{Choice, centred, skip_to};
use super::rows::{Gone, Place, Places};
use super::status::{Fresh, Message};
use super::tabs::Fit;
use super::text::{cell, clean, fit, fit_middle, right, width};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{age, ago};
use crate::keys::{self, Entry, Group, HELP_ONLY, Key};
use crate::subject::Subject;

/// Data older than two missed polls is marked stale (founder, 2026-09-24).
pub const STALE_AFTER_MS: i64 = 2 * schedule::FOCUSED.as_millis() as i64;

/// The list's keys (NEX-44). The index is the action in `run`.
const KEYS: &[Entry] = &[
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
            Key::char('j'),
            Key::plain(KeyCode::Down),
            Key::char('k'),
            Key::plain(KeyCode::Up),
        ],
        hint: "j/k",
        label: "move",
        priority: 2,
        group: Group::Navigate,
        short: "move",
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
    // NEX-231: Ctrl-D stays the drafts switch here (founder, 2026-10-24).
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
        label: "sync",
        priority: 3,
        group: Group::View,
        short: "sync",
    },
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
        keys: &[
            Key::plain(KeyCode::Tab),
            Key::plain(KeyCode::BackTab),
            Key::char('1'),
            Key::char('2'),
            Key::char('3'),
            Key::char('4'),
            Key::char('5'),
            Key::char('6'),
            Key::char('7'),
            Key::char('8'),
            Key::char('9'),
        ],
        hint: "tab/1-9",
        label: "tabs",
        priority: 4,
        group: Group::Navigate,
        short: "tabs",
    },
    Entry {
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 5,
        group: Group::Act,
        short: "browser",
    },
    crate::keys::CHECKS,
    crate::keys::DIFF,
    // Shift opens a view (NEX-158): the open PRs that change the same
    // files (NEX-173).
    Entry {
        keys: &[Key::char('O')],
        hint: "O",
        label: "overlap",
        priority: 5,
        group: Group::GoTo,
        short: "overlap",
    },
    crate::keys::COPY,
    // Ctrl switches (founder, 2026-10-05, NEX-159), as in k9s: lowercase
    // acts on the item, Shift opens a view.
    Entry {
        keys: &[Key::ctrl('d')],
        hint: "ctrl-d",
        label: "hide/show drafts",
        priority: 5,
        group: Group::View,
        short: "drafts",
    },
    // Lowercase acts on the list's filter and order (NEX-159).
    Entry {
        keys: &[Key::char('f')],
        hint: "f",
        label: "filter by value",
        priority: 5,
        group: Group::View,
        short: "values",
    },
    Entry {
        keys: &[Key::char('s')],
        hint: "s",
        label: "sort",
        priority: 5,
        group: Group::View,
        short: "sort",
    },
    // NEX-167: opens the PR and its merge dialog; nothing is sent
    // without `y`.
    Entry {
        keys: &[Key::char('m')],
        hint: "m",
        label: "merge, when ready",
        priority: HELP_ONLY,
        group: Group::Act,
        short: "merge",
    },
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    crate::keys::XRAY,
];

/// `KEYS` for each number of tabs.
static BY_TABS: crate::keys::ByTabs<{ KEYS.len() }> = crate::keys::by_tabs(KEYS, SECTION);

const OPEN: usize = 0;
const MOVE: usize = 1;
const ENDS: usize = 2;
const PAGE: usize = 3;
const SYNC: usize = 4;
const FILTER: usize = 5;
const CLEAR: usize = 6;
const SECTION: usize = 7;
const BROWSE: usize = 8;
const CI: usize = 9;
const DIFF: usize = 10;
const OVERLAP: usize = 11;
const DRAFTS: usize = 13;
const FACETS: usize = 14;
const SORT: usize = 15;
const MERGE: usize = 16;
const PREVIEW: usize = 17;
const SCROLL_PREVIEW: usize = 18;
const XRAY: usize = 19;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[(DIFF, Goal::Diff), (CI, Goal::Checks), (XRAY, Goal::Xray)];

/// A popup over the list (NEX-159).
enum Popup {
    /// `f`: the values of each `/` field in the rows shown (NEX-399),
    /// each with how many rows its word keeps. Counted when it opens, and
    /// again when the rows change (NEX-181).
    Facets,
    /// `s`: the orders, then "reverse".
    Sort(Choice),
}

/// The sort popup's title: its keys.
const SORT_TITLE: &str = "sort";
/// The keys on its bottom border (NEX-259).
const SORT_KEYS: &[(&str, &str)] = &[
    ("j/k", "move"),
    ("g/G", "ends"),
    ("enter", "sort"),
    ("esc/q", "close"),
];

/// A row's comment count moved (NEX-268).
struct Moved {
    way: gic_core::changes::Count,
    /// Its cell is tinted: not when the read moved more than
    /// `TINTS_AT_MOST` counts.
    tinted: bool,
    /// The first frame that drew the row; `None`: not drawn yet.
    since: Cell<Option<i64>>,
}

/// At most this many rows changed by one sync get a tint (doc 39 §10).
const TINTS_AT_MOST: usize = 8;

/// Rows at the top of the list that prefetch reads.
const PREFETCH_TOP: usize = 5;

pub struct PrListView {
    /// Every section, in the session's order; `active` is on screen.
    sections: Vec<Section>,
    active: usize,
    /// The PR last chosen in each section, by its key: Tab and back
    /// comes back to it (NEX-257).
    picks: Places<String, PrId>,
    /// `login@host` of the data on screen.
    account: Option<String>,
    host: String,
    view: Option<SectionView>,
    filter: Option<FilterLine<PrSummary>>,
    /// The values the session sent, for the filter's popup (NEX-179).
    values: std::sync::Arc<gic_core::complete::Values>,
    /// Positions in `prs()` of the rows that pass the filter, in the
    /// section's order.
    shown: Vec<usize>,
    /// Drafts are hidden (Ctrl-D, NEX-159); saved per account by the
    /// session.
    hide_drafts: bool,
    /// The section on screen's order (`s`, NEX-159), and every section's
    /// as the session last sent and the user since chose.
    order: Order,
    prefs: Prefs,
    popup: Option<Popup>,
    /// The facet `f` last had chosen, by its word (NEX-246). `s` opens
    /// on the order on screen instead (NEX-159).
    facets: facets::Picker,
    /// Drafts that pass the `/` filter but the switch hides.
    drafts_hidden: usize,
    /// The scope every view applies (NEX-321).
    scope: gic_core::scope::Active,
    /// Rows that pass the `/` filter and the drafts switch but the scope
    /// hides, and the rows in the scope with no filter.
    outside: usize,
    in_scope: usize,
    /// Each section's size as stored (NEX-405), from the session.
    sizes: Vec<gic_core::cache::SectionSize>,
    /// What each tab says of its section's size, in the sections' order:
    /// counted under the scope when the sizes, the scope or the filter
    /// change, never at a frame.
    counts: Vec<Size>,
    /// The time of the last frame: `ci:` filters on the CI shown then
    /// (NEX-159). A section update filters again, so it lags at most one
    /// poll behind the frame.
    now_ms: Cell<i64>,
    syncing: bool,
    /// The session connects: it reads the token (NEX-182).
    connecting: bool,
    /// The selected PR left the list in an update: said once in the
    /// header (NEX-157), also after Back when the PR view was on top
    /// (NEX-202). Dropped if the PR is listed again first.
    left: Option<(PrId, Message)>,
    /// What the last key did, for the header: the drafts switch names
    /// the key that undoes it (NEX-231).
    note: Option<Message>,
    /// The cache read of the list failed (the app has the other causes).
    unread: Option<form::Blocked>,
    cursor: ListCursor,
    viewport: Cell<Viewport>,
    /// The PRs last asked to prefetch (NEX-94).
    prefetch: super::prefetch::Prefetch,
    /// Rows a sync changed (NEX-255): marked until selected. A row the
    /// filter or the drafts switch hides keeps its mark (NEX-279).
    marks: std::collections::HashSet<PrId>,
    /// The marks on rows shown: only these hold the order and count in
    /// the chip, since only these can be seen (NEX-279).
    marks_shown: usize,
    /// Their tints: why, and when the fade started (the first frame that
    /// drew the row; `None`: not drawn yet).
    tints: std::collections::HashMap<PrId, (gic_core::changes::Change, Cell<Option<i64>>)>,
    /// The comment counts a sync moved (NEX-268), until the user chose
    /// the row with the arrow on screen.
    moved: std::collections::HashMap<PrId, Moved>,
    /// The last known conflict answer of each row's head, across reads
    /// (NEX-412): GitHub's UNKNOWN between two answers is skipped.
    merges: gic_core::changes::Merges,
    /// The last sync changed more rows than `TINTS_AT_MOST`: no tints; a
    /// chip counts the marks.
    burst: bool,
    /// The order on screen before a sync, while marks are pending: rows
    /// do not move under the user (doc 39 §10). Taken by the next
    /// `refilter`.
    hold: Option<Vec<PrId>>,
    /// The columns' widest values, and whether they were measured under
    /// a scope; `None`: the rows or the scope changed since (#643).
    widest: Widest,
    measured: Option<bool>,
    /// The selected PR's preview (NEX-254).
    preview: super::preview::Preview,
    /// `p`'s choice, shared with every view that has a preview. The
    /// list keeps its own size (`size`), learned at its own frame.
    pane: super::preview::Shared,
    /// The terminal's size at the last frame: the preview needs
    /// `preview::ROOM`.
    size: Cell<(u16, u16)>,
}

impl PrListView {
    /// `sections` in the order the session got them; the first is shown.
    pub fn new(sections: Vec<Section>) -> Self {
        assert!(!sections.is_empty(), "at least one section");
        Self {
            sections,
            active: 0,
            account: None,
            host: "github.com".into(),
            view: None,
            filter: None,
            values: std::sync::Arc::default(),
            shown: Vec::new(),
            hide_drafts: false,
            order: Order::default(),
            prefs: Prefs::default(),
            popup: None,
            facets: facets::Picker::default(),
            picks: Places::default(),
            drafts_hidden: 0,
            scope: gic_core::scope::Active::Off,
            outside: 0,
            in_scope: 0,
            sizes: Vec::new(),
            counts: Vec::new(),
            now_ms: Cell::new(0),
            syncing: false,
            connecting: false,
            left: None,
            note: None,
            unread: None,
            cursor: ListCursor::new(0),
            viewport: Cell::new(Viewport::default()),
            prefetch: Default::default(),
            marks: Default::default(),
            marks_shown: 0,
            tints: Default::default(),
            moved: Default::default(),
            merges: Default::default(),
            burst: false,
            hold: None,
            widest: Widest::default(),
            measured: None,
            preview: super::preview::Preview::default(),
            pane: super::preview::Shared::default(),
            size: Cell::new((0, 0)),
        }
    }

    /// The terminal has room for the preview.
    fn preview_room(&self) -> bool {
        super::preview::room(self.size.get())
    }

    /// The preview is on screen: switched on, with room for it.
    fn preview_on(&self) -> bool {
        !self.pane.hidden() && self.preview_room()
    }

    fn title(&self) -> &str {
        &self.sections[self.active].title
    }

    /// Show another section. Its rows come from the session; until then the
    /// list is empty, never the old section's rows under the new title.
    fn switch(&mut self, index: usize) -> Action {
        if index >= self.sections.len() || index == self.active {
            return Action::None;
        }
        if let (Some(pr), Some(view)) = (self.selected(), &self.view) {
            let place = Place {
                at: self.cursor.selected().unwrap_or(0),
                key: Some(pr.id.clone()),
                offset: self.viewport.get().offset,
            };
            self.picks.leave(view.key.clone(), place, self.under());
        }
        self.active = index;
        self.order = self.prefs.sort(&self.sections[index].key);
        self.popup = None;
        self.left = None;
        self.view = None;
        self.shown.clear();
        self.marks_shown = 0;
        self.cursor = ListCursor::new(0);
        self.viewport.set(Viewport::default());
        Action::Send(Command::Show(index))
    }

    /// What narrows the rows: a section's place holds under it.
    fn under(&self) -> String {
        let filter = self.filter.as_ref().map(FilterLine::text);
        let drafts = if self.hide_drafts { "no drafts" } else { "" };
        format!("{}\n{drafts}", super::rows::under(filter, &self.scope))
    }

    fn prs(&self) -> &[PrSummary] {
        self.view.as_ref().map_or(&[], |v| v.prs.as_slice())
    }

    fn sync(&self) -> Option<&SyncStatus> {
        self.view.as_ref().and_then(|v| v.sync.as_ref())
    }

    fn selected(&self) -> Option<&PrSummary> {
        self.cursor.selected().and_then(|pos| self.shown_pr(pos))
    }

    fn shown_pr(&self, pos: usize) -> Option<&PrSummary> {
        self.shown.get(pos).and_then(|&i| self.prs().get(i))
    }

    /// Apply the filter and the order to the rows, and select `keep` if
    /// it is shown. If not, `first` selects the first row; otherwise the
    /// cursor stays in place (clamped).
    fn refilter(&mut self, keep: Option<PrId>, first: bool) {
        let filter = self.filter.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        // The scope under the `/` filter (NEX-321): none while the filter
        // asks for a repo outside it. As `tab_scope`, by field: the rows
        // are set while it is held.
        let scope = match filter {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        };
        let held = |p: &PrSummary| scope.is_none_or(|s| s.holds_pr(p));
        let me = self.account.as_deref().map(super::text::login_of);
        let mut drafts = 0;
        let mut outside = 0;
        self.shown = self
            .prs()
            .iter()
            .enumerate()
            .filter(|(_, p)| filter.is_none_or(|f| f.matches(p, now)))
            .filter(|(_, p)| {
                let hide = self.hide_drafts && p.is_draft;
                drafts += usize::from(hide);
                !hide
            })
            .filter(|(_, p)| {
                let held = held(p);
                outside += usize::from(!held);
                held
            })
            .map(|(i, _)| i)
            .collect();
        self.outside = outside;
        self.in_scope = self.prs().iter().filter(|p| held(p)).count();
        // The columns fit the rows the list holds under the scope, not
        // what `/` shows of them (#643).
        let scoped = scope.is_some();
        if self.measured != Some(scoped) {
            let widest = Widest::of(self.prs().iter().filter(|p| held(p)), me);
            self.widest = widest;
            self.measured = Some(scoped);
        }
        self.counts = counts(&self.sections, &self.sizes, scope);
        let prs = self.view.as_ref().map_or(&[][..], |v| v.prs.as_slice());
        gic_core::sort::sort(&mut self.shown, prs, self.order, now);
        self.marks_shown = if self.marks.is_empty() {
            0
        } else {
            let marks = &self.marks;
            self.shown
                .iter()
                .filter(|&&i| marks.contains(&prs[i].id))
                .count()
        };
        // NEX-255: while marks are pending, rows keep their place. Only a
        // mark on a row shown holds them (NEX-279): a hidden row is never
        // seen, and its mark would hold them for good.
        if let Some(before) = self.hold.take()
            && self.marks_shown > 0
        {
            super::list_view::hold(&mut self.shown, &before, |i| &prs[i].id);
        }
        self.drafts_hidden = drafts;
        self.cursor.set_total(self.shown.len());
        let found = keep.and_then(|id| {
            (0..self.shown.len()).find(|&pos| self.shown_pr(pos).is_some_and(|p| p.id == id))
        });
        match found {
            Some(pos) => self.cursor.select(pos),
            None if first && !self.shown.is_empty() => self.cursor.select(0),
            None => {}
        }
    }

    /// The applied filter changed: filter again; the first match is
    /// selected when the selected PR no longer passes.
    fn filter_changed(&mut self) {
        let keep = self.selected().map(|p| p.id.clone());
        self.refilter(keep, true);
    }

    /// Esc: no filter; the selected PR stays selected.
    fn clear_filter(&mut self) {
        let keep = self.selected().map(|p| p.id.clone());
        self.filter = None;
        self.refilter(keep, false);
    }

    /// What a step of the filter does to the list.
    fn filter_step(&mut self, step: filter_line::Step) -> Action {
        match step {
            filter_line::Step::Changed => self.filter_changed(),
            filter_line::Step::Cleared => self.clear_filter(),
            filter_line::Step::Move(KeyCode::Up) => self.cursor.up(),
            filter_line::Step::Move(_) => self.cursor.down(),
            filter_line::Step::Kept => {}
        }
        Action::Consumed
    }

    /// Keys while the filter input has focus. With no value popup, Up and
    /// Down still move the selection, so a match can be picked without
    /// leaving the input; while it shows, they choose a value (NEX-179).
    fn filter_key(&mut self, key: KeyEvent) -> Action {
        let Some(f) = self.filter.as_mut() else {
            return Action::None;
        };
        let step = f.key(key, &self.values);
        self.filter_step(step)
    }

    /// Keys while a popup is open: it takes every key.
    fn popup_key(&mut self, key: KeyEvent) -> Action {
        let Some(popup) = self.popup.take() else {
            return Action::None;
        };
        match popup {
            Popup::Facets => {
                if let Some(word) = self.facets.key(key) {
                    let step = filter_line::toggle(&mut self.filter, &word);
                    self.filter_step(step);
                }
                if self.facets.is_open() {
                    self.popup = Some(Popup::Facets);
                }
            }
            Popup::Sort(mut choice) => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                let n = By::ALL.len() + 1;
                match key.code {
                    _ if choice.key(&key, n) => {}
                    KeyCode::Enter => {
                        let order = match By::ALL.get(choice.get()) {
                            Some(by) => Order {
                                by: *by,
                                reverse: false,
                            },
                            None => Order {
                                reverse: !self.order.reverse,
                                ..self.order
                            },
                        };
                        return self.sort_by(order);
                    }
                    KeyCode::Esc => return Action::Consumed,
                    KeyCode::Char('q') if !ctrl => return Action::Consumed,
                    _ => {}
                }
                self.popup = Some(Popup::Sort(choice));
            }
        }
        Action::Consumed
    }

    /// Sort the section on screen so, and save the order for the section
    /// (NEX-159). The first row is selected: a live check kept the old
    /// row selected in the middle of the new order, and the top was out
    /// of view.
    fn sort_by(&mut self, order: Order) -> Action {
        let section = self.sections[self.active].key.clone();
        self.order = order;
        self.prefs.set_sort(&section, order);
        self.refilter(None, true);
        self.viewport.set(Viewport::default());
        Action::Send(Command::Sort { section, order })
    }

    /// `s`: the popup opens on the order on screen.
    fn open_sort(&mut self) {
        let at = By::ALL
            .iter()
            .position(|b| *b == self.order.by)
            .unwrap_or_default();
        let mut choice = Choice::default();
        for _ in 0..at {
            choice.down(By::ALL.len() + 1);
        }
        self.popup = Some(Popup::Sort(choice));
    }

    /// `f`: count the facets of the rows shown now. Once, from memory:
    /// never a cache read on a key. It opens on the facet it last had
    /// chosen (NEX-246).
    fn open_facets(&mut self) {
        self.facets.open(
            self.facets(),
            self.filter.as_ref().map_or("", FilterLine::text),
        );
        self.popup = Some(Popup::Facets);
    }

    /// The facets of the rows shown: every field of the list's `/`
    /// (NEX-399), counted as of the time the filter reads them.
    fn facets(&self) -> Facets {
        let prs = self.prs();
        Facets::for_rows(
            self.shown.iter().filter_map(|&i| prs.get(i)),
            self.now_ms.get(),
        )
    }

    /// The open popup, over the list.
    fn draw_popup(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        match &self.popup {
            Some(Popup::Facets) => self.facets.render(
                frame,
                area,
                ctx.theme,
                self.filter.as_ref().map_or("", FilterLine::text),
            ),
            Some(Popup::Sort(choice)) => self.render_sort(frame, area, ctx, *choice),
            None => {}
        }
    }

    fn render_sort(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>, choice: Choice) {
        let t = ctx.theme;
        let mut rows: Vec<Line<'static>> = By::ALL
            .iter()
            .map(|by| {
                let mark = if *by == self.order.by {
                    t.icons.ok
                } else {
                    " "
                };
                Line::from(vec![
                    Span::styled(format!(" {mark} "), t.good),
                    Span::styled(format!("{:<9}", by.name()), t.key),
                    Span::styled(by.first(false), t.muted),
                ])
            })
            .collect();
        rows.push(Line::from(vec![
            Span::raw("   "),
            Span::styled(format!("{:<9}", "reverse"), t.key),
            Span::styled(self.order.by.first(!self.order.reverse), t.muted),
        ]));
        let width = area.width.saturating_sub(4).min(56);
        let height = u16::try_from(rows.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height);
        let rect = centred(area, width, height);
        let skip = skip_to(choice.get(), usize::from(height.saturating_sub(2)));
        let lines: Vec<Line<'static>> = rows
            .into_iter()
            .enumerate()
            .skip(skip)
            .map(|(i, l)| {
                if i == choice.get() {
                    super::popup::with_cursor(l, t).style(t.selected)
                } else {
                    l
                }
            })
            .collect();
        super::popup::backdrop(frame);
        frame.render_widget(Clear, rect);
        frame.render_widget(
            Paragraph::new(lines).block(t.popup(SORT_TITLE, SORT_KEYS)),
            rect,
        );
        // The chosen row, for screen readers (NEX-85).
        let inner = rect.inner(ratatui::layout::Margin::new(1, 1));
        if let Some(row) = choice.get().checked_sub(skip) {
            ctx.select_row(inner, row);
        }
    }

    /// Another account: nothing of the old one may stay on screen. The new
    /// account's cached list follows at once.
    fn set_account(&mut self, label: &str) {
        if self.account.as_deref().is_some_and(|old| old != label) {
            self.view = None;
            self.shown.clear();
            self.filter = None;
            self.hide_drafts = false;
            self.order = Order::default();
            self.prefs = Prefs::default();
            self.popup = None;
            self.facets = facets::Picker::default();
            self.picks.clear();
            self.drafts_hidden = 0;
            self.scope = gic_core::scope::Active::Off;
            self.outside = 0;
            self.sizes.clear();
            self.counts.clear();
            self.syncing = false;
            self.cursor = ListCursor::new(0);
            self.viewport.set(Viewport::default());
            self.pane.set_hidden(false);
            self.preview.clear();
            // A PR's ID is the same in each account on one host: a mark
            // of the old account must not show in the new one (NEX-279).
            self.marks.clear();
            self.marks_shown = 0;
            self.tints.clear();
            self.moved.clear();
            self.merges.clear();
            self.burst = false;
            self.hold = None;
        }
        self.account = Some(label.to_owned());
        if let Some((_, host)) = label.rsplit_once('@') {
            self.host = host.to_owned();
        }
    }

    /// Replace the data; keep the same PR selected if it is still listed.
    /// New rows. The selected PR stays selected; if it left the list, the
    /// row now in its place is selected (the nearest) and the status line
    /// says so.
    fn set_view(&mut self, view: SectionView) {
        let keep = self
            .selected()
            .map(|p| (p.id.clone(), p.pr_ref.to_string()));
        // Another section on screen: the PR last chosen there, if it is
        // still listed; no note when it is gone.
        let picked = match &self.view {
            Some(old) if old.key == view.key => None,
            _ => self.picks.back(&view.key, &self.under()),
        };
        // What changed since the last read of this section (NEX-255):
        // nothing on a first load or another section. The pages of a
        // section's first sync are one first load: a read changes rows
        // only once the section had a whole sync (NEX-278, H2: else each
        // page marked the next as changes and held the order).
        let (changed, moved) = match &self.view {
            Some(old)
                if old.key == view.key
                    && old
                        .sync
                        .as_ref()
                        .is_some_and(|s| s.last_synced_at_ms.is_some()) =>
            {
                (
                    gic_core::changes::of(&old.prs, &view.prs, self.now_ms.get(), &mut self.merges),
                    gic_core::changes::comments(&old.prs, &view.prs),
                )
            }
            _ => {
                // Not compared, but its answers stay known (NEX-412).
                self.merges.keep(&view.prs);
                (Vec::new(), Vec::new())
            }
        };
        // Marks and tints of rows that left the list go too.
        let listed: std::collections::HashSet<&PrId> = view.prs.iter().map(|p| &p.id).collect();
        self.marks.retain(|id| listed.contains(id));
        self.tints.retain(|id, _| listed.contains(id));
        self.moved.retain(|id, _| listed.contains(id));
        let tinted = moved.len() <= TINTS_AT_MOST;
        for (id, way) in moved {
            let since = Cell::new(None);
            self.moved.insert(id, Moved { way, tinted, since });
        }
        // More than a handful at once: no tints, a chip (doc 39 §10).
        let tinted = changed.len() <= TINTS_AT_MOST;
        // `marks_shown` still counts before this sync: a hidden mark
        // keeps no burst going (NEX-279).
        self.burst = !tinted || (self.burst && self.marks_shown > 0);
        for (id, change) in changed {
            if tinted {
                self.tints.insert(id.clone(), (change, Cell::new(None)));
            }
            self.marks.insert(id);
        }
        if !self.marks.is_empty() {
            let shown: Vec<PrId> = (0..self.shown.len())
                .filter_map(|pos| self.shown_pr(pos).map(|p| p.id.clone()))
                .collect();
            self.hold = Some(shown);
        }
        self.view = Some(view);
        self.measured = None;
        let first = picked.as_ref().is_some_and(|(_, g)| *g == Gone::First);
        if let Some((place, _)) = &picked {
            // Its row and the rows around it, as the user left them.
            self.cursor.set_total(self.prs().len());
            self.cursor.select(place.at);
            self.viewport.set(Viewport {
                offset: place.offset,
                ..self.viewport.get()
            });
        }
        let picked = picked.and_then(|(p, _)| p.key);
        self.refilter(keep.as_ref().map(|(id, _)| id.clone()).or(picked), first);
        // A PR back in the list before the message was shown: it is no
        // longer true.
        if self
            .left
            .as_ref()
            .is_some_and(|(id, _)| self.prs().iter().any(|p| &p.id == id))
        {
            self.left = None;
        }
        if let Some((id, name)) = keep
            && self.selected().is_none_or(|p| p.id != id)
        {
            let said = Message::info(format!("{} is no longer in this list", clean(&name)));
            self.left = Some((id, said));
        }
        self.seen();
    }

    /// `line` with its change tint now (NEX-255). The fade starts at the
    /// first frame that draws the row, so a change that arrives while the
    /// user looks elsewhere still fades in front of them.
    fn tinted(
        &self,
        line: Line<'static>,
        pr: &PrSummary,
        selected: bool,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let Some((change, since)) = self.tints.get(&pr.id) else {
            return line;
        };
        let start = since.get().unwrap_or_else(|| {
            since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        let under = if selected {
            ctx.theme.selected.bg
        } else {
            None
        };
        match crate::fx::tint(*change, start, ctx.now_ms, under, ctx.theme).colour {
            Some(colour) => {
                let style = line.style.bg(colour);
                line.style(style)
            }
            None => line,
        }
    }

    /// The arrow of a row whose comment count moved, and its cell's tint
    /// now (NEX-268). The tint starts at the first frame that draws the
    /// row, and gives way to the row's own.
    fn arrow(&self, pr: &PrSummary, selected: bool, ctx: &Ctx<'_>) -> Option<Arrow> {
        let t = ctx.theme;
        let m = self.moved.get(&pr.id)?;
        let start = m.since.get().unwrap_or_else(|| {
            m.since.set(Some(ctx.now_ms));
            ctx.now_ms
        });
        let under = if selected { t.selected.bg } else { None };
        let row = self.tints.get(&pr.id).is_some_and(|(change, since)| {
            let since = since.get().unwrap_or(ctx.now_ms);
            crate::fx::tint(*change, since, ctx.now_ms, None, t)
                .colour
                .is_some()
        });
        let update = gic_core::changes::Change::Update;
        let tint = crate::fx::tint(update, start, ctx.now_ms, under, t).colour;
        Some(Arrow {
            glyph: match m.way {
                gic_core::changes::Count::Up => t.icons.up,
                gic_core::changes::Count::Down => t.icons.down,
            },
            tint: tint.filter(|_| m.tinted && !row),
        })
    }

    /// The chosen row's arrow was on screen: the next key takes it.
    fn arrow_seen(&mut self) {
        if let Some(id) = self.selected().map(|p| p.id.clone())
            && self.moved.get(&id).is_some_and(|m| m.since.get().is_some())
        {
            self.moved.remove(&id);
        }
    }

    /// The selected row is seen: its mark goes; its tint fades on
    /// (NEX-255). The chip ends with the last mark shown (NEX-279).
    fn seen(&mut self) {
        if let Some(id) = self.selected().map(|p| p.id.clone())
            && self.marks.remove(&id)
        {
            self.marks_shown -= 1;
        }
        if self.marks_shown == 0 {
            self.burst = false;
        }
    }

    /// Stale: no successful sync yet, the last attempt failed, or two
    /// polls were missed since the last successful sync ended. From its
    /// end, not its start: a big section's sync takes 90 s, and healthy
    /// syncs must not read STALE (NEX-103). A status from before the end
    /// was stored counts from the start.
    pub fn is_stale(&self, now_ms: i64) -> bool {
        match self.sync() {
            None => true,
            Some(s) => {
                s.last_error.is_some()
                    || s.last_synced_end_ms
                        .or(s.last_synced_at_ms)
                        .is_none_or(|t| now_ms - t > STALE_AFTER_MS)
            }
        }
    }

    fn title_line(&self, ctx: &Ctx<'_>, width_cells: u16) -> Line<'static> {
        let t = ctx.theme;
        let cols = usize::from(width_cells);
        // The filter is in the bottom row (doc 73, rule 9).
        let mut filter: Vec<Span<'static>> = self.drafts_span(ctx).into_iter().collect();
        // NEX-255: a sync changed too many rows to tint them.
        if self.burst && self.marks_shown > 0 {
            filter.push(Span::styled(
                format!("{} {} updated ", t.icons.mark, self.marks_shown),
                t.new,
            ));
        }
        // How fresh the list is: the app's header (NEX-157). The order is
        // the one on screen (NEX-159).
        let arrow = if self.order.by.descending(self.order.reverse) {
            t.icons.sort_desc
        } else {
            t.icons.sort_asc
        };
        let mut note = if t.has_colour() {
            vec![
                Span::styled(" sort ", t.faint),
                Span::styled(format!("{} {arrow} ", self.order.by.name()), t.muted),
            ]
        } else {
            vec![Span::raw(format!(
                " sort: {} {arrow} ",
                self.order.by.name()
            ))]
        };
        let tabs_width = |spans: &[Span]| spans.iter().map(|s| width(&s.content)).sum::<usize>();
        // The tabs get the room the filter and the order leave, and never
        // pass it: the names of the others give way from the right
        // (NEX-340), then their counts, then whole tabs (review of #576).
        let room = |filter: &[Span], note: &[Span]| {
            cols.saturating_sub(tabs_width(filter) + 2 + tabs_width(note))
        };
        let (mut spans, mut fit) = self.tabs(ctx, room(&filter, &note));
        if fit < Fit::Whole {
            // Narrower still: the hidden drafts are always counted.
            filter = self.drafts_span(ctx).into_iter().collect();
            (spans, fit) = self.tabs(ctx, room(&filter, &note));
        }
        if fit == Fit::Cut {
            // The order goes before the name of the tab on screen.
            note.clear();
            spans = self.tabs(ctx, room(&filter, &note)).0;
        }
        let note_w = tabs_width(&note);
        spans.extend(filter);
        let used = tabs_width(&spans) + 2 + note_w;
        spans.push(Span::styled(t.icons.rule.repeat(2), t.rule));
        spans.extend(note);
        let rest = cols.saturating_sub(used);
        spans.push(Span::styled(t.icons.rule.repeat(rest), t.rule));
        Line::from(spans)
    }

    /// `drafts hidden (3)` while Ctrl-D hides drafts (NEX-159): hidden rows
    /// are always counted.
    fn drafts_span(&self, ctx: &Ctx<'_>) -> Option<Span<'static>> {
        self.hide_drafts.then(|| {
            Span::styled(
                format!("drafts hidden ({}) ", self.drafts_hidden),
                ctx.theme.warn,
            )
        })
    }

    /// The scope's name while it hides rows (NEX-321).
    fn scope_label(&self) -> Option<String> {
        self.scope
            .scope()
            .filter(|_| self.outside > 0)
            .map(|s| clean(s.label()))
    }

    /// `2 PRs outside scope work · S changes the scope`: under the rows
    /// while the scope hides some (NEX-321), so a hidden PR is never
    /// silent.
    fn outside_line(&self, cols: usize, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let hidden = self
            .scope_label()
            .map(|label| format!("{} outside scope {label}", count(self.outside, "PR")));
        super::scope_line(" ", hidden, self.tab_scope(), People::PRS, cols, ctx.theme)
    }

    /// What section `i`'s tab says of its size (NEX-405). The one on
    /// screen counts its rows as shown; the others, and the one on screen
    /// before its rows come, their stored sizes.
    fn size(&self, i: usize) -> Size {
        if i == self.active && self.view.is_some() {
            let scoped = self.tab_scope().is_some();
            Size::of(self.sync(), self.prs().len(), self.in_scope, scoped)
        } else {
            self.counts.get(i).cloned().unwrap_or(Size::Unknown)
        }
    }

    /// The scope the rows and the tab counts are under (NEX-321): none
    /// while the `/` filter asks for a repo outside it.
    fn tab_scope(&self) -> Option<&gic_core::scope::Scope> {
        match self.filter.as_ref().map(FilterLine::applied) {
            Some(f) => self.scope.under(f),
            None => self.scope.scope(),
        }
    }

    /// The section tabs, each with its count (NEX-405), drawn by
    /// `tabs::spans` in `cols`, with how much fits. One
    /// section has no tab: its title and count.
    fn tabs(&self, ctx: &Ctx<'_>, cols: usize) -> (Vec<Span<'static>>, Fit) {
        let t = ctx.theme;
        let tab = |i: usize| -> (String, Style, bool) {
            match self.size(i) {
                Size::Unknown => (t.icons.unknown.to_owned(), t.muted, false),
                Size::Short(text) => (format!("({text})"), t.warn, true),
                Size::Rows(n) => (n.to_string(), t.muted, false),
            }
        };
        if self.sections.len() == 1 {
            let (count, tone, _) = tab(0);
            // The accent says a count is known (review of #576).
            let tone = match self.size(0) {
                Size::Rows(_) if t.has_colour() => t.accent,
                _ => tone,
            };
            let spans = vec![
                Span::styled(format!(" {} ", self.title()), t.body),
                Span::styled(format!("{count} "), tone),
            ];
            return (spans, Fit::Whole);
        }
        let tabs: Vec<_> = self
            .sections
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let (count, tone, short) = tab(i);
                super::tabs::Tab {
                    name: &s.title,
                    count,
                    tone,
                    short,
                }
            })
            .collect();
        super::tabs::spans(t, &tabs, self.active, cols)
    }

    /// The header's freshness line (NEX-157). The banner over the rows
    /// says why a sync failed (NEX-254).
    fn fresh_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let s = self.sync();
        let failed = match (&self.unread, s.and_then(|s| s.last_error.as_ref())) {
            (Some(b), _) => Some(b.header()),
            (None, Some(_)) => Some(super::status::SYNC_FAILED),
            (None, None) => None,
        };
        Fresh {
            at_ms: s.and_then(|s| s.last_synced_at_ms),
            reading: self.syncing,
            connecting: self.connecting,
            failed,
            stale_after_ms: STALE_AFTER_MS,
            ended_ms: s.and_then(|s| s.last_synced_end_ms),
            no_age: None,
            no_age_short: None,
        }
        .line(ctx)
    }

    /// The banner over the rows (NEX-254): why the cache read failed, in
    /// red; or, when a sync failed, that the rows are the last good ones
    /// and how old they are, why it failed and when it tries again. The
    /// rows stay (cooldeck's STALE banner).
    fn banner(&self, ctx: &Ctx<'_>, area: Rect) -> Vec<Line<'static>> {
        let rows = !self.shown.is_empty();
        match &self.unread {
            Some(blocked) => blocked.lines(rows, area, ctx.theme),
            None => form::banner_lines(self.sync_banner(ctx), rows, area.width),
        }
    }

    fn sync_banner(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        // The app's banner says why no sync runs now (#774).
        if ctx.blocked.is_some() {
            return None;
        }
        let t = ctx.theme;
        // Why first: a narrow banner cuts at the right end, and the
        // header already says how old the data is.
        form::sync_banner(self.sync()?, ctx.now_ms, t)
    }

    /// The row under the list (as before NEX-157): what makes it
    /// incomplete, in warn. The count is in the section's tab; a failed
    /// sync is in the banner over the rows (NEX-254).
    fn status_line(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        let i = &t.icons;
        let now = ctx.now_ms;
        if ctx.blocked.is_some() {
            return Line::default();
        }
        let Some(s) = self.sync() else {
            return Line::default();
        };
        let warn = |text: String| Span::styled(text, t.warn);
        // The next try, when a backoff or the host's rate limit holds it.
        // With no rows the text over it says it.
        let next = s
            .next_allowed_at_ms
            .filter(|at| *at > now && s.last_error.is_none() && !self.prs().is_empty());
        let n = self.prs().len();
        let mut spans: Vec<Span<'static>> = Vec::new();
        if let Some(h) = &s.hidden {
            // Organizations keep some PRs from the token (NEX-63): the list
            // is incomplete for that reason; say why and what to do.
            spans.push(warn(format!(
                " · {} {} hidden: {} · {}",
                i.error,
                h.count,
                clean(&h.why),
                clean(&h.hint)
            )));
        } else if s.complete == Some(false) {
            spans.push(warn(format!(
                " · incomplete: {} shown",
                incomplete_count(n, s.total)
            )));
        } else if let Some(total) = s.total.filter(|t| cut_at_limit(n, *t)) {
            spans.push(warn(format!(" · first {n} of {total} shown")));
        }
        // The waiting-workflow read failed (NEX-104): the rows it did not
        // read stay "not checked".
        if let Some(why) = &s.waiting_error {
            spans.push(warn(format!(
                " · {} waiting workflows not read: {}",
                i.error,
                clean(why)
            )));
        }
        // A wait with no failure of its own: a rate limit on another
        // section holds every section (NEX-128). Say why `r` waits.
        if let Some(at) = next {
            spans.push(warn(format!(" · {}", form::held(at, now))));
        }
        // Rows the last sync did not see (NEX-91).
        let synced = s.last_synced_at_ms;
        let unseen = self.prs().iter().filter(|p| unseen(p, synced)).count();
        if unseen > 0 {
            // Short: at 80 columns the incomplete note comes first.
            spans.push(warn(format!(" · {unseen} not in last sync")));
        }
        // No count before them now: the first note needs no separator.
        if let Some(first) = spans.first_mut()
            && let Some(rest) = first.content.strip_prefix(" · ")
        {
            first.content = format!(" {rest}").into();
        }
        Line::from(spans)
    }

    /// A list with no rows.
    fn empty_text(&self, ctx: &Ctx<'_>) -> Vec<Line<'static>> {
        let blocked = ctx.blocked.or(self.unread.as_ref());
        let reading = self.syncing || self.connecting;
        if self.view.is_none() && blocked.is_none() && !reading {
            return vec![form::loading("the stored PRs", ctx.theme)];
        }
        form::NoRows {
            what: "PR",
            name: self.title(),
            sync: self.sync(),
            blocked,
            reading,
            stale: self.is_stale(ctx.now_ms),
            host: &self.host,
        }
        .lines(ctx.now_ms, ctx.theme)
    }
}

/// `1 draft`, `3 drafts`.
fn count(n: usize, what: &str) -> String {
    if n == 1 {
        format!("1 {what}")
    } else {
        format!("{n} {what}s")
    }
}

/// A short wait: "40s", "3m". Rounded up, so it never reads "0s".
pub(crate) fn wait(now_ms: i64, at_ms: i64) -> String {
    let secs = u64::try_from(at_ms - now_ms).unwrap_or(0).div_ceil(1_000);
    if secs < 60 {
        format!("{secs}s")
    } else {
        format!("{}m", secs.div_ceil(60))
    }
}

/// What a section's tab says of its size (NEX-405).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Size {
    /// Never synced, or not read: not known, never 0.
    Unknown,
    /// The last read did not see every PR, or the list stops at its
    /// limit: `n of total` or `n+`, in warn. Under a scope `held+`: the
    /// host's total counts every repo.
    Short(String),
    /// The PRs in the scope.
    Rows(usize),
}

impl Size {
    /// From a section's status, its rows (`n`) and those in the scope
    /// (`held`); `scoped`: a scope applies.
    fn of(sync: Option<&SyncStatus>, n: usize, held: usize, scoped: bool) -> Self {
        let short = |text: String| Self::Short(if scoped { format!("{held}+") } else { text });
        match sync {
            None
            | Some(SyncStatus {
                last_synced_at_ms: None,
                ..
            }) => Self::Unknown,
            Some(SyncStatus {
                complete: Some(false),
                total,
                ..
            }) => short(incomplete_count(n, *total)),
            // Complete, but the list stopped at LIST_LIMIT rows.
            Some(SyncStatus {
                total: Some(total), ..
            }) if cut_at_limit(n, *total) => short(format!("{n} of {total}")),
            Some(_) => Self::Rows(held),
        }
    }
}

/// Each section's tab size from its stored size, under `scope`: the PRs
/// it holds (NEX-321). A section the session has not sized
/// is not known.
fn counts(
    sections: &[Section],
    sizes: &[gic_core::cache::SectionSize],
    scope: Option<&gic_core::scope::Scope>,
) -> Vec<Size> {
    sections
        .iter()
        .map(|s| {
            let Some(size) = sizes.iter().find(|z| z.key == s.key) else {
                return Size::Unknown;
            };
            let rows = size.rows_of.iter().filter(|r| r.held(scope));
            let held = rows.map(|r| r.n).sum();
            Size::of(size.sync.as_ref(), size.rows(), held, scope.is_some())
        })
        .collect()
}

/// The list stopped at its limit and the host has more. A host total above
/// a shorter complete list is not "more rows": GitHub's count can include
/// results it does not return, so then the list shows only its own count.
fn cut_at_limit(n: usize, total: u64) -> bool {
    n >= LIST_LIMIT && total > n as u64
}

/// "n of total" only when the host's total is known and larger; a host
/// total can lag the list, so otherwise just "n+" (more may exist).
fn incomplete_count(n: usize, total: Option<u64>) -> String {
    match total {
        Some(total) if total > n as u64 => format!("{n} of {total}"),
        _ => format!("{n}+"),
    }
}

/// Column widths for a terminal width. Columns drop as it narrows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Columns {
    /// The conflict glyph after CI and review (NEX-160). Narrower lists
    /// tag a conflict in the title instead.
    conflict: bool,
    /// The star's cells before the title (NEX-438): only once what is
    /// followed is known, so no blank says "not followed".
    star: bool,
    repo: usize,
    number: usize,
    title: usize,
    author: usize,
    labels: usize,
    /// Lines added and removed (NEX-160).
    size: usize,
    /// Files changed (NEX-160).
    files: usize,
    /// Where it changes most (NEX-173).
    area: usize,
    comments: usize,
    created: usize,
    updated: usize,
}

/// The most cells of the repo, the author, the labels and the area
/// (`src/api/ +2`: the area, and how many more) before the title has
/// cells to spare.
const REPO_CAP: usize = 28;
const AUTHOR_CAP: usize = 16;
const LABELS_CAP: usize = 23;
const AREA_CAP: usize = 18;
/// From this width the list shows the area with the most changed files
/// (NEX-173).
const AREA_FROM: usize = 220;

/// The widest values of the columns, measured when the rows or the scope
/// change (#643): never in a frame, and not at a key of the `/` filter,
/// so no column moves while the user types or scrolls.
#[derive(Debug, Clone, Default)]
struct Widest {
    repos: Repos,
    number: usize,
    author: usize,
    labels: usize,
    sizes: Sizes,
    files: usize,
    area: usize,
    comments: usize,
}

impl Widest {
    fn of<'a>(rows: impl Iterator<Item = &'a PrSummary> + Clone, me: Option<&str>) -> Self {
        let mut w = Self {
            repos: Repos::of(rows.clone().map(|p| p.pr_ref.full_name.as_str())),
            ..Self::default()
        };
        for p in rows {
            w.number = w.number.max(columns::number(p.id.number));
            let author = columns::author_width(p.author_login.as_deref(), p.author_kind, me);
            w.author = w.author.max(author);
            let labels: usize = p.labels.iter().map(|l| columns::cells(&l.name) + 1).sum();
            w.labels = w.labels.max(labels.saturating_sub(1));
            w.comments = w.comments.max(columns::number(p.comments_count) - 1);
            let details = p.details.as_ref();
            if let Some(s) = details.and_then(|d| d.size) {
                w.sizes.add(s);
                w.files = w.files.max(columns::number(s.changed_files) - 1);
            }
            if let Some(a) = details.and_then(|d| d.areas.as_ref())
                && let Some((first, _)) = a.areas.first()
            {
                let more = match a.areas.len() - 1 {
                    0 => 0,
                    n => 2 + columns::number(n as u64) - 1,
                };
                w.area = w.area.max(columns::cells(&first.label()) + more);
            }
        }
        w
    }
}

impl Columns {
    /// Lead space and the glyphs, each with a space after it. The review
    /// column has two cells: its glyph and the bot mark (NEX-248).
    fn lead_of(conflict: bool) -> usize {
        if conflict { 8 } else { 6 }
    }

    #[cfg(test)]
    fn lead(&self) -> usize {
        Self::lead_of(self.conflict)
    }

    /// Every cell but the title's.
    #[cfg(test)]
    fn fixed(&self) -> usize {
        self.lead()
            + [
                self.repo,
                self.number,
                self.author,
                self.labels,
                self.size,
                self.files,
                self.area,
                self.comments,
                self.created,
                self.updated,
            ]
            .iter()
            .filter(|w| **w > 0)
            .map(|w| w + 1)
            .sum::<usize>()
    }
}

/// The columns for a list of `total` cells, at their widest values
/// (`columns::fit`). `one_repo`: every row held is in one repo, so a
/// narrow list leaves the repo out (NEX-160); the header names it.
/// `terminal`: the width without the preview, which narrows the list
/// (NEX-283).
#[cfg(test)]
fn columns(total: u16, terminal: u16, one_repo: bool, w: &Widest) -> Columns {
    columns_with(total, terminal, one_repo, w, false)
}

/// `columns`, with the star's and path's cells (`follow::MARK_W`) in the lead when
/// `star`: a column that only adds gives way first (#643).
fn columns_with(total: u16, terminal: u16, one_repo: bool, w: &Widest, star: bool) -> Columns {
    let total = usize::from(total);
    let wide = total >= 140;
    let full = total >= 200;
    let col = |widest, head, cap| Col::new(widest, head, cap).gap(1);
    let Grid { title, cols } = columns::fit(
        total,
        usize::from(terminal),
        // A space after the title too.
        Columns::lead_of(wide) + 1 + if star { super::follow::MARK_W } else { 0 },
        [
            col(w.area, 4, AREA_CAP).good().when(total >= AREA_FROM),
            col(w.files.max(1), 5, 5).good().when(full),
            // A cell for the arrow of a count that moved (NEX-268): it
            // moves no column.
            col(w.comments.max(1) + 1, 3, 6).good().when(wide),
            Col::fixed(4).gap(1).good().when(wide),
            col(w.labels, 6, LABELS_CAP).good().when(wide),
            w.sizes.col().gap(1).good().when(wide),
            col(w.author, 6, AUTHOR_CAP).shrinks(10).least(),
            w.repos
                .col("REPO", REPO_CAP, 14)
                .gap(1)
                .least()
                .when(wide || !one_repo),
            col(w.number, 1, 8),
            Col::fixed(4).gap(1),
        ],
    );
    // The gap is drawn by itself.
    let [
        area,
        files,
        comments,
        created,
        labels,
        size,
        author,
        repo,
        number,
        updated,
    ] = cols.map(|c| c.saturating_sub(1));
    Columns {
        conflict: wide,
        star,
        repo,
        number,
        title,
        author,
        labels,
        size,
        files,
        area,
        comments,
        created,
        updated,
    }
}

impl Component for PrListView {
    fn has_authors(&self) -> bool {
        true
    }

    /// `@repo` from the palette (NEX-257): the filter becomes `query`,
    /// shown as its chips; Esc clears it as any filter.
    /// The merge key's note: the selected PR's Merge verdict, as its
    /// preview shows it (NEX-257).
    fn note(&self, index: usize) -> Option<super::ActionNote> {
        let pr = self.selected().filter(|_| index == MERGE)?;
        super::merge_note(pr, self.preview.detail_of(&pr.id))
    }

    fn filter_to(&mut self, query: &str) -> Action {
        let filter = self.filter.get_or_insert_with(FilterLine::new);
        filter.set_text(query);
        filter.stop_editing();
        self.filter_step(filter_line::Step::Changed)
    }

    fn outside_scope(&self, scope: &gic_core::scope::Scope) -> bool {
        self.filter
            .as_ref()
            .is_some_and(|f| scope.asked_outside(f.applied()))
    }

    fn scope_tally(&self) -> Option<gic_core::scope::Tally> {
        self.view.as_ref()?;
        let filter = self.filter.as_ref().map(FilterLine::applied);
        let now = self.now_ms.get();
        let mut tally = gic_core::scope::Tally::new(
            filter
                .into_iter()
                .flat_map(|f| f.full_repos().map(str::to_owned)),
        );
        for p in self.prs() {
            if filter.is_some_and(|f| !f.matches(p, now)) || (self.hide_drafts && p.is_draft) {
                continue;
            }
            tally.add(&p.pr_ref.full_name, Who::of_pr(p));
        }
        Some(tally)
    }

    fn name(&self) -> &'static str {
        "PR list"
    }

    fn take_message(&mut self) -> Option<Message> {
        self.note
            .take()
            .or_else(|| self.left.take().map(|(_, m)| m))
    }

    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        self.fresh_line(ctx)
    }

    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        self.filter
            .as_ref()
            .filter(|q| q.editing())
            .map(FilterLine::typing_hints)
    }

    fn typing(&self) -> bool {
        self.popup.is_some() || self.filter.as_ref().is_some_and(FilterLine::editing)
    }

    /// The selected row and the 5 past it in the way the cursor last
    /// moved, nearest first, then the top 5 of the list, as shown
    /// (founder, NEX-94). Below unless the last move was up: reading up a
    /// list reads ahead too (report 52).
    fn wants_prefetch(&mut self) -> Option<Command> {
        use gic_core::cache::PrefetchWant;
        let ahead = self.prefetch.rows(self.cursor.selected(), self.shown.len());
        let want: Vec<PrefetchWant> = ahead
            .into_iter()
            .chain(0..PREFETCH_TOP)
            .filter_map(|pos| self.shown_pr(pos).map(|p| PrefetchWant::Id(p.id.clone())))
            .collect();
        self.prefetch.ask(want)
    }

    /// The next step of a tint that runs, or of the preview's wait label
    /// (NEX-255).
    fn next_frame_ms(&self, now_ms: i64, t: &crate::theme::Theme) -> Option<i64> {
        let wait = self
            .selected()
            .filter(|_| self.preview_on())
            .and_then(|pr| {
                self.preview
                    .next_frame_ms(&super::preview::Key::Id(pr.id.clone()), now_ms)
            });
        let update = gic_core::changes::Change::Update;
        let moved = (self.moved.values())
            .filter(|m| m.tinted)
            .filter_map(|m| crate::fx::tint(update, m.since.get()?, now_ms, None, t).next_ms);
        self.tints
            .iter()
            .filter_map(|(_, (change, since))| {
                crate::fx::tint(*change, since.get()?, now_ms, None, t).next_ms
            })
            .chain(moved)
            .chain(wait)
            .min()
    }

    /// The selected PR from the cache, when the preview shows and it is
    /// not read yet for this row (NEX-254).
    fn wants_preview(&mut self) -> Option<Command> {
        if !self.preview_on() {
            return None;
        }
        let (id, stamp) = self
            .selected()
            .map(|pr| (pr.id.clone(), pr.fetched_at_ms))?;
        self.preview.wants(Some(super::preview::Key::Id(id)), stamp)
    }

    fn share_preview(&mut self, pane: &super::preview::Shared) {
        self.pane = pane.clone();
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new(self.sections[self.active].title.clone()))
    }

    fn lists_pr(&self, id: &PrId) -> bool {
        self.prs().iter().any(|p| p.id == *id)
    }

    /// NEX-253: how many PRs show of how many, the order, and the filter,
    /// from what the list holds. Before the first read the count is not
    /// known (NEX-291).
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let mut facts = Vec::new();
        let total = self.in_scope;
        let shown = self.shown.len();
        // Rows the scope hides are counted too (NEX-321).
        let outside = match self.outside {
            0 => String::new(),
            n => format!(", {n} outside"),
        };
        let showing = Fact::new(
            "showing",
            match &self.view {
                None => super::status::NOT_KNOWN.to_owned(),
                Some(_) if shown == total => format!("{total} PRs{outside}"),
                Some(_) => format!("{shown} of {total} PRs{outside}"),
            },
        );
        // What the scope hides has its own line.
        facts.push(showing.rest_on_screen());
        facts.push(Fact::new(
            "sort",
            self.order.by.first(self.order.reverse).to_owned(),
        ));
        let filter = self
            .filter
            .as_ref()
            .map(|f| f.text().trim().to_owned())
            .filter(|t| !t.is_empty());
        facts.push(Fact::new(
            "filter",
            filter.unwrap_or_else(|| "none".to_owned()),
        ));
        facts
    }

    /// The root list is never pushed; the app asks this when the session
    /// did not take the section's read (NEX-145).
    fn reopen(&self) -> Option<Command> {
        Some(Command::Show(self.active))
    }

    /// Each read of a PR sends the section again: the list is fresh.
    fn on_back(&self) -> Option<Command> {
        None
    }

    fn place_note(&self, now_ms: i64, scope: &gic_core::scope::Active) -> Option<String> {
        if self.scope != *scope || self.tab_scope() != scope.scope() {
            return None;
        }
        let at = super::status::whole(self.sync())?;
        let Size::Rows(n) = self.size(self.active) else {
            return None;
        };
        let title = clean(&self.sections[self.active].title);
        Some(format!("{n} in {title}, {}", ago(now_ms, at)))
    }

    fn chosen_pr(&self) -> Option<&PrSummary> {
        self.selected()
    }

    fn subject(&self) -> Subject<'_> {
        self.selected()
            .map_or_else(Subject::default, Subject::of_pr)
    }

    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        VERBS
    }

    fn keymap(&self) -> &'static [Entry] {
        crate::keys::for_tabs(&BY_TABS, self.sections.len())
    }

    fn available(&self, index: usize) -> bool {
        match index {
            CLEAR => self.filter.is_some(),
            SECTION => self.sections.len() > 1,
            // While the filter has the keys, Ctrl-D deletes a character.
            DRAFTS => !self.typing(),
            // Facets come from rows on screen.
            FACETS => !self.shown.is_empty(),
            // No row (first run, empty, or filtered out): nothing to open
            // or move to (NEX-280).
            OPEN | MOVE | ENDS | PAGE | BROWSE | MERGE => self.selected().is_some(),
            // Only where the preview fits: a key works where it is
            // offered (NEX-44).
            PREVIEW => self.preview_room(),
            SCROLL_PREVIEW => self.preview_on() && self.selected().is_some(),
            _ => true,
        }
    }

    fn show_section(&mut self, index: usize) -> Action {
        self.switch(index)
    }

    /// On top again, or a read was lost (NEX-145): the preview reads
    /// again, as the cache may have changed (NEX-254).
    fn came_back(&mut self) {
        self.preview.came_back();
        self.prefetch.came_back();
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.popup.is_some() {
            return self.popup_key(key);
        }
        if self.filter.as_ref().is_some_and(FilterLine::editing) {
            return self.filter_key(key);
        }
        keys::dispatch(self, key)
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        self.arrow_seen();
        match index {
            OPEN => {
                return self
                    .selected()
                    .map_or(Action::Consumed, |p| Action::Open(Box::new(p.clone())));
            }
            MOVE => match key.code {
                KeyCode::Char('k') | KeyCode::Up => self.cursor.up(),
                _ => self.cursor.down(),
            },
            ENDS => match key.code {
                KeyCode::Char('G') | KeyCode::End => self.cursor.last(),
                _ => self.cursor.first(),
            },
            PAGE => {
                let page = self.viewport.get().height.saturating_sub(1).max(1);
                let at = self.cursor.selected().unwrap_or(0);
                self.cursor.select(match key.code {
                    KeyCode::PageUp => at.saturating_sub(page),
                    _ => at + page,
                });
            }
            SYNC => return Action::Send(Command::Refresh),
            CI => {
                return self
                    .selected()
                    .map_or(Action::Consumed, |p| Action::Ci(Box::new(p.clone())));
            }
            DIFF => {
                return self
                    .selected()
                    .map_or(Action::Consumed, |p| Action::Diff(Box::new(p.clone())));
            }
            XRAY => {
                return self
                    .selected()
                    .map_or(Action::Consumed, |p| Goal::Xray.open(Box::new(p.clone())));
            }
            OVERLAP => {
                return Action::Top(Box::new(crate::components::overlap::OverlapView::new(None)));
            }
            MERGE => {
                return self.selected().map_or(Action::Consumed, |p| {
                    Action::Write(Box::new(p.clone()), gic_core::review::WriteKind::Merge)
                });
            }
            DRAFTS => {
                let keep = self.selected().map(|p| p.id.clone());
                self.hide_drafts = !self.hide_drafts;
                self.refilter(keep, false);
                self.note = Some(Message::info(if self.hide_drafts {
                    "drafts hidden · ctrl-d shows them"
                } else {
                    "drafts shown · ctrl-d hides them"
                }));
                return Action::Send(Command::HideDrafts(self.hide_drafts));
            }
            BROWSE => {
                return self.selected().map_or(Action::Consumed, |p| {
                    Action::Send(Command::Browse(Page::Pr {
                        repo: p.pr_ref.full_name.clone(),
                        number: p.pr_ref.number,
                        files: false,
                    }))
                });
            }
            PREVIEW => {
                let (note, cmd) = super::preview::toggle(&self.pane, 'p');
                self.note = Some(note);
                return Action::Send(cmd);
            }
            SCROLL_PREVIEW => self.preview.scroll(key.code == KeyCode::Char('J')),
            FILTER => self.filter.get_or_insert_with(FilterLine::new).edit(),
            FACETS => self.open_facets(),
            SORT => self.open_sort(),
            CLEAR => self.clear_filter(),
            SECTION => {
                let n = self.sections.len();
                let next = match key.code {
                    KeyCode::Tab => (self.active + 1) % n,
                    KeyCode::BackTab => (self.active + n - 1) % n,
                    KeyCode::Char(d @ '1'..='9') => usize::from(d as u8 - b'1'),
                    _ => return Action::None,
                };
                return match self.switch(next) {
                    Action::None => Action::Consumed,
                    other => other,
                };
            }
            _ => return Action::None,
        }
        self.seen();
        Action::Consumed
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        match &mut self.popup {
            Some(Popup::Facets) => {
                self.facets.paste(text);
                return Action::Consumed;
            }
            Some(Popup::Sort(_)) => return Action::Consumed,
            None => {}
        }
        let Some(f) = self.filter.as_mut().filter(|f| f.editing()) else {
            return Action::None;
        };
        let step = f.paste(text);
        self.filter_step(step)
    }

    fn update(&mut self, event: &AppEvent) {
        if let Update::Values(values) = event {
            self.values = values.clone();
        }
        match event {
            // Only the section on screen: a late view of another section
            // must never show under this title.
            Update::Section(view) if view.key == self.sections[self.active].key => {
                self.set_view(view.clone());
                if self.facets.is_open() {
                    self.facets.refresh(
                        self.facets(),
                        self.filter.as_ref().map_or("", FilterLine::text),
                    );
                }
            }
            Update::Section(_) => {}
            Update::SectionSizes(sizes) => {
                self.sizes = sizes.clone();
                self.counts = counts(&self.sections, &self.sizes, self.tab_scope());
            }
            // A new connect: the last failure no longer holds the header,
            // as at a sync's start (NEX-182).
            Update::Reading(r) => {
                self.connecting = r.connecting;
                if r.connecting {
                    self.unread = None;
                }
            }
            Update::Syncing(on) => {
                self.syncing = *on;
                if *on {
                    self.unread = None;
                }
            }
            // The app says the other causes, over every view.
            Update::Blocked { .. } => {
                self.unread = form::Blocked::of(event).filter(form::Blocked::is_read);
            }
            Update::Account { label, .. } => self.set_account(label),
            Update::PreviewRefresh { .. }
            | Update::Preview { .. }
            | Update::PreviewFailed { .. } => self.preview.update(event),
            // The account's choices (NEX-159): drafts and each section's
            // order, before its first section.
            Update::Prefs(prefs) => {
                let keep = self.selected().map(|p| p.id.clone());
                self.hide_drafts = prefs.hide_drafts;
                self.pane.set_hidden(prefs.hide_preview);
                self.order = prefs.sort(&self.sections[self.active].key);
                self.prefs = prefs.clone();
                self.refilter(keep, false);
            }
            Update::Scope(scope) => {
                let keep = self.selected().map(|p| p.id.clone());
                self.scope = scope.clone();
                self.measured = None;
                self.refilter(keep, true);
            }
            // Other views' events: a new session event needs no edit here.
            _ => {}
        }
    }

    fn render_over(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        if let Some(f) = &self.filter {
            let above = Rect {
                height: area.height.saturating_sub(1),
                ..area
            };
            f.render_popup(frame, above, ctx.theme, &self.values);
        }
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        self.now_ms.set(ctx.now_ms);
        let screen = frame.area();
        self.size.set((screen.width, screen.height));
        // The banner and the row under the list take a line only when
        // they have something to say (NEX-254).
        let banner = self.banner(ctx, area);
        let filter = self.filter.as_ref().filter(|f| f.shown());
        let status_line = self.status_line(ctx);
        let has_status = super::text::line_width(&status_line) > 0
            || (filter.is_none() && ctx.account.is_some());
        // A narrow header leaves the account out; it goes at the right end
        // of the last row, if that leaves room (NEX-55).
        let account = |frame: &mut Frame, row: Rect, used: usize| {
            let Some(account) = ctx.account else { return };
            let label = format!("{} ", clean(account));
            let w = width(&label);
            if used + 2 + w <= usize::from(row.width) {
                let at = Rect {
                    x: row.x + row.width - w as u16,
                    width: w as u16,
                    ..row
                };
                frame.render_widget(
                    crate::components::text::Row(Line::styled(label, t.muted)),
                    at,
                );
            }
        };
        let [title, banner_area, body, status, filter_row] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(u16::try_from(banner.len()).unwrap_or(u16::MAX)),
            Constraint::Fill(1),
            Constraint::Length(u16::from(has_status)),
            Constraint::Length(u16::from(filter.is_some())),
        ])
        .areas(area);
        frame.render_widget(
            crate::components::text::Row(self.title_line(ctx, title.width)),
            title,
        );
        for (line, row) in banner.into_iter().zip(banner_area.rows()) {
            frame.render_widget(crate::components::text::Row(line), row);
        }
        // `/` at the bottom, as in every view (doc 73, rule 9): what it
        // hides is always counted.
        if let Some(f) = filter {
            let passing = (self.shown.len(), self.in_scope);
            let used = f.render_row(frame, filter_row, t, &self.values, passing);
            account(frame, filter_row, used);
        }
        if has_status {
            let used = super::text::line_width(&status_line);
            frame.render_widget(crate::components::text::Row(status_line), status);
            if filter.is_none() {
                account(frame, status, used);
            }
        }

        if self.view.is_some() && !self.prs().is_empty() && self.shown.is_empty() {
            let query = self
                .filter
                .as_ref()
                .map(FilterLine::text)
                .filter(|q| !q.trim().is_empty());
            // NEX-321: name the scope, and count what it hides.
            let within = self
                .scope_label()
                .map(|l| format!(" in scope {l}"))
                .unwrap_or_default();
            let mut lines = vec![match query {
                Some(q) => {
                    form::no_match_here("PR", q, &within, &[("f", "picks values that match")], t)
                }
                None if within.is_empty() => form::says("No PR to show", &[], t),
                None => form::says(&format!("No PR{within}"), &[], t),
            }];
            if let Some(line) = self.outside_line(usize::MAX, ctx) {
                let mut spans = vec![Span::raw("  ")];
                spans.extend(line.spans);
                lines.push(Line::from(spans));
            }
            // NEX-159: say what the switch hides, and how to show it.
            if self.drafts_hidden > 0 {
                let hidden = format!("{} hidden", count(self.drafts_hidden, "draft"));
                lines.push(form::says(&hidden, &[("ctrl-d", "shows drafts")], t));
            }
            form::draw(frame, body, lines);
            self.draw_popup(frame, area, ctx);
            return;
        }

        if self.prs().is_empty() {
            form::draw(frame, body, self.empty_text(ctx));
            self.draw_popup(frame, area, ctx);
            return;
        }

        let terminal = body.width;
        // NEX-254: the preview beside the list, or below it (#642).
        let (body, pane) = match self.selected() {
            Some(pr) if self.preview_on() => {
                let (list, pane) = super::preview::place(frame, body, t);
                (list, Some((pane, pr)))
            }
            _ => (body, None),
        };
        if let Some((pane, pr)) = pane {
            self.preview.render(frame, pane, pr, ctx);
        }
        let outside = self.outside_line(usize::from(body.width), ctx);
        let [head, rows, below] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(crate::components::text::Row(line), below);
        }
        let view = self
            .viewport
            .get()
            .resize(usize::from(rows.height), self.shown.len())
            .follow(self.cursor.selected());
        self.viewport.set(view);
        // NEX-160: the repo, when every row the list holds is in it: `/`
        // moves no column (#643).
        let one_repo = self.widest.repos.only().map(clean);
        let star = ctx.follows.is_some();
        let c = columns_with(body.width, terminal, one_repo.is_some(), &self.widest, star);
        let ell = t.icons.ellipsis;
        let mut header = String::from(if c.conflict { " C R  M " } else { " C R  " });
        if c.repo > 0 {
            header.push_str(&fit("REPO", c.repo, ell));
            header.push(' ');
        }
        header.push_str(&right("#", c.number, ell));
        header.push(' ');
        if c.star {
            let w = super::follow::MARK_W;
            header.push_str(&cell(super::follow::MARK_HEAD, w, ell));
        }
        let title = match one_repo.filter(|_| c.repo == 0) {
            Some(repo) => format!("TITLE in {repo}"),
            None => "TITLE".into(),
        };
        header.push_str(&fit(&title, c.title, ell));
        header.push(' ');
        for (w, name) in [(c.labels, "LABELS"), (c.author, "AUTHOR"), (c.area, "AREA")] {
            if w > 0 {
                header.push_str(&fit(name, w, ell));
                header.push(' ');
            }
        }
        for (w, name) in [
            (c.size, "SIZE"),
            (c.files, "FILES"),
            (c.comments, "CMT"),
            (c.created, "AGE"),
            (c.updated, "UPD"),
        ] {
            if w > 0 {
                header.push_str(&right(name, w, ell));
                header.push(' ');
            }
        }
        frame.render_widget(
            crate::components::text::Row(Line::styled(header, t.faint)),
            head,
        );
        let marks = self
            .filter
            .as_ref()
            .map(|f| f.applied().highlights())
            .unwrap_or_default();
        let synced = self.sync().and_then(|s| s.last_synced_at_ms);
        let lines: Vec<Line> = view
            .range()
            .filter_map(|pos| self.shown_pr(pos).map(|pr| (pos, pr)))
            .map(|(pos, pr)| {
                let me = self.account.as_deref().and_then(|a| a.split('@').next());
                let selected = Some(pos) == self.cursor.selected();
                // Without its column the arrow was not on screen.
                let arrow = if c.comments > 0 {
                    self.arrow(pr, selected, ctx)
                } else {
                    None
                };
                let mut line = row(pr, &c, &self.widest, ctx, &marks, me, synced, arrow);
                let line = if selected {
                    ctx.select_row(rows, pos - view.range().start);
                    // The cursor in the first cell (NEX-254).
                    if let Some(first) = line.spans.first_mut() {
                        *first = Span::styled(t.icons.cursor, t.accent);
                    }
                    line.style(t.selected)
                } else if self.marks.contains(&pr.id) {
                    // Changed by a sync, not seen yet (NEX-255).
                    if let Some(first) = line.spans.first_mut() {
                        *first = Span::styled(t.icons.mark, t.new);
                    }
                    line
                } else {
                    line
                };
                self.tinted(line, pr, selected, ctx)
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), rows);
        // Each row's number links to its PR (NEX-84).
        let shown = view
            .range()
            .filter_map(|pos| self.shown_pr(pos))
            .zip(rows.y..rows.bottom());
        for (pr, y) in shown {
            ctx.link(
                Rect {
                    y,
                    height: 1,
                    ..rows
                },
                format!("#{}", pr.pr_ref.number),
                Page::Pr {
                    repo: pr.pr_ref.full_name.clone(),
                    number: pr.pr_ref.number,
                    files: false,
                },
            );
        }
        self.draw_popup(frame, area, ctx);
    }
}

/// `text` as spans, with the filter's matches marked and `base` for the
/// text around them (NEX-254: muted metadata keeps its tone). Matching is
/// done on the text as shown, so the marks are where the eye sees them.
fn marked_as(
    text: String,
    needles: &[(&str, bool)],
    mark: Style,
    base: Style,
) -> Vec<Span<'static>> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for (needle, case_sensitive) in needles {
        if needle.is_empty() || (!case_sensitive && !needle.is_ascii()) {
            continue; // non-ASCII case folding can change lengths: no mark
        }
        let (hay, n) = (text.as_bytes(), needle.as_bytes());
        let mut i = 0;
        while i + n.len() <= hay.len() {
            let hit = if *case_sensitive {
                &hay[i..i + n.len()] == n
            } else {
                hay[i..i + n.len()].eq_ignore_ascii_case(n)
            };
            if hit && text.is_char_boundary(i) && text.is_char_boundary(i + n.len()) {
                ranges.push((i, i + n.len()));
                i += n.len();
            } else {
                i += 1;
            }
        }
    }
    if ranges.is_empty() {
        return vec![Span::styled(text, base)];
    }
    ranges.sort_unstable();
    let mut spans = Vec::new();
    let mut at = 0;
    for (start, end) in ranges {
        let start = start.max(at);
        if start >= end {
            continue;
        }
        if start > at {
            spans.push(Span::styled(text[at..start].to_owned(), base));
        }
        spans.push(Span::styled(text[start..end].to_owned(), base.patch(mark)));
        at = end;
    }
    if at < text.len() {
        spans.push(Span::styled(text[at..].to_owned(), base));
    }
    spans
}

/// `spans` with the chars in each of `ranges` (start, end, by char)
/// patched with its style: the title's tags in their own tone.
fn restyle(spans: Vec<Span<'static>>, ranges: &[(usize, usize, Style)]) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    let mut at = 0;
    for span in spans {
        let chars: Vec<char> = span.content.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let pos = at + i;
            let range = ranges.iter().find(|(a, b, _)| *a <= pos && pos < *b);
            let end = match range {
                Some((_, b, _)) => b - at,
                None => ranges
                    .iter()
                    .map(|(a, _, _)| *a)
                    .filter(|a| *a > pos)
                    .min()
                    .map_or(chars.len(), |a| a - at),
            }
            .min(chars.len());
            let style = range.map_or(span.style, |(_, _, style)| span.style.patch(*style));
            out.push(Span::styled(
                chars[i..end].iter().collect::<String>(),
                style,
            ));
            i = end;
        }
        at += chars.len();
    }
    out
}

/// One list row. `me` is the viewer's login: their own PRs never ask for
/// a re-review.
/// Whether the section's last successful sync (`synced`) did not see this
/// row: it stays (an incomplete sync removes nothing) but may be closed or
/// changed (NEX-91).
fn unseen(pr: &PrSummary, synced: Option<i64>) -> bool {
    matches!((pr.seen_ms, synced), (Some(seen), Some(synced)) if seen < synced)
}

/// After a comment count that moved (NEX-268).
#[derive(Clone, Copy)]
struct Arrow {
    glyph: &'static str,
    tint: Option<ratatui::style::Color>,
}

#[allow(clippy::too_many_arguments)]
fn row(
    pr: &PrSummary,
    c: &Columns,
    w: &Widest,
    ctx: &Ctx<'_>,
    marks: &[(&str, bool)],
    me: Option<&str>,
    synced: Option<i64>,
    arrow: Option<Arrow>,
) -> Line<'static> {
    let t = ctx.theme;
    let ell = t.icons.ellipsis;
    // No checks on an old head may be expired history: unknown (NEX-75).
    let (ci, ci_style) = t.ci(pr.details.as_ref().and_then(|d| match d.ci(ctx.now_ms) {
        gic_core::ci::CiNow::Known(state) => Some(state),
        gic_core::ci::CiNow::Unknown(_) => None,
    }));
    let (rv, rv_style) = t.review(
        pr.details
            .as_ref()
            .map_or(gic_core::review::ReviewNow::Unknown, |d| d.review_now()),
    );
    // NEX-248: GitHub's approved stays; a mark says no person approved.
    let (by, by_style) = if pr
        .details
        .as_ref()
        .is_some_and(|d| d.approved_by_bots_alone())
    {
        (t.icons.by_bots, t.notable)
    } else {
        (" ", Style::new())
    };
    let mut spans = vec![
        Span::raw(" "),
        Span::styled(ci, ci_style),
        Span::raw(" "),
        Span::styled(rv, rv_style),
        Span::styled(by, by_style),
        Span::raw(" "),
    ];
    // NEX-160: GitHub's `mergeable` for the head. Only a conflict gets a
    // mark, and only on an open PR; "no conflicts" gets none.
    let mergeable = pr
        .details
        .as_ref()
        .and_then(|d| d.mergeable)
        .map(|(m, _)| m);
    let open = pr.state == PrState::Open;
    let conflicts = open && mergeable == Some(Mergeable::Conflicting);
    if c.conflict {
        let (glyph, style) = match mergeable {
            _ if !open => (" ", Style::new()),
            Some(Mergeable::Mergeable) => (" ", Style::new()),
            Some(Mergeable::Conflicting) => (t.icons.conflict, t.alert),
            // GitHub is still checking, or not read for this head.
            Some(Mergeable::Unknown) | None => (t.icons.unknown, t.muted),
        };
        spans.push(Span::styled(glyph, style));
        spans.push(Span::raw(" "));
    }
    let mark = t.matched;
    if c.repo > 0 {
        let name = w.repos.cell(&pr.pr_ref.full_name, c.repo, ell);
        spans.extend(marked_as(name, marks, mark, t.muted));
        spans.push(Span::raw(" "));
    }
    spans.extend(marked_as(
        right(&format!("#{}", pr.id.number), c.number, ell),
        marks,
        mark,
        t.muted,
    ));
    spans.push(Span::raw(" "));
    // Not seen by the last sync: say how long ago a sync saw it (NEX-91).
    let stale = unseen(pr, synced);
    // The title's tags, each in its tone (NEX-254); brackets mark them
    // without colour (ADR 0005).
    let mut tags: Vec<(String, Style)> = Vec::new();
    if let Some(seen) = pr.seen_ms.filter(|_| stale) {
        tags.push((format!("not seen {}", age(ctx.now_ms, seen)), t.warn));
    }
    // What the host says about the PR's state, even in an `is:open` section:
    // the search index can lag behind during GitHub incidents.
    match (pr.state, pr.is_draft) {
        (PrState::Merged, _) => tags.push(("merged".into(), t.faint)),
        (PrState::Closed, _) => tags.push(("closed".into(), t.faint)),
        (PrState::Open, true) => tags.push(("draft".into(), t.faint)),
        (PrState::Open, false) => {}
    }
    if conflicts && !c.conflict {
        tags.push(("conflict".into(), t.alert));
    }
    // NEX-39: its layer in a native stack.
    if let Some(Some(place)) = pr.details.as_ref().and_then(|d| d.stack.as_ref()) {
        tags.push((format!("stack {}/{}", place.position, place.size), t.muted));
    }
    // NEX-38: new commits or a force push since your latest review.
    let mine = me.is_some() && pr.author_login.as_deref() == me;
    if !mine
        && pr
            .details
            .as_ref()
            .is_some_and(|d| d.changed_since_my_review())
    {
        tags.push(("re-review".into(), t.new));
    }
    // NEX-315: GitHub says the user has not read its latest activity, as
    // `:next` marks it (`PrSummary::new_activity`); not known says nothing.
    if pr.new_activity() {
        tags.push(("new activity".into(), t.new));
    }
    // Tags lose their brackets only where their tone shows: with the
    // terminal's tones, and not on a row dimmed as a whole below.
    let bare = t.toned() && !stale;
    let mut title = String::new();
    let mut ranges = Vec::new();
    for (tag, style) in &tags {
        let text = if bare {
            format!("{tag} ")
        } else {
            format!("[{tag}] ")
        };
        let start = title.chars().count();
        title.push_str(&text);
        // Beside a title as muted as the tag, only the weight tells them
        // apart where the tag has brackets (NEX-456).
        let quiet = stale || (pr.is_draft && *style == t.muted);
        let look = if quiet && !bare {
            t.muted_tag()
        } else {
            t.tag(*style)
        };
        ranges.push((start, start + text.chars().count() - 1, look));
    }
    title.push_str(&pr.title);
    // NEX-438: followed, as the set says; muted or not followed, its blank.
    if c.star {
        let followed = ctx.follows.and_then(|f| f.pr(&pr.id));
        spans.extend(super::follow::mark(followed, ctx.now_ms, t));
    }
    // A draft's title is quieter than a ready PR's.
    let base = if pr.is_draft { t.muted } else { t.body };
    spans.extend(restyle(
        marked_as(fit(&title, c.title, ell), marks, mark, base),
        &ranges,
    ));
    spans.push(Span::raw(" "));
    if c.labels > 0 {
        let labels: Vec<&str> = pr.labels.iter().map(|l| l.name.as_str()).collect();
        spans.extend(marked_as(
            fit(&labels.join(","), c.labels, ell),
            marks,
            mark,
            t.muted,
        ));
        spans.push(Span::raw(" "));
    }
    if c.author > 0 {
        let cell =
            super::text::author_cell(pr.author_login.as_deref(), pr.author_kind, me, c.author, t);
        for s in cell {
            spans.extend(marked_as(s.content.into_owned(), marks, mark, s.style));
        }
        spans.push(Span::raw(" "));
    }
    if c.area > 0 {
        // NEX-173: the area with the most files, and how many more; dim
        // when the list is cut, `?` when not read for the head.
        match pr.details.as_ref().and_then(|d| d.areas.as_ref()) {
            Some(a) if !a.areas.is_empty() => {
                let mut text = a.areas[0].0.label();
                if a.areas.len() > 1 {
                    text.push_str(&format!(" +{}", a.areas.len() - 1));
                }
                let style = if a.complete() { Style::new() } else { t.warn };
                let text = fit(&fit_middle(&text, c.area, ell), c.area, ell);
                spans.push(Span::styled(text, style));
            }
            Some(_) => spans.push(Span::styled(fit("-", c.area, ell), t.muted)),
            None => spans.push(Span::styled(fit("?", c.area, ell), t.muted)),
        }
        spans.push(Span::raw(" "));
    }
    if c.size > 0 {
        let size = pr.details.as_ref().and_then(|d| d.size);
        spans.extend(w.sizes.spans(size, false, t));
        spans.push(Span::raw(" "));
    }
    if c.files > 0 {
        let files = pr.details.as_ref().and_then(|d| d.size);
        match files {
            None => spans.push(Span::styled(right("?", c.files, ell), t.muted)),
            Some(s) => spans.push(Span::styled(
                right(&s.changed_files.to_string(), c.files, ell),
                t.muted,
            )),
        }
        spans.push(Span::raw(" "));
    }
    let mut text = String::new();
    if c.comments > 0 {
        let count = pr.comments_count.to_string();
        // The last cell is the arrow's; a count that needs it keeps it.
        let cell = match (width(&count) < c.comments, arrow) {
            (true, Some(a)) => format!("{}{}", right(&count, c.comments - 1, ell), a.glyph),
            (true, None) => format!("{} ", right(&count, c.comments - 1, ell)),
            (false, _) => right(&count, c.comments, ell),
        };
        let mut style = t.muted;
        if let Some(a) = arrow {
            style = t.accent;
            if let Some(tint) = a.tint {
                style = style.bg(tint);
            }
        }
        spans.push(Span::styled(cell, style));
        text.push(' ');
    }
    if c.created > 0 {
        text.push_str(&right(&age(ctx.now_ms, pr.created_at_ms), c.created, ell));
        text.push(' ');
    }
    text.push_str(&right(&age(ctx.now_ms, pr.updated_at_ms), c.updated, ell));
    spans.push(Span::styled(text, t.muted));
    if stale {
        // Dim as a whole: its marks may be old too. A tag stays a tag.
        for s in &mut spans {
            if s.style != t.muted_tag() {
                s.style = t.muted;
            }
        }
    }
    Line::from(spans).style(Style::new())
}

#[cfg(test)]
mod tests {
    use super::super::landed::TITLE_CAP;
    use super::*;
    use crate::format::compact;

    /// Values as long as a list holds, from two orgs.
    fn long() -> Widest {
        let mut sizes = Sizes::default();
        sizes.add(gic_core::cache::Size {
            additions: 1_234,
            deletions: 5_678,
            changed_files: 300,
        });
        Widest {
            repos: Repos::of(["ochre_labs/infra-terraform-modules", "cli/cli"]),
            number: 6,
            author: 30,
            labels: 60,
            sizes,
            files: 3,
            area: 30,
            comments: 3,
        }
    }

    #[test]
    fn columns_fit_every_width_without_panic() {
        for w in 0..=260u16 {
            for one_repo in [false, true] {
                for widest in [long(), Widest::default()] {
                    let c = columns(w, w, one_repo, &widest);
                    let used = c.fixed() + c.title + 1;
                    if w >= 40 {
                        assert!(used <= usize::from(w), "width {w}: {c:?}");
                    }
                    // The number and the age never drop.
                    if w >= 44 {
                        assert!(c.title >= columns::TITLE_MIN, "width {w}: {c:?}");
                    }
                }
            }
        }
        let c80 = columns(80, 80, false, &long());
        assert_eq!(
            (c80.repo, c80.author, c80.title, c80.labels, c80.size),
            // Two orgs: the names stay whole.
            (26, 10, 23, 0, 0)
        );
        assert!(!c80.conflict);
    }

    /// A column takes its longest value, up to its cap, and the title the
    /// rest (#643).
    #[test]
    fn short_values_leave_the_title_their_cells() {
        let short = Widest {
            repos: Repos::of(["org/app", "org/web-app"]),
            number: 5,
            author: 8,
            ..Widest::default()
        };
        let c = columns(120, 120, false, &short);
        assert_eq!((c.repo, c.number, c.author), (7, 5, 8));
        assert_eq!(c.title, 120 - 6 - 8 - 6 - 9 - 5 - 1);
        // No label and no size: their columns hold a head at most.
        let c = columns(149, 149, false, &short);
        assert_eq!((c.labels, c.size), (0, 4));
    }

    /// NEX-160: from 140 columns the size and the conflict mark; from 200
    /// the title stops at `TITLE_CAP`; a narrow list of one repo leaves
    /// the repo out. An extra column drops before the title gets short.
    #[test]
    fn wide_lists_give_room_to_size_and_conflicts() {
        let c140 = columns(140, 140, false, &long());
        assert!(c140.conflict);
        assert_eq!((c140.size, c140.files), (11, 0));
        assert!(c140.title >= columns::TITLE_GOOD, "{c140:?}");
        let c = columns(260, 260, false, &long());
        assert_eq!((c.title, c.files), (TITLE_CAP, 5));
        let narrow = columns(80, 80, true, &long());
        assert_eq!(narrow.repo, 0);
        assert!(
            columns(200, 200, true, &long()).repo > 0,
            "wide lists keep the repo"
        );
    }

    /// NEX-283: the preview narrows the list, but the threshold follows
    /// the terminal. A column the list hides stays hidden, so every row
    /// fits at every width beside the preview and without it.
    #[test]
    fn the_preview_keeps_the_cells_of_a_wide_terminal() {
        for terminal in 160..=400u16 {
            for one_repo in [false, true] {
                for list in [terminal, terminal - terminal * 2 / 5] {
                    let c = columns(list, terminal, one_repo, &long());
                    let used = c.fixed() + c.title + 1;
                    assert!(used <= usize::from(list), "{list} of {terminal}: {c:?}");
                    assert!(c.title <= TITLE_CAP, "{list} of {terminal}: {c:?}");
                }
            }
        }
    }

    #[test]
    fn counts_fit_four_cells_and_never_round_up() {
        for (n, text) in [
            (0, "0"),
            (999, "999"),
            (1_000, "1.0k"),
            (1_299, "1.2k"),
            (9_999, "9.9k"),
            (10_000, "10k"),
            (999_999, "999k"),
            (1_000_000, "1.0M"),
            (123_456_789, "123M"),
            (u64::MAX, "18E"),
        ] {
            assert_eq!(compact(n), text, "{n}");
        }
    }
}
