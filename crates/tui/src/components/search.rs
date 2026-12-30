//! `:search <q>` (NEX-32, founder's choice): the cached PRs whose title or
//! body holds every term, best first. The query sits in an input at the
//! top; typing refines it and the results follow. Each query goes to the
//! session with a number, and only the answer to the newest one shows.
//! Only the cache: each row says when gic last read that PR.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crossterm::event::{KeyCode, KeyEvent};
use gic_core::scope::People;
use gic_core::search::{CommitHit, Field, Found, Hit, Snippet};
use gic_core::session::{Command, Update};
use gic_core::web::Page;
use jiff::tz::TimeZone;
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use super::columns::{self, Col, Grid, Repos};
use super::input::{LineInput, Outcome};
use super::rows::{Gone, Kind, Rows};
use super::status::{NOT_KNOWN, filter_fact};
use super::text::{cell, clean, prefix, width};
use super::{Component, Ctx, Fact};
use crate::action::{Action, Goal};
use crate::event::AppEvent;
use crate::format::{AGO_W, ago};
use crate::keys::{Entry, Group, HELP_ONLY, Key};
use crate::subject::{PrAt, Subject};

pub const NAME: &str = "Search";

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
        keys: &[Key::char('/')],
        hint: "/",
        label: "change the search",
        priority: 2,
        group: Group::View,
        short: "search",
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
        keys: &[Key::char('o')],
        hint: "o",
        label: "open in browser",
        priority: 3,
        group: Group::Act,
        short: "browser",
    },
    // NEX-231: while the input has the keys, the header says how to
    // leave it. The input takes Esc itself; then Esc goes back.
    Entry {
        keys: &[Key::plain(KeyCode::Esc)],
        hint: "esc",
        label: "leave the input",
        priority: 0,
        group: Group::Navigate,
        short: "leave",
    },
    crate::keys::COPY,
    // NEX-289: a PR hit's diff and checks, as in the list.
    crate::keys::DIFF,
    crate::keys::CHECKS,
    // The preview, as the list's (founder, 2026-11-05).
    crate::keys::PREVIEW,
    crate::keys::SCROLL_PREVIEW,
    crate::keys::ROW_XRAY,
];

const MOVE: usize = 0;
const OPEN: usize = 1;
const EDIT: usize = 2;
const ENDS: usize = 3;
const PAGE: usize = 4;
const BROWSE: usize = 5;
const LEAVE: usize = 6;
const DIFF: usize = 8;
const CHECKS: usize = 9;
const PREVIEW: usize = 10;
const SCROLL_PREVIEW: usize = 11;
const XRAY: usize = 12;

/// `d`, `C` and `T` on a row with a PR (`Component::row_verbs`).
const VERBS: &[(usize, Goal)] = &[
    (DIFF, Goal::Diff),
    (CHECKS, Goal::Checks),
    (XRAY, Goal::Xray),
];

/// Lines each hit takes: the PR, then where the terms show.
const HIT_LINES: usize = 2;

/// The cursor's cell and a space before the first column (NEX-288).
const LEAD: usize = 2;

/// The widest value of each column, measured from the hits when an
/// answer arrives (NEX-288): never in `render`. Ages count as `AGO_W`.
#[derive(Debug, Clone, Default)]
struct Widths {
    repos: Repos,
    refs: usize,
    /// The widest ref with its name whole and its org cut.
    named: usize,
    state: usize,
    when: usize,
}

impl Widths {
    fn of(f: &Found) -> Self {
        let names = f.hits.iter().map(|h| h.pr.pr_ref.full_name.as_str());
        let repos = Repos::of(names.chain(f.commits.iter().map(|c| c.repo.as_str())));
        let numbers = f.hits.iter().map(|h| &h.pr.pr_ref);
        let refs = numbers.map(|p| (p.full_name.as_str(), columns::number(p.number)));
        let commits = f.commits.iter();
        let refs = refs.chain(commits.map(|c| (c.repo.as_str(), width(&commit_end(c)))));
        let (refs, named) = refs.fold((0, 0), |(refs, all), (repo, end)| {
            let whole = columns::cells(repos.shown(repo));
            let named = repos.named_of(repo);
            (refs.max(whole + end), all.max(named + end))
        });
        let states = f.hits.iter().map(|h| SearchView::pr_state(h).len());
        let states = states.chain(f.commits.iter().map(|c| SearchView::commit_pr(c).len()));
        let when = [
            (!f.hits.is_empty(), "read "),
            (!f.commits.is_empty(), "landed "),
        ]
        .into_iter()
        .filter_map(|(any, word)| any.then_some(word.len() + AGO_W))
        .max();
        Self {
            repos,
            refs,
            named,
            state: states.max().unwrap_or(0),
            when: when.unwrap_or(0),
        }
    }
}

/// A hit's ref in at most `w` cells, as the answer's rows name their
/// repos.
fn pr_text(h: &Hit, repos: &Repos, w: usize, ell: &str) -> String {
    let pr = &h.pr.pr_ref;
    repos.numbered(&pr.full_name, pr.number, w, ell)
}

/// A landed commit's: `api-gateway c0ffeec`.
fn commit_text(c: &CommitHit, repos: &Repos, w: usize, ell: &str) -> String {
    repos.with(&c.repo, &commit_end(c), w, ell)
}

fn commit_end(c: &CommitHit) -> String {
    format!(" {}", c.oid.chars().take(7).collect::<String>())
}

/// Cells of each column of a hit's first line (`columns::fit`). REF gives
/// the cells of its org and no others.
#[derive(Debug, Clone, Copy)]
struct Columns {
    /// The star's cells after the ref (NEX-438), once what is followed
    /// is known.
    star: bool,
    refs: usize,
    title: usize,
    state: usize,
    when: usize,
}

impl Columns {
    fn new(cols: usize, w: &Widths, star: bool) -> Self {
        let Grid {
            title,
            cols: [state, when, refs],
        } = columns::fit(
            cols,
            cols,
            LEAD + if star { super::follow::MARK_W } else { 0 },
            [
                Col::new(w.state, "STATE".len(), 10).least(),
                // The last one ends the row.
                Col::new(w.when, "WHEN".len(), 16).gap(1).least(),
                Col::new(w.refs, "REF".len(), w.refs).shrinks(w.named),
            ],
        );
        Self {
            star,
            refs,
            title,
            state,
            when,
        }
    }

    /// A ref's cells, without the gap after it.
    fn ref_cells(&self) -> usize {
        self.refs.saturating_sub(columns::GAP)
    }

    /// The column heads, faint, as landed's.
    fn heads(&self, t: &crate::theme::Theme) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let mut text = " ".repeat(LEAD);
        for (w, name) in [
            (self.refs, "REF"),
            // Over the mark's cells, if any.
            (
                if self.star { super::follow::MARK_W } else { 0 },
                super::follow::MARK_HEAD,
            ),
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

    /// A hit's first line. The ref is whole and one piece, for its link.
    fn line(
        &self,
        values: [&str; 4],
        star: Vec<Span<'static>>,
        t: &crate::theme::Theme,
    ) -> Line<'static> {
        let ell = t.icons.ellipsis;
        let [refs, title, state, when] = values;
        let mut spans = vec![Span::raw(" ".repeat(LEAD))];
        // Whole, padded to the column: `cell` would cut it.
        let refs = clean(refs);
        let pad = " ".repeat(self.refs.saturating_sub(width(&refs)));
        spans.push(Span::styled(format!("{refs}{pad}"), t.body));
        if self.star {
            spans.extend(star);
        }
        if self.title > 0 {
            spans.push(Span::raw(cell(title, self.title, ell)));
        }
        for (w, text) in [(self.state, state), (self.when, when)] {
            if w > 0 {
                spans.push(Span::styled(cell(text, w, ell), t.muted));
            }
        }
        Line::from(spans)
    }
}

pub struct SearchView {
    input: LineInput,
    /// The input has the keys.
    editing: bool,
    /// The number of the last query sent; answers to older ones are late.
    sent: Cell<u64>,
    /// The App's query counter: numbers are unique across search views.
    queries: Arc<AtomicU64>,
    /// The query the results are for.
    shown: String,
    /// It has terms, not only qualifiers (`author:me`).
    terms: bool,
    found: Option<Arc<Found>>,
    error: Option<String>,
    /// The error is the query's: it does not parse.
    usage: bool,
    /// The chosen hit and the scroll (NEX-441).
    list: Rows<Chosen>,
    /// The time of the last frame: a landed view opens far enough back.
    now_ms: Cell<i64>,
    tz: TimeZone,
    /// The columns' widest values, from the last answer (NEX-288).
    widths: Widths,
    /// The chosen hit's preview beside the hits, from 120x30 (founder,
    /// 2026-11-05).
    pane: super::preview::Pane,
    /// The rows prefetch reads (NEX-94, #460).
    prefetch: super::prefetch::Prefetch,
    /// The scope in use (NEX-325): the session searches under it; the
    /// view says what it hides.
    scope: gic_core::scope::Active,
    /// The full repos the shown query asks for: one outside the scope is
    /// an explicit ask, and the session searches it whatever the scope.
    asked: Vec<String>,
}

/// One row of the list: PRs first, then landed commits.
enum Item<'a> {
    Pr(&'a Hit),
    Commit(&'a CommitHit),
}

/// What the cursor is on, kept across a new answer.
enum Chosen {
    Pr(gic_proto::PrId),
    Commit(String, String),
}

/// Every hit is an item.
fn hit(_: usize) -> Kind {
    Kind::Item
}

impl SearchView {
    /// The view for `query`, with the input focused. Pushed, it asks for
    /// the query through `reopen`.
    /// `queries`: the App's query counter, shared by every search view.
    pub fn new(query: &str, tz: TimeZone, queries: Arc<AtomicU64>) -> Self {
        Self {
            input: LineInput::with_value(query),
            editing: true,
            sent: Cell::new(0),
            queries,
            shown: String::new(),
            terms: false,
            found: None,
            error: None,
            usage: false,
            list: Rows::default(),
            now_ms: Cell::new(0),
            tz,
            widths: Widths::default(),
            pane: super::preview::Pane::default(),
            prefetch: Default::default(),
            scope: gic_core::scope::Active::Off,
            asked: Vec::new(),
        }
    }

    /// The same, with the hits in hand (go to, NEX-441): the keys move
    /// among them, and `/` changes the search.
    pub fn reading(mut self) -> Self {
        self.editing = false;
        self
    }

    /// What the preview shows under the hit's top block: a PR hit's PR,
    /// from the hit; a landed commit's PR by number, else the commit, as
    /// landed shows a landing.
    fn below<'a>(item: &Item<'a>) -> super::preview::Below<'a> {
        use super::preview::{Below, Key};
        match item {
            Item::Pr(h) => Below::Row(&h.pr),
            Item::Commit(c) => Below::Key(Some(match c.pr {
                gic_core::landed::PrLink::Pr(number) => Key::Number(gic_core::session::PrNumber {
                    repo: c.repo.clone(),
                    number,
                }),
                gic_core::landed::PrLink::None | gic_core::landed::PrLink::Unknown => Key::Commit {
                    repo: c.repo.clone(),
                    oid: c.oid.clone(),
                },
            })),
        }
    }

    /// The preview's top block (founder, 2026-11-05): the match, with
    /// the terms marked as the hit's line marks them, at `cols`.
    fn preview_top(
        &self,
        item: &Item<'_>,
        ctx: &Ctx<'_>,
        widths: super::preview::Cols,
    ) -> super::preview::Top {
        use super::preview::{fact, padded};
        let cols = widths.fact;
        let t = ctx.theme;
        match item {
            Item::Pr(h) => {
                let mut lines = super::preview::ref_line(&h.pr, ctx, widths.whole);
                lines.push(Line::raw(""));
                let label = match h.field {
                    // No term was asked for (`author:me`, #664): no place.
                    None if !self.terms => {
                        return super::preview::Top {
                            title: None,
                            lines,
                            size: None,
                            size_later: false,
                        };
                    }
                    Some(Field::Title) => "in the title",
                    Some(Field::Body) => "in the description",
                    Some(Field::Comment) => "in a comment",
                    Some(Field::Commit) => "in a commit",
                    // No index holds every term: the title stands in.
                    None => "each term in another place",
                };
                let short = h
                    .oid
                    .as_deref()
                    .map(|o| o.chars().take(7).collect::<String>());
                let who = Self::said_by(h.by.as_deref(), ctx);
                let by = who.as_deref().or(short.as_deref());
                lines.extend(fact(
                    "Match",
                    Self::snippet_spans(label, by, &h.snippet, t),
                    cols,
                    t,
                ));
                super::preview::Top {
                    title: None,
                    lines,
                    size: None,
                    size_later: false,
                }
            }
            Item::Commit(c) => {
                let mut head = vec![Self::commit_ref(c)];
                // Its PR's author when read, as landed names it (NEX-376).
                head.push(match &c.pr_author {
                    Some((who, kind)) => super::text::author(who.as_deref(), *kind, ctx.me),
                    None => super::text::author(
                        c.author.as_deref(),
                        gic_proto::AuthorKind::Unknown,
                        ctx.me,
                    ),
                });
                head.push(format!("landed {}", ago(ctx.now_ms, c.landed_at_ms)));
                head.push(Self::commit_pr(c));
                let mut lines = padded(&Line::styled(head.join(" · "), t.muted), widths.whole);
                lines.push(Line::raw(""));
                if !c.snippet.parts.is_empty() {
                    lines.extend(fact(
                        "Match",
                        Self::snippet_spans("in the commit's first line", None, &c.snippet, t),
                        cols,
                        t,
                    ));
                }
                super::preview::Top {
                    title: Some(c.headline.clone()),
                    lines,
                    size: None,
                    size_later: false,
                }
            }
        }
    }

    /// Where the match is (`label`, muted), who wrote it, then the whole
    /// snippet with the terms marked: the pane wraps it, never cuts it.
    fn snippet_spans(
        label: &str,
        by: Option<&str>,
        s: &Snippet,
        t: &crate::theme::Theme,
    ) -> Vec<Span<'static>> {
        let mut spans = vec![Span::styled(label.to_owned(), t.muted)];
        if s.parts.is_empty() {
            return spans;
        }
        spans.push(Span::styled(" · ", t.muted));
        if let Some(by) = by {
            spans.push(Span::styled(format!("{}: ", clean(by)), t.muted));
        }
        if s.cut_start {
            spans.push(Span::raw(t.icons.ellipsis));
        }
        spans.extend(s.parts.iter().map(|p| {
            let style = if p.hit { t.matched } else { Style::new() };
            Span::styled(clean(&p.text), style)
        }));
        if s.cut_end {
            spans.push(Span::raw(t.icons.ellipsis));
        }
        spans
    }

    /// The search for the text in the input, with the next number.
    fn ask(&self) -> Option<Command> {
        let query = self.input.value().trim().to_owned();
        if query.is_empty() {
            return None;
        }
        // One counter for every search view of the App: a view never takes
        // the late answer to a query of a view it replaced (NEX-149).
        self.sent
            .set(self.queries.fetch_add(1, Ordering::Relaxed) + 1);
        Some(Command::Search {
            seq: self.sent.get(),
            query,
        })
    }

    fn len(&self) -> usize {
        self.found
            .as_deref()
            .map_or(0, |f| f.hits.len() + f.commits.len())
    }

    fn item(&self, i: usize) -> Option<Item<'_>> {
        let f = self.found.as_deref()?;
        match f.hits.get(i) {
            Some(h) => Some(Item::Pr(h)),
            None => f.commits.get(i - f.hits.len()).map(Item::Commit),
        }
    }

    fn chosen(&self) -> Option<Item<'_>> {
        self.item(self.list.at())
    }

    fn key_of(item: &Item<'_>) -> Chosen {
        match item {
            Item::Pr(h) => Chosen::Pr(h.pr.id.clone()),
            Item::Commit(c) => Chosen::Commit(c.repo.clone(), c.oid.clone()),
        }
    }

    /// The item is `key`.
    fn is(item: &Item<'_>, key: &Chosen) -> bool {
        match (item, key) {
            (Item::Pr(h), Chosen::Pr(id)) => h.pr.id == *id,
            (Item::Commit(c), Chosen::Commit(repo, oid)) => c.oid == *oid && c.repo == *repo,
            _ => false,
        }
    }

    /// The cursor on hit `at`.
    fn go(&mut self, at: Option<usize>) {
        let key = at.and_then(|i| self.item(i)).map(|i| Self::key_of(&i));
        self.list.put(at, key);
    }

    /// `j`, `k`, the ends and the pages.
    fn move_by(&mut self, code: KeyCode) {
        let at = self.list.moved(code, self.len(), hit);
        self.go(at);
    }

    /// A PR opens; a landed commit opens the landed view at it, where
    /// Enter opens its PR.
    fn open(&self) -> Action {
        match self.chosen() {
            Some(Item::Pr(h)) => Action::Open(Box::new(h.pr.clone())),
            Some(Item::Commit(c)) => Action::Push(Box::new(super::landed::LandedView::at(
                &c.repo,
                &c.oid,
                c.landed_at_ms,
                self.now_ms.get(),
                self.tz.clone(),
            ))),
            None => Action::Consumed,
        }
    }

    /// The input changed: an empty query shows nothing; otherwise ask.
    fn changed(&mut self) -> Action {
        match self.ask() {
            Some(cmd) => Action::Send(cmd),
            None => {
                self.found = None;
                self.shown.clear();
                self.error = None;
                self.go(None);
                Action::Consumed
            }
        }
    }

    fn input_key(&mut self, key: KeyEvent) -> Action {
        match self.input.handle_key(key) {
            Outcome::Changed => return self.changed(),
            // A hit opens and the input lets go of the keys: back here, `j`
            // moves through the results, not into the query (NEX-257).
            Outcome::Submit => {
                let action = self.open();
                if !matches!(action, Action::Consumed) {
                    self.editing = false;
                }
                return action;
            }
            Outcome::Cancel => self.editing = false,
            Outcome::Other => match key.code {
                KeyCode::Down | KeyCode::Up => self.move_by(key.code),
                _ => {}
            },
            Outcome::Moved => {}
        }
        Action::Consumed
    }

    /// `42 PRs` and how many the list shows, or why there are none.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        let t = ctx.theme;
        if let Some(e) = &self.error {
            return super::form::failed(e, t);
        }
        let waiting = self.sent.get() > 0 && self.shown != self.input.value().trim();
        let Some(found) = &self.found else {
            // Nothing can answer (#774). The input has the letters.
            if waiting && let Some(b) = ctx.blocked {
                let mut keys = b.keys().to_vec();
                if self.editing && !keys.is_empty() {
                    keys.insert(0, ("esc", "leaves the input"));
                }
                return super::form::says("Not read yet", &keys, t);
            }
            return Line::styled(
                if waiting {
                    super::status::reading("the matches", t.icons.ellipsis)
                } else {
                    " Type to search cached PRs, their comments and landed commits.".into()
                },
                t.muted,
            );
        };
        let counted = |n: usize, shown: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n if shown < n => Some(format!("{n} {many}, the best {shown} shown")),
            n => Some(format!("{n} {many}")),
        };
        let parts: Vec<String> = [
            counted(found.total, found.hits.len(), "PR", "PRs"),
            counted(
                found.commits_total,
                found.commits.len(),
                "landed commit",
                "landed commits",
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        // None: the form under it says so.
        let mut spans = vec![Span::raw(format!(" {}", parts.join(" · ")))];
        if !parts.is_empty() {
            spans.push(Span::styled(" · from the cache".to_owned(), t.muted));
        }
        if waiting {
            spans.push(Span::styled(
                format!(" · searching{}", t.icons.ellipsis),
                t.muted,
            ));
        }
        // The landings it could not read, or not again.
        let age = found.age;
        let repos = |n: usize| super::status::count(n as u64, "repo", "repos");
        if age.unread > 0 {
            spans.push(Span::styled(
                format!(" · landings of {} not read", repos(age.unread)),
                t.warn,
            ));
        }
        if age.failing > 0 {
            spans.push(Span::styled(
                format!(" · {} failed to sync", repos(age.failing)),
                t.warn,
            ));
        }
        if let Some(first) = spans.first_mut()
            && parts.is_empty()
        {
            first.content = "".into();
            if let Some(next) = spans.get_mut(1) {
                next.content = next.content.replacen(" · ", " ", 1).into();
            }
        }
        Line::from(spans)
    }

    /// No match: why, and what helps (NEX-259): the cache holds only what
    /// gic has read. Matches that are all outside the scope are never "no
    /// match" (NEX-325); the line under it counts them.
    fn none(&self, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        // The answer to the text in the input only.
        let found = self
            .found
            .as_deref()
            .filter(|f| f.total + f.commits_total == 0)
            .filter(|_| self.shown == self.input.value().trim())?;
        let text = match self.hidden(found) {
            Some((_, label)) => format!("No cached PR or landed commit in scope {label} matches"),
            None => "No cached PR or landed commit matches · fewer words find more".to_owned(),
        };
        Some(super::form::says(&text, &[], ctx.theme))
    }

    /// What the scope hides of the matches (NEX-325): `2 PRs, 1 landed
    /// commit`, and the scope's label. `None` without a scope, or when it
    /// hides none.
    fn hidden(&self, found: &Found) -> Option<(String, String)> {
        let s = self.scope.scope()?;
        let plural = |n: usize, one: &str, many: &str| match n {
            0 => None,
            1 => Some(format!("1 {one}")),
            n => Some(format!("{n} {many}")),
        };
        let what: Vec<String> = [
            plural(found.outside, "PR", "PRs"),
            plural(found.commits_outside, "landed commit", "landed commits"),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!what.is_empty()).then(|| (what.join(", "), clean(s.label())))
    }

    /// `1 PR, 2 landed commits outside scope work · S changes the scope`:
    /// under the hits while the scope hides matches (NEX-325), as the
    /// list's, so a hidden match is never silent.
    fn outside_line(&self, cols: usize, ctx: &Ctx<'_>) -> Option<Line<'static>> {
        let hidden = self
            .hidden(self.found.as_deref()?)
            .map(|(what, label)| format!("{what} outside scope {label}"));
        let asked = || self.asked.iter().map(String::as_str);
        let scope = self.scope.scope().filter(|s| !s.asks_outside(asked()));
        // A landed commit has no stored labels (NEX-320, part 4): said
        // while some match. `LANDED` lacks only labels; a term no row here
        // has a field for is said once, of the view.
        let commits = (self.found.as_deref()).is_some_and(|f| f.commits_total > 0);
        let places = [
            (People::SEARCH, super::HERE),
            (People::LANDED, ("to commits", "on commits")),
        ];
        let places = &places[..1 + usize::from(commits)];
        super::scope_line_of(" ", hidden, scope, places, cols, ctx.theme)
    }

    fn pr_state(hit: &Hit) -> &'static str {
        let pr = &hit.pr;
        if pr.is_draft && pr.state == gic_proto::PrState::Open {
            "draft"
        } else {
            pr.state.as_str()
        }
    }

    fn pr_line(hit: &Hit, c: &Columns, repos: &Repos, ctx: &Ctx<'_>) -> Line<'static> {
        let pr = &hit.pr;
        // The age of the text that matched (#693), not of the row.
        let age = format!("read {}", ago(ctx.now_ms, hit.read_at_ms));
        let pr_ref = pr_text(hit, repos, c.ref_cells(), ctx.theme.icons.ellipsis);
        // NEX-438: followed, as the set says; else its blank.
        let star = match ctx.follows.filter(|_| c.star) {
            Some(f) => super::follow::mark(f.pr(&pr.id), ctx.now_ms, ctx.theme),
            None => Vec::new(),
        };
        c.line(
            [&pr_ref, &pr.title, Self::pr_state(hit), &age],
            star,
            ctx.theme,
        )
    }

    /// `org/repo c0ffeec`.
    fn commit_ref(c: &CommitHit) -> String {
        format!(
            "{} {}",
            clean(&c.repo),
            c.oid.chars().take(7).collect::<String>()
        )
    }

    /// The commit's PR, or that it had none.
    fn commit_pr(c: &CommitHit) -> String {
        match c.pr {
            gic_core::landed::PrLink::Pr(n) => format!("#{n}"),
            gic_core::landed::PrLink::None => "no PR".to_owned(),
            gic_core::landed::PrLink::Unknown => "? PR".to_owned(),
        }
    }

    fn commit_line(c: &CommitHit, cols: &Columns, repos: &Repos, ctx: &Ctx<'_>) -> Line<'static> {
        let age = format!("landed {}", ago(ctx.now_ms, c.landed_at_ms));
        let text = commit_text(c, repos, cols.ref_cells(), ctx.theme.icons.ellipsis);
        let number = match c.pr {
            gic_core::landed::PrLink::Pr(n) => Some(n),
            gic_core::landed::PrLink::None | gic_core::landed::PrLink::Unknown => None,
        };
        let star = match ctx.follows {
            Some(f) => super::follow::mark_of_ref(f, &c.repo, number, ctx.now_ms, ctx.theme),
            None => Vec::new(),
        };
        cols.line(
            [&text, &c.headline, &Self::commit_pr(c), &age],
            star,
            ctx.theme,
        )
    }

    /// Where the terms show in a PR, marked; empty when no term shows as
    /// typed.
    fn hit_snippet(hit: &Hit, cols: usize, ctx: &Ctx<'_>) -> Line<'static> {
        let label = match hit.field {
            Some(Field::Title) => "title",
            Some(Field::Body) => "body",
            Some(Field::Comment) => "comment",
            Some(Field::Commit) => "commit",
            None => return Line::default(),
        };
        // A comment names its author; a commit its short oid.
        let short = hit
            .oid
            .as_deref()
            .map(|o| o.chars().take(7).collect::<String>());
        let who = Self::said_by(hit.by.as_deref(), ctx);
        let by = who.as_deref().or(short.as_deref());
        Self::snippet_line(label, by, &hit.snippet, cols, ctx)
    }

    /// Who wrote the comment: the search keeps the login alone.
    fn said_by(login: Option<&str>, ctx: &Ctx<'_>) -> Option<String> {
        login.map(|l| super::text::author(Some(l), gic_proto::AuthorKind::Unknown, ctx.me))
    }

    /// `label`, the author when there is one, then the snippet, marked and
    /// cut to the width.
    fn snippet_line(
        label: &str,
        by: Option<&str>,
        s: &Snippet,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Line<'static> {
        let t = ctx.theme;
        // Nothing to show: no label either (#664).
        if s.parts.is_empty() {
            return Line::default();
        }
        let mut runs: Vec<(String, bool)> = Vec::new();
        if s.cut_start {
            runs.push((t.icons.ellipsis.to_owned(), false));
        }
        runs.extend(s.parts.iter().map(|p| (clean(&p.text), p.hit)));
        if s.cut_end {
            runs.push((t.icons.ellipsis.to_owned(), false));
        }
        let lead = format!("     {label:<7}  ");
        let by = by.map(|b| format!("{}: ", clean(b))).unwrap_or_default();
        let mut room = cols.saturating_sub(width(&lead) + width(&by));
        // Too long for the row: keep room for an ellipsis at the end.
        let cut = runs.iter().map(|(text, _)| width(text)).sum::<usize>() > room;
        if cut {
            room = room.saturating_sub(width(t.icons.ellipsis));
        }
        let mut spans = vec![Span::styled(lead, t.muted), Span::styled(by, t.muted)];
        for (text, hit) in runs {
            let (kept, cells) = prefix(&text, room);
            let kept = kept.to_owned();
            room = room.saturating_sub(cells);
            let whole = kept.len() == text.len();
            let style = if hit { t.matched } else { Style::new() };
            spans.push(Span::styled(kept, style));
            if !whole {
                break;
            }
        }
        if cut {
            spans.push(Span::raw(t.icons.ellipsis));
        }
        Line::from(spans)
    }

    fn lines(
        &self,
        item: &Item<'_>,
        c: &Columns,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> [Line<'static>; 2] {
        match item {
            Item::Pr(h) => [
                Self::pr_line(h, c, &self.widths.repos, ctx),
                Self::hit_snippet(h, cols, ctx),
            ],
            Item::Commit(commit) => [
                Self::commit_line(commit, c, &self.widths.repos, ctx),
                Self::snippet_line("commit", None, &commit.snippet, cols, ctx),
            ],
        }
    }
}

impl Component for SearchView {
    fn name(&self) -> &'static str {
        NAME
    }

    fn crumb(&self) -> Option<super::Crumb> {
        Some(super::Crumb::new("search"))
    }

    /// The oldest of what the search read (doc 73, rule 11): a PR in no
    /// section says its own read. Nothing is read with no query.
    fn status(&self, ctx: &Ctx<'_>) -> Line<'static> {
        // A query on the way to one that parses is no failed read.
        let failed = (self.error.as_ref())
            .filter(|_| !self.usage)
            .map(|_| super::status::READ_FAILED);
        let found = match (&self.found, failed) {
            (None, None) if ctx.blocked.is_none() => return Line::default(),
            (found, _) => found.as_deref(),
        };
        let age = found.map(|f| f.age).unwrap_or_default();
        let mut line = super::status::Fresh {
            at_ms: age.oldest_ms,
            reading: false,
            connecting: false,
            failed,
            // Its sections sync as `:next`'s do, or when shown.
            stale_after_ms: super::next::STALE_AFTER_MS,
            ended_ms: None,
            no_age: None,
            no_age_short: None,
        }
        .line(ctx);
        // The age is of those read once; the others hold no PR here.
        if age.synced < age.sections {
            let part = format!(" · {} of {} searches", age.synced, age.sections);
            line.push_span(Span::styled(part, ctx.theme.muted));
        }
        line
    }

    fn take_message(&mut self) -> Option<super::status::Message> {
        self.pane.take_note()
    }

    /// The preview's wait label, and the end of its dwell.
    fn next_frame_ms(&self, now_ms: i64, _t: &crate::theme::Theme) -> Option<i64> {
        let item = self.chosen();
        self.pane
            .next_frame_ms(item.as_ref().map(Self::below), now_ms)
    }

    /// The chosen hit and the hits ahead of it, PRs only (NEX-94, #460).
    /// While the input has the keys, only once the chosen hit stayed for
    /// the preview's dwell, as `wants_preview`: each key gives new hits.
    fn wants_prefetch(&mut self) -> Option<Command> {
        use gic_core::cache::PrefetchWant;
        let settled = self
            .chosen()
            .is_some_and(|i| self.pane.settled(&Self::below(&i).want()));
        if self.editing && !settled {
            return None;
        }
        let len = self
            .found
            .as_deref()
            .map_or(0, |f| f.hits.len() + f.commits.len());
        let ahead = self.prefetch.rows(Some(self.list.at()), len);
        let want: Vec<PrefetchWant> = ahead
            .into_iter()
            .filter_map(|i| match self.item(i) {
                Some(Item::Pr(h)) => Some(PrefetchWant::Id(h.pr.id.clone())),
                _ => None,
            })
            .collect();
        self.prefetch.ask(want)
    }

    /// The chosen hit's PR or commit, when the preview shows (founder,
    /// 2026-11-05). Typing reads nothing: while the input has the keys,
    /// only a hit that stayed selected for the dwell is read.
    fn wants_preview(&mut self) -> Option<Command> {
        let want = self
            .chosen()
            .map(|i| Self::below(&i).want())
            .filter(|w| !self.editing || self.pane.settled(w));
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

    /// NEX-291: the query of the results on screen, and how many cached
    /// PRs and landed commits match it. No answer yet: not known.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        let Some(found) = &self.found else {
            return vec![
                Fact::new("query", filter_fact(Some(self.input.value()))),
                Fact::new("PRs", NOT_KNOWN.to_owned()),
                Fact::new("commits", NOT_KNOWN.to_owned()),
            ];
        };
        // What the scope hides is counted too (NEX-325), as the list's.
        let with = |n: usize, out: usize| match out {
            0 => n.to_string(),
            out => format!("{n}, {out} outside"),
        };
        vec![
            Fact::new("query", filter_fact(Some(&self.shown))),
            Fact::new("PRs", with(found.total, found.outside)),
            Fact::new("commits", with(found.commits_total, found.commits_outside)),
        ]
    }

    fn view_key(&self) -> Option<String> {
        Some(format!("search {}", self.input.value().trim()))
    }

    fn chosen_pr(&self) -> Option<&gic_core::cache::PrSummary> {
        match self.chosen()? {
            Item::Pr(h) => Some(&h.pr),
            Item::Commit(_) => None,
        }
    }

    fn reopen(&self) -> Option<Command> {
        self.ask()
    }

    fn on_section_changed(&self) -> Option<Command> {
        // A sync or a stored detail can change what matches.
        self.ask()
    }

    fn on_events_changed(&self) -> Option<Command> {
        // New landed commits can match before the section sync ends.
        self.ask()
    }

    /// The session searches under the scope (NEX-325): a new one asks
    /// again.
    fn on_scope_changed(&self) -> Option<Command> {
        self.ask()
    }

    /// A `repo:owner/name` the scope does not hold asks for that repo:
    /// the session searches it whatever the scope (NEX-325).
    fn outside_scope(&self, scope: &gic_core::scope::Scope) -> bool {
        scope.asks_outside(self.asked.iter().map(String::as_str))
    }

    fn subject(&self) -> Subject<'_> {
        match self.chosen() {
            Some(Item::Pr(h)) => Subject::of_pr(&h.pr),
            Some(Item::Commit(c)) => Subject {
                // The PR its row names.
                pr: match c.pr {
                    gic_core::landed::PrLink::Pr(n) => Some(PrAt::Number(&c.repo, n)),
                    _ => None,
                },
                author: match &c.pr_author {
                    Some((login, _)) => login.as_deref(),
                    None => c.author.as_deref(),
                },
                ..Subject::default()
            },
            None => Subject::default(),
        }
    }

    fn row_verbs(&self) -> &'static [(usize, Goal)] {
        VERBS
    }

    fn keymap(&self) -> &'static [Entry] {
        KEYS
    }

    fn available(&self, index: usize) -> bool {
        match index {
            EDIT => true,
            LEAVE => self.editing,
            // Only where the preview fits (NEX-44, as the list's).
            PREVIEW => self.pane.room(),
            SCROLL_PREVIEW => self.pane.on() && self.chosen().is_some(),
            _ => self.chosen().is_some(),
        }
    }

    /// `d`, `C` and `T` keep their cells on a landed commit with no known
    /// PR while a PR is among the hits (NEX-289).
    fn reserved(&self, index: usize) -> bool {
        matches!(index, DIFF | CHECKS | XRAY)
            && self.found.as_ref().is_some_and(|f| !f.hits.is_empty())
    }

    fn typing(&self) -> bool {
        self.editing
    }

    fn handle_key(&mut self, key: KeyEvent) -> Action {
        if self.editing {
            return self.input_key(key);
        }
        crate::keys::dispatch(self, key)
    }

    fn handle_paste(&mut self, text: &str) -> Action {
        if !self.editing {
            return Action::None;
        }
        match self.input.paste(text) {
            Outcome::Changed => self.changed(),
            _ => Action::Consumed,
        }
    }

    fn run(&mut self, index: usize, key: KeyEvent) -> Action {
        match (index, key.code) {
            (MOVE | ENDS | PAGE, code) => self.move_by(code),
            (LEAVE, _) => self.editing = false,
            (OPEN, _) => return self.open(),
            (EDIT, _) => self.editing = true,
            (PREVIEW, _) => return Action::Send(self.pane.toggle('p')),
            (SCROLL_PREVIEW, code) => self.pane.scroll(code == KeyCode::Char('J')),
            (BROWSE, _) => {
                return match self.chosen() {
                    Some(Item::Pr(h)) => Action::Send(Command::Browse(Page::Pr {
                        repo: h.pr.pr_ref.full_name.clone(),
                        number: h.pr.pr_ref.number,
                        files: false,
                    })),
                    Some(Item::Commit(c)) => Action::Send(Command::Browse(Page::Commit {
                        repo: c.repo.clone(),
                        oid: c.oid.clone(),
                    })),
                    None => Action::Consumed,
                };
            }
            _ => return Action::None,
        }
        Action::Consumed
    }

    fn update(&mut self, event: &AppEvent) {
        match event {
            // Only the newest query's answer shows; an older one is late.
            Update::Searched { seq, found } if *seq == self.sent.get() => {
                self.pane.refresh();
                self.widths = Widths::of(found);
                self.found = Some(Arc::clone(found));
                // Another query is the user's: the first hit. The same one
                // again is a read: the same place.
                let query = self.input.value().trim();
                let gone = if self.shown == query {
                    Gone::Place
                } else {
                    Gone::First
                };
                self.shown = query.to_owned();
                // Core's grammar names the repos asked for; the time
                // does not change them. A query that does not parse has
                // no answer, only an error.
                let asked = gic_core::search::Query::parse(&self.shown, 0).unwrap_or_default();
                self.asked = asked.full_repos().map(str::to_owned).collect();
                self.terms = !asked.terms.is_empty();
                self.error = None;
                let at = self.list.placed(gone, self.len(), hit, |key| {
                    (0..self.len()).find(|&i| self.item(i).is_some_and(|i| Self::is(&i, key)))
                });
                self.go(at);
            }
            Update::SearchFailed { seq, code, message } if *seq == self.sent.get() => {
                self.error = Some(message.clone());
                self.usage = *code == "usage";
            }
            Update::Scope(scope) => self.scope = scope.clone(),
            _ => {}
        }
        self.pane.update(event);
    }

    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>) {
        let t = ctx.theme;
        self.now_ms.set(ctx.now_ms);
        let [query, status, _, body] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Length(1),
            Constraint::Fill(1),
        ])
        .areas(area);
        let prefix = Span::styled(" search ", t.key);
        if self.editing {
            self.input.render(frame, query, prefix, Style::new());
        } else {
            frame.render_widget(
                crate::components::text::Row(Line::from(vec![
                    prefix,
                    Span::raw(clean(self.input.value())),
                ])),
                query,
            );
        }
        frame.render_widget(crate::components::text::Row(self.status(ctx)), status);
        // The preview of the chosen hit (founder, 2026-11-05).
        let body = match self.chosen() {
            Some(item) if self.pane.on() => self.pane.render(
                frame,
                body,
                |w| self.preview_top(&item, ctx, w),
                Self::below(&item),
                ctx,
            ),
            _ => body,
        };
        let outside = self.outside_line(usize::from(body.width), ctx);
        let [body, below] = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(u16::from(outside.is_some())),
        ])
        .areas(body);
        if let Some(line) = outside {
            frame.render_widget(crate::components::text::Row(line), below);
        }
        let cols = usize::from(body.width.max(1));
        let len = self.len();
        let c = Columns::new(cols, &self.widths, ctx.follows.is_some());
        // The column heads over the hits, as landed's (NEX-288).
        let body = if len > 0 {
            let [heads, body] =
                Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(body);
            frame.render_widget(crate::components::text::Row(c.heads(t)), heads);
            body
        } else {
            body
        };
        let height = usize::from(body.height);
        let fits = (height / HIT_LINES).max(1);
        // By hits of `HIT_LINES` lines: a page is whole hits.
        let window = self.list.window(fits, len, hit, |_| 1);
        let top = window.start;
        let lines: Vec<Line> = window
            .clone()
            .filter_map(|i| self.item(i).map(|item| (i, item)))
            .flat_map(|(i, item)| {
                let [mut line, snippet] = self.lines(&item, &c, cols, ctx);
                let line = if i == self.list.at() {
                    ctx.select_row(body, (i - top) * HIT_LINES);
                    // The cursor in the first cell, as in the list (NEX-259).
                    if let Some(lead) = line.spans.first_mut() {
                        *lead = Span::styled(format!("{} ", t.icons.cursor), t.accent);
                    }
                    line.style(t.selected)
                } else {
                    line
                };
                [line, snippet]
            })
            .take(height)
            .collect();
        match self.none(ctx).filter(|_| self.error.is_none()) {
            Some(line) => super::form::draw(frame, body, vec![line]),
            None => frame.render_widget(Paragraph::new(lines), body),
        }
        // Each hit's ref links to its page (NEX-136).
        let rows = window.filter_map(|i| self.item(i));
        for (item, y) in rows.zip((body.y..body.bottom()).step_by(HIT_LINES)) {
            let (label, page) = match item {
                Item::Pr(h) => (
                    pr_text(h, &self.widths.repos, c.ref_cells(), t.icons.ellipsis),
                    Page::Pr {
                        repo: h.pr.pr_ref.full_name.clone(),
                        number: h.pr.pr_ref.number,
                        files: false,
                    },
                ),
                Item::Commit(c) => (
                    c.oid.chars().take(7).collect(),
                    Page::Commit {
                        repo: c.repo.clone(),
                        oid: c.oid.clone(),
                    },
                ),
            };
            ctx.link(
                Rect {
                    y,
                    height: 1,
                    ..body
                },
                label,
                page,
            );
        }
    }
}
