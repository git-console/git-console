//! The preview pane (NEX-254): the selected row beside the list on wide
//! terminals, as in gh-dash. The keys stay on the list. Every view with
//! a pane uses this one (founder, 2026-11-05): the PR list, landed,
//! activity, `:next`, search, overlap and the CI board; `split` places
//! it the same way in each.
//!
//! On the PR list its facts come from the list's row, so the pane and
//! the row never disagree; the description, the checks and the merge
//! state come from one cache read (`Command::Preview`), never from the
//! host. Until that read answers, the facts of the row show and the
//! description says it is being read. Unknown stays unknown, and every
//! part says how old it is.
//!
//! On landed and activity a top block from the row (the landing or the
//! event) shows at once; below it the row's PR, read from the cache by
//! repo and number (`Command::PreviewNumber`). A PR the cache does not
//! hold is read from the host once the row stayed selected for
//! `DWELL_MS` (`Command::FetchPreview`): moving through the list costs
//! no request. A row with no PR shows its commit and its stored runs.
//!
//! On `:next`, search, overlap and the CI board (founder, 2026-11-05) a
//! row that holds its PR shows the top block, then the PR as the list
//! shows it: its facts from the row, the rest from the cache by ID
//! (`render_row`). Their rows came from the cache, so the host is never
//! read for them. A search hit for a landed commit and a CI board
//! branch show their PR by number, or their commit, as landed does.
//! `Pane` holds what each of these views needs.

use ngt_core::cache::{PrDetailView as Detail, PrSummary, PrView, Size};
use ngt_core::checks::Outcome;
use ngt_core::ci::CiNow;
use ngt_core::landed::LandingRuns;
use ngt_core::merge::Verdict;
use ngt_core::review::ReviewNow;
use ngt_core::session::{Command, PrNumber, Update};
use ngt_proto::{PrId, PrState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use super::Ctx;
use super::checks;
use super::pr_detail::{by_kind, ci_word, no_decision, review_word};
use super::status::{Wait, count};
use super::text::{clean, wrap_line};
use crate::event::AppEvent;
use crate::format::{ago, duration};
use crate::theme::Theme;

/// The pane shows from this terminal size (founder, NEX-254), in every
/// view that has one.
pub const ROOM: (u16, u16) = (120, 30);
/// The list beside the pane keeps this many columns.
const LIST_KEEPS: u16 = 80;
/// The widest pane.
const WIDEST: u16 = 100;
/// A row's PR that the cache does not hold is read from the host once
/// the row stayed selected this long (founder, 2026-11-05): when its
/// wait label shows. The label's timer wakes the app for it.
pub const DWELL_MS: i64 = super::status::QUIET_MS;

/// Cells of the label before each fact (`Review  `).
const LABEL: usize = 8;
/// Failing and running checks named under the CI line; the rest are
/// counted.
const CHECKS_SHOWN: usize = 3;
/// Rows of the description the pane holds; Enter opens the rest.
const BODY_ROWS: usize = 200;

type Rows = Rc<Vec<Line<'static>>>;

/// The terminal at `size` has room for a pane.
pub fn room(size: (u16, u16)) -> bool {
    size.0 >= ROOM.0 && size.1 >= ROOM.1
}

/// The list's and the pane's places in `body`, with the rule between
/// them drawn: the list keeps `LIST_KEEPS` columns, the pane takes two
/// fifths, at most `WIDEST`. Every view with a pane splits here.
pub fn split(frame: &mut Frame, body: Rect, t: &Theme) -> (Rect, Rect) {
    let w = (body.width * 2 / 5)
        .min(body.width.saturating_sub(LIST_KEEPS + 1))
        .min(WIDEST);
    let [list, rule, pane] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(w),
    ])
    .areas(body);
    let bar = vec![Line::styled(t.icons.border.vertical_left, t.rule); usize::from(rule.height)];
    frame.render_widget(Paragraph::new(bar), rule);
    (list, pane)
}

/// What every view with a pane shares (founder, 2026-11-05): `p`'s
/// choice, one per account, saved by the session
/// (`Prefs::hide_preview`), and the terminal's size, which the app sets
/// before each frame, so a view knows from its first frame whether the
/// pane fits, and its keys do not move after it. The app hands each
/// view the same one.
#[derive(Debug, Clone, Default)]
pub struct Shared(Rc<State>);

#[derive(Debug, Default)]
struct State {
    hidden: Cell<bool>,
    size: Cell<(u16, u16)>,
}

impl Shared {
    /// `p` hid the pane.
    pub fn hidden(&self) -> bool {
        self.0.hidden.get()
    }

    pub fn set_hidden(&self, hide: bool) {
        self.0.hidden.set(hide);
    }

    /// The terminal's size at this frame.
    pub fn set_size(&self, size: (u16, u16)) {
        self.0.size.set(size);
    }

    /// The terminal has room for the pane: `p` works.
    pub fn room(&self) -> bool {
        room(self.0.size.get())
    }

    /// The pane is on screen: switched on, with room for it.
    pub fn on(&self) -> bool {
        !self.hidden() && self.room()
    }
}

/// `p` (`P` on the CI board): hide the pane, or show it again. What to
/// say, with the `key` pressed, and the choice for the session to save.
pub fn toggle(pane: &Shared, key: char) -> (super::status::Message, Command) {
    let hide = !pane.hidden();
    pane.set_hidden(hide);
    let note = super::status::Message::info(if hide {
        format!("preview hidden · {key} shows it")
    } else {
        format!("preview shown · {key} hides it")
    });
    (note, Command::HidePreview(hide))
}

/// What the pane shows below its top block, and what it reads for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    /// The PR list's row: by stable ID, from the cache only.
    Id(PrId),
    /// A landed or activity row's PR: from the cache, else from the host
    /// after `DWELL_MS`.
    Number(PrNumber),
    /// A row with no PR: the commit and its stored runs.
    Commit { repo: String, oid: String },
}

impl Key {
    fn command(&self) -> Command {
        match self {
            Self::Id(id) => Command::Preview(id.clone()),
            Self::Number(n) => Command::PreviewNumber(n.clone()),
            Self::Commit { repo, oid } => Command::PreviewCommit {
                repo: repo.clone(),
                oid: oid.clone(),
            },
        }
    }
}

/// The block above the PR: what the row itself says (a landing, an
/// event). It shows at once, and stays when a read fails.
#[derive(Debug, Clone, Default)]
pub struct Top {
    /// In bold. `None`: the PR's title once it is read, or the commit's
    /// headline; a blank row until then, so nothing moves.
    pub title: Option<String>,
    /// The muted ref line and the labelled facts, at the pane's width
    /// (`padded`, `fact`).
    pub lines: Vec<Line<'static>>,
    /// The PR's size the row holds: a `Size` fact under the lines until
    /// the PR is read, so the pane says it offline and before the dwell.
    /// The PR's own Size fact takes over once it is read.
    pub size: Option<Size>,
    /// `size` is the PR's at a later head than the row's: muted, and
    /// says `later` (founder report 2026-11-06), as the detail does.
    pub size_later: bool,
}

/// What the last read said.
enum Read {
    Stored(Box<PrView>),
    /// Not in this account's cache.
    Missing,
    /// The cache could not read it: why.
    Failed(String),
    /// The host read failed: why (founder, 2026-11-05).
    HostFailed(String),
    /// A commit's stored runs.
    Runs(Arc<LandingRuns>),
}

#[derive(Default)]
pub struct Preview {
    /// The last answer, and what it is for.
    read: Option<(Key, Read)>,
    /// What the pane last asked for, with its row's fetch time: a newer
    /// row reads again.
    sent: Option<(Key, i64)>,
    /// The host read asked for the selected row (founder, 2026-11-05).
    fetched: Option<PrNumber>,
    /// The row drawn, and the first frame that drew it: the dwell.
    chosen: RefCell<Option<(Key, i64)>>,
    /// The time of the last frame.
    now_ms: Cell<i64>,
    /// The first row on screen.
    scroll: Cell<u16>,
    /// The last scroll that still shows content, from the last draw.
    max_scroll: Cell<u16>,
    /// The description's rows for a PR and a width: wrapping a long body
    /// on every frame costs more than the frame budget (NEX-55).
    body: RefCell<Option<(PrId, usize, u32, Rows)>>,
    /// The selected row's read on its way, and its key (NEX-255): each
    /// row the cursor reaches starts its own wait, so `j` held down
    /// shows no label.
    wait: Wait,
    waiting: RefCell<Option<Key>>,
}

impl Preview {
    /// Take the session's answer to a preview read.
    pub fn update(&mut self, event: &AppEvent) {
        let (key, read) = match event {
            // A late answer for a row the user left must not take the
            // place of the selected row's (review of #424). Each view on
            // the stack gets every answer: each takes only its own.
            Update::Preview { id, pr } => {
                let key = Key::Id(id.clone());
                if !self.asked(&key) {
                    return;
                }
                (
                    key,
                    match pr {
                        Some(pr) => Read::Stored(pr.clone()),
                        None => Read::Missing,
                    },
                )
            }
            Update::PreviewFailed { id, message } => {
                let key = Key::Id(id.clone());
                if !self.asked(&key) {
                    return;
                }
                (key, Read::Failed(message.clone()))
            }
            Update::PreviewNumber { pr, view } => {
                let key = Key::Number(pr.clone());
                if !self.asked(&key) {
                    return;
                }
                (
                    key,
                    match view {
                        Some(v) => Read::Stored(v.clone()),
                        None => Read::Missing,
                    },
                )
            }
            Update::PreviewNumberFailed {
                pr,
                message,
                from_host,
            } => {
                let key = Key::Number(pr.clone());
                if !self.asked(&key) {
                    return;
                }
                (
                    key,
                    if *from_host {
                        Read::HostFailed(message.clone())
                    } else {
                        Read::Failed(message.clone())
                    },
                )
            }
            // The runs view reads them too: take only the pane's own.
            Update::LandingRuns(runs) => {
                let key = Key::Commit {
                    repo: runs.repo.clone(),
                    oid: runs.oid.clone(),
                };
                if !self.asked(&key) {
                    return;
                }
                (key, Read::Runs(runs.clone()))
            }
            Update::LandingRunsFailed { repo, oid, message } => {
                let key = Key::Commit {
                    repo: repo.clone(),
                    oid: oid.clone(),
                };
                if !self.asked(&key) {
                    return;
                }
                (key, Read::Failed(message.clone()))
            }
            _ => return,
        };
        self.read = Some((key, read));
        self.body.replace(None);
    }

    fn asked(&self, key: &Key) -> bool {
        self.sent.as_ref().is_some_and(|(k, _)| k == key)
    }

    /// The stored detail of PR `id`, when its read is the last answer
    /// (the palette's merge note, NEX-257).
    pub fn detail_of(&self, id: &PrId) -> Option<&ngt_core::cache::PrDetailView> {
        match &self.read {
            Some((Key::Id(read_id), Read::Stored(pr))) if read_id == id => pr.detail.as_ref(),
            _ => None,
        }
    }

    /// Forget every answer: another account's rows are on screen.
    pub fn clear(&mut self) {
        self.read = None;
        self.sent = None;
        self.fetched = None;
        self.body.replace(None);
        self.scroll.set(0);
    }

    /// On top again, or a read was lost (NEX-145): read again, as the
    /// cache may have changed (NEX-254); a lost host read is asked again.
    pub fn came_back(&mut self) {
        self.sent = None;
        self.fetched = None;
    }

    /// `J` and `K`: one row down or up, never past the end.
    pub fn scroll(&self, down: bool) {
        let at = self.scroll.get();
        self.scroll.set(if down {
            at.saturating_add(1).min(self.max_scroll.get())
        } else {
            at.saturating_sub(1)
        });
    }

    /// The read the pane needs now for the selected row's `key` (`None`:
    /// no row), when it changed since the last time; `stamp` is the
    /// row's fetch time, so a newer row reads again. The view calls it
    /// after each frame, so a burst of keys sends one read. Another row
    /// starts at the top. A PR the cache does not hold is read from the
    /// host once its row stayed selected for `DWELL_MS`; never from a
    /// frame.
    pub fn wants(&mut self, key: Option<Key>, stamp: i64) -> Option<Command> {
        let key = key?;
        let want = (key, stamp);
        if self.sent.as_ref() != Some(&want) {
            if self.sent.as_ref().is_none_or(|(k, _)| *k != want.0) {
                self.scroll.set(0);
                self.fetched = None;
            }
            let cmd = want.0.command();
            self.sent = Some(want);
            return Some(cmd);
        }
        let Key::Number(n) = &want.0 else {
            return None;
        };
        let due = self.dwell_ends(&want.0)?;
        (self.missing(&want.0) && self.fetched.as_ref() != Some(n) && self.now_ms.get() >= due)
            .then(|| {
                self.fetched = Some(n.clone());
                Command::FetchPreview(n.clone())
            })
    }

    /// The cache's last answer for `key` was that it holds no such PR.
    fn missing(&self, key: &Key) -> bool {
        matches!(self.stored(key), Some(Read::Missing))
    }

    /// When the dwell on `key` ends: `None` before a frame drew it.
    fn dwell_ends(&self, key: &Key) -> Option<i64> {
        match &*self.chosen.borrow() {
            Some((k, at)) if k == key => Some(at + DWELL_MS),
            _ => None,
        }
    }

    /// The row of `key` stayed selected for `DWELL_MS`, as the last
    /// frame saw it: search reads nothing while the user types until
    /// then (founder, 2026-11-05).
    pub fn settled(&self, key: &Key) -> bool {
        self.dwell_ends(key)
            .is_some_and(|end| self.now_ms.get() >= end)
    }

    /// The next frame the pane needs for the selected row's `key`: the
    /// wait label's next step, while its read is on its way. Its first
    /// step is the dwell's end.
    pub fn next_frame_ms(&self, key: &Key, now_ms: i64) -> Option<i64> {
        let waits = match self.stored(key) {
            None => true,
            Some(Read::Missing) => matches!(key, Key::Number(_)),
            Some(_) => false,
        };
        (waits && self.waiting.borrow().as_ref() == Some(key))
            .then(|| self.wait.next_frame_ms(now_ms))
            .flatten()
    }

    fn stored(&self, key: &Key) -> Option<&Read> {
        self.read.as_ref().filter(|(k, _)| k == key).map(|(_, r)| r)
    }

    /// Draw `lines` from the pane's scroll on.
    fn draw(&self, frame: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
        let height = usize::from(area.height);
        let max = lines.len().saturating_sub(height);
        let max = u16::try_from(max).unwrap_or(u16::MAX);
        self.max_scroll.set(max);
        let top = self.scroll.get().min(max);
        self.scroll.set(top);
        let shown: Vec<Line> = lines
            .into_iter()
            .skip(usize::from(top))
            .take(height)
            .collect();
        frame.render_widget(Paragraph::new(shown), area);
    }

    /// Note the row drawn and the frame's time: the dwell starts at the
    /// first frame that draws a row.
    fn drawn(&self, key: &Key, now_ms: i64) {
        self.now_ms.set(now_ms);
        let mut chosen = self.chosen.borrow_mut();
        if chosen.as_ref().is_none_or(|(k, _)| k != key) {
            *chosen = Some((key.clone(), now_ms));
        }
    }

    /// Draw the preview of the PR list's `row` in `area`.
    pub fn render(&self, frame: &mut Frame, area: Rect, row: &PrSummary, ctx: &Ctx<'_>) {
        let key = Key::Id(row.id.clone());
        self.drawn(&key, ctx.now_ms);
        let cols = usize::from(area.width);
        let mut lines = head(row, ctx, cols);
        let read = self.stored(&key);
        lines.extend(self.pr_part(row, read, &key, ctx, cols));
        self.draw(frame, area, lines);
    }

    /// The top block's lines: its title (else the read's), its lines,
    /// and the row's size until the PR is read.
    fn top_lines(
        &self,
        top: Top,
        read: Option<&Read>,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let title = top.title.or_else(|| match read {
            Some(Read::Stored(v)) => Some(v.summary.title.clone()),
            Some(Read::Runs(r)) => r.headline.clone(),
            _ => None,
        });
        let mut lines = match title {
            Some(title) => padded(&Line::styled(clean(&title), t.title), cols),
            None => vec![Line::raw("")],
        };
        lines.extend(top.lines);
        if let Some(size) = top.size.filter(|_| !matches!(read, Some(Read::Stored(_)))) {
            lines.extend(fact("Size", size_spans(size, top.size_later, t), cols, t));
        }
        lines
    }

    /// Draw `top`, then the PR `row` as the list's preview shows it, in
    /// `area`: a row that holds its PR (founder, 2026-11-05: `:next`,
    /// search, overlap, the CI board). Its facts come from the row, so
    /// pane and row agree and show at once; the description, checks and
    /// merge state come from the cache by ID (`Key::Id`), never from the
    /// host. `top.title` `None`: the row's title.
    pub fn render_row(
        &self,
        frame: &mut Frame,
        area: Rect,
        mut top: Top,
        row: &PrSummary,
        ctx: &Ctx<'_>,
    ) {
        let key = Key::Id(row.id.clone());
        self.drawn(&key, ctx.now_ms);
        let cols = usize::from(area.width);
        let read = self.stored(&key);
        top.title.get_or_insert_with(|| row.title.clone());
        let mut lines = self.top_lines(top, read, cols, ctx);
        lines.push(Line::raw(""));
        lines.extend(self.pr_part(row, read, &key, ctx, cols));
        self.draw(frame, area, lines);
    }

    /// Draw `top`, then what `key` names (`None`: nothing more), in
    /// `area`: landed and activity (founder, 2026-11-05).
    pub fn render_top(
        &self,
        frame: &mut Frame,
        area: Rect,
        top: Top,
        key: Option<&Key>,
        ctx: &Ctx<'_>,
    ) {
        let t = ctx.theme;
        let cols = usize::from(area.width);
        let read = key.and_then(|k| self.stored(k));
        let mut lines = self.top_lines(top, read, cols, ctx);
        if let Some(key) = key {
            self.drawn(key, ctx.now_ms);
            lines.push(Line::raw(""));
            match (key, read) {
                (_, Some(Read::Stored(v))) => {
                    let v = v.as_ref();
                    lines.extend(self.pr_part(&v.summary, read, key, ctx, cols));
                }
                (Key::Commit { .. }, _) => lines.extend(self.commit_part(key, read, ctx, cols)),
                (_, Some(Read::Failed(why))) => lines.extend(padded(
                    &Line::styled(
                        format!("{} cannot read the cache: {}", t.icons.bad, clean(why)),
                        t.alert,
                    ),
                    cols,
                )),
                (_, Some(Read::HostFailed(why))) => lines.extend(padded(
                    &Line::styled(
                        format!(
                            "{} cannot read the PR from GitHub: {}",
                            t.icons.bad,
                            clean(why)
                        ),
                        t.alert,
                    ),
                    cols,
                )),
                // Not read yet, or not in the cache: the host read
                // follows after the dwell.
                _ => lines.push(Line::styled(self.wait_label(key, "the PR", ctx), t.muted)),
            }
        }
        self.draw(frame, area, lines);
    }

    /// The wait label for `key`'s read: its own clock (NEX-255).
    fn wait_label(&self, key: &Key, what: &str, ctx: &Ctx<'_>) -> String {
        if self.waiting.borrow().as_ref() != Some(key) {
            self.wait.end();
            self.waiting.replace(Some(key.clone()));
        }
        self.wait.label(what, ctx.theme.icons.ellipsis, ctx.now_ms)
    }

    /// A commit with no PR: its stored runs, worst first, as the runs
    /// view lists them, or why none show (founder, 2026-11-05). Only the
    /// first line of a commit is stored, as the top's title.
    fn commit_part(
        &self,
        key: &Key,
        read: Option<&Read>,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = vec![section_head("COMMIT", "", cols, t)];
        let runs = match read {
            // A commit that did not land, or is not mapped yet: the cache
            // keeps no message and no runs for it.
            Some(Read::Runs(r)) if r.landed_at_ms.is_none() => {
                out.extend(padded(
                    &Line::styled(
                        "Not stored as a landed commit: no message or runs.",
                        t.muted,
                    ),
                    cols,
                ));
                return out;
            }
            Some(Read::Runs(r)) => {
                // ngt stores a commit's first line only.
                out.extend(padded(
                    &Line::styled("Only its first line is stored.", t.muted),
                    cols,
                ));
                out.push(Line::raw(""));
                r
            }
            Some(Read::Failed(why)) => {
                out.extend(padded(
                    &Line::styled(
                        format!("{} cannot read the runs: {}", t.icons.bad, clean(why)),
                        t.alert,
                    ),
                    cols,
                ));
                return out;
            }
            _ => {
                out.push(Line::styled(self.wait_label(key, "the runs", ctx), t.muted));
                return out;
            }
        };
        if runs.runs.is_empty() {
            let why = super::runs::RunsView::empty(runs, ctx.now_ms).trim();
            out.extend(fact("Runs", vec![Span::styled(why, t.muted)], cols, t));
            return out;
        }
        for (i, r) in runs.runs.iter().enumerate() {
            let (glyph, style) = checks::mark(r.outcome(), t);
            let mut value = vec![
                Span::styled(glyph, style),
                Span::raw(format!(" {}", clean(&r.name))),
                Span::styled(format!(" · {}", super::runs::word(r)), style),
            ];
            // Blank when the host gave no times: never a guess.
            if let Some(took) = r.took_ms(runs.synced_at_ms) {
                value.push(Span::styled(format!(" · {}", duration(took)), t.muted));
            }
            out.extend(fact(if i == 0 { "Runs" } else { "" }, value, cols, t));
        }
        if runs.replaced > 0 {
            out.extend(fact(
                "",
                vec![Span::styled(
                    format!(
                        "+{} older · C shows all",
                        count(runs.replaced as u64, "run", "runs")
                    ),
                    t.faint,
                )],
                cols,
                t,
            ));
        }
        if let Some(at) = runs.synced_at_ms {
            out.extend(padded(
                &Line::styled(format!("runs from {}", ago(ctx.now_ms, at)), t.faint),
                cols,
            ));
        }
        out
    }

    /// The PR's own part, as the list's preview shows it: CI, review,
    /// merge (open PRs), size, labels, how old, then the description.
    fn pr_part(
        &self,
        row: &PrSummary,
        read: Option<&Read>,
        key: &Key,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let view = match read {
            Some(Read::Stored(v)) => Some(v.as_ref()),
            _ => None,
        };
        let detail = view.and_then(|v| v.detail.as_ref());
        let mut out = Vec::new();
        let checks_now = current(row, detail);
        out.extend(fact("CI", self.ci(row, checks_now, ctx), cols, t));
        if let Some(d) = checks_now {
            out.extend(failing(d, cols, t));
        }
        out.extend(fact("Review", review(row, detail, ctx), cols, t));
        if row.state == PrState::Open {
            out.extend(fact(
                "Merge",
                merge(row, detail, read.is_some(), ctx),
                cols,
                t,
            ));
        }
        out.extend(fact("Size", size(row, detail, ctx), cols, t));
        if !row.labels.is_empty() {
            let names: Vec<String> = row.labels.iter().map(|l| clean(&l.name)).collect();
            out.extend(fact(
                "Labels",
                vec![Span::styled(names.join(" · "), t.muted)],
                cols,
                t,
            ));
        }
        // The detail (checks, threads) can be older than the row.
        let data = ago(now, row.fetched_at_ms);
        let older = detail
            .map(|d| ago(now, d.fetched_at_ms))
            .filter(|d| *d != data)
            .map_or(String::new(), |d| format!(" · detail from {d}"));
        out.extend(padded(
            &Line::styled(
                format!(
                    "updated {} · {} · data from {data}{older}",
                    ago(now, row.updated_at_ms),
                    count(row.comments_count, "comment", "comments"),
                ),
                t.faint,
            ),
            cols,
        ));
        out.push(Line::raw(""));
        out.extend(self.description(row, read, key, ctx, cols));
        out
    }

    /// The CI line: the row's state, as the list shows it, and when it
    /// was seen; then the counts of `checks`, a detail for that state.
    /// A list the host cut says so.
    fn ci(&self, row: &PrSummary, detail: Option<&Detail>, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let now = ctx.now_ms;
        let Some(d) = &row.details else {
            let (g, s) = t.ci(None);
            return vec![
                Span::styled(g, s),
                // The PR view's words: why in brackets (NEX-285).
                Span::raw(" not known"),
                Span::styled(" (not read yet)", t.muted),
            ];
        };
        let (glyph, words) = match d.ci(now) {
            CiNow::Known(state) => (t.ci(Some(state)), ci_word(state).to_owned()),
            CiNow::Unknown(why) => (t.ci(None), format!("not known ({})", why.words())),
        };
        let mut spans = vec![
            Span::styled(glyph.0, glyph.1),
            Span::raw(format!(" {words}")),
        ];
        if let Some(det) = detail {
            let (checks, _) = checks::newest_sorted(det);
            let counts: Vec<String> = [
                Outcome::Failed,
                Outcome::Running,
                Outcome::Unknown,
                Outcome::Cancelled,
                Outcome::Passed,
                Outcome::Skipped,
            ]
            .into_iter()
            .filter_map(|o| {
                let n = checks.iter().filter(|(x, _)| *x == o).count();
                (n > 0).then(|| format!("{n} {}", o.word()))
            })
            .collect();
            if !counts.is_empty() {
                spans.push(Span::styled(format!(" · {}", counts.join(", ")), t.muted));
            }
            if det.checks_total > det.checks.len() as u64 {
                spans.push(Span::styled(
                    format!(" · showing {} of {}", det.checks.len(), det.checks_total),
                    t.warn,
                ));
            }
        }
        spans.push(Span::styled(
            format!(" · {}", ago(now, d.ci_at_ms)),
            t.muted,
        ));
        spans
    }

    /// The description, folded, as the PR view shows it; or why it does
    /// not show.
    fn description(
        &self,
        row: &PrSummary,
        read: Option<&Read>,
        key: &Key,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut out = Vec::new();
        let head = |more: &str| section_head("DESCRIPTION", more, cols, t);
        let view = match read {
            None => {
                out.push(head(""));
                out.push(Line::styled(
                    self.wait_label(key, "the description", ctx),
                    t.muted,
                ));
                return out;
            }
            Some(Read::Missing) => {
                out.push(head(""));
                out.extend(padded(
                    &Line::styled("Not in this account's cache. Press r to sync.", t.warn),
                    cols,
                ));
                return out;
            }
            Some(Read::Failed(why) | Read::HostFailed(why)) => {
                out.push(head(""));
                out.extend(padded(
                    &Line::styled(
                        format!("{} cannot read the cache: {}", t.icons.bad, clean(why)),
                        t.alert,
                    ),
                    cols,
                ));
                return out;
            }
            Some(Read::Stored(v)) => v,
            Some(Read::Runs(_)) => return out,
        };
        let tasks = match view.doc.tasks {
            Some(tasks) => format!(" · {} of {} tasks done", tasks.done, tasks.total),
            None => String::new(),
        };
        out.push(head(&tasks));
        if view.doc.lines.is_empty() {
            out.push(Line::styled(" No description.", t.muted));
            return out;
        }
        let cached = self
            .body
            .borrow()
            .as_ref()
            .filter(|(id, w, stamp, _)| *id == row.id && *w == cols && *stamp == t.stamp())
            .map(|(_, _, _, rows)| rows.clone());
        let rows = cached.unwrap_or_else(|| {
            let shown = super::doc::rows(&view.doc, cols, false, Some(BODY_ROWS), t);
            let mut rows = shown.rows;
            if shown.left > 0 || view.doc.has_folds() {
                let more = match shown.left {
                    0 => String::new(),
                    1 => "+1 line · ".to_owned(),
                    n => format!("+{n} lines · "),
                };
                rows.push(Line::styled(
                    format!(" {} {more}enter opens all", t.icons.ellipsis),
                    t.muted,
                ));
            }
            let rows = Rc::new(rows);
            self.body
                .replace(Some((row.id.clone(), cols, t.stamp(), rows.clone())));
            rows
        });
        out.extend(rows.iter().cloned());
        out
    }
}

/// What the pane shows under a view's top block.
pub enum Below<'a> {
    /// The row's own PR, as the list's preview shows it (`render_row`).
    Row(&'a PrSummary),
    /// What a key names (`render_top`): a PR by number, a commit, or
    /// nothing more.
    Key(Option<Key>),
}

impl Below<'_> {
    /// What the pane reads for it.
    pub fn want(&self) -> Want {
        match self {
            Self::Row(pr) => Want {
                key: Some(Key::Id(pr.id.clone())),
                stamp: pr.fetched_at_ms,
            },
            Self::Key(key) => Want {
                key: key.clone(),
                stamp: 0,
            },
        }
    }
}

/// What the pane reads for the selected row, and the row's fetch time:
/// a newer row reads again. A view takes it from `Below::want` while it
/// borrows its row, then gives it to `Pane::wants`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    key: Option<Key>,
    stamp: i64,
}

/// A view's pane (founder, 2026-11-05: `:next`, search, overlap and the
/// CI board): the preview, `p`'s choice shared with every view, and
/// what `p` last said. The view gives the selected row's top block and
/// what is below it; the pane splits, reads and draws.
#[derive(Default)]
pub struct Pane {
    preview: Preview,
    shared: Shared,
    note: Option<super::status::Message>,
}

impl Pane {
    /// The app's shared choice and size (`Component::share_preview`).
    pub fn share(&mut self, shared: &Shared) {
        self.shared = shared.clone();
    }

    /// The pane is on screen: switched on, with room for it.
    pub fn on(&self) -> bool {
        self.shared.on()
    }

    /// The terminal has room for the pane: `p` works.
    pub fn room(&self) -> bool {
        self.shared.room()
    }

    /// `key` (`p`, or `P` on the CI board): hide the pane, or show it
    /// again; the choice to save.
    pub fn toggle(&mut self, key: char) -> Command {
        let (note, cmd) = toggle(&self.shared, key);
        self.note = Some(note);
        cmd
    }

    /// What `p` said, once (`Component::take_message`).
    pub fn take_note(&mut self) -> Option<super::status::Message> {
        self.note.take()
    }

    /// `J` and `K`.
    pub fn scroll(&self, down: bool) {
        self.preview.scroll(down);
    }

    /// The stored detail of PR `id`, when the pane read it last.
    pub fn detail_of(&self, id: &PrId) -> Option<&ngt_core::cache::PrDetailView> {
        self.preview.detail_of(id)
    }

    /// Every update: the preview takes only the answers it asked for.
    pub fn update(&mut self, event: &AppEvent) {
        self.preview.update(event);
    }

    /// On top again, or a read was lost (NEX-145): read again.
    pub fn came_back(&mut self) {
        self.preview.came_back();
    }

    /// The read the pane needs now for the selected row (`None`: no
    /// row), when it shows: see `Preview::wants`.
    pub fn wants(&mut self, want: Option<Want>) -> Option<Command> {
        if !self.on() {
            return None;
        }
        let want = want?;
        self.preview.wants(want.key, want.stamp)
    }

    /// The selected row stayed `DWELL_MS`, as the last frame saw it.
    pub fn settled(&self, want: &Want) -> bool {
        want.key
            .as_ref()
            .is_some_and(|key| self.preview.settled(key))
    }

    /// The pane's next frame for the selected row, when it shows: its
    /// wait label's next step, the first at the dwell's end.
    pub fn next_frame_ms(&self, below: Option<Below<'_>>, now_ms: i64) -> Option<i64> {
        let key = below.filter(|_| self.on())?.want().key?;
        self.preview.next_frame_ms(&key, now_ms)
    }

    /// Split `body` (`split`) and draw the selected row's pane: `top`
    /// builds its top block at the pane's width. The rows' area.
    pub fn render(
        &self,
        frame: &mut Frame,
        body: Rect,
        top: impl FnOnce(usize) -> Top,
        below: Below<'_>,
        ctx: &Ctx<'_>,
    ) -> Rect {
        let (list, area) = split(frame, body, ctx.theme);
        let top = top(usize::from(area.width));
        match below {
            Below::Row(pr) => self.preview.render_row(frame, area, top, pr, ctx),
            Below::Key(key) => self.preview.render_top(frame, area, top, key.as_ref(), ctx),
        }
        list
    }
}

/// The title, then the ref, author, state and age (muted), of the PR
/// list's row.
fn head(row: &PrSummary, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let mut out = Vec::new();
    // The title is the one element in focus (NEX-252).
    let title = Line::styled(clean(&row.title), t.title);
    out.extend(padded(&title, cols));
    out.extend(ref_line(row, ctx, cols));
    out.push(Line::raw(""));
    out
}

/// The ref, author, state and age of PR `row`, muted, at `cols`: the
/// ref line of the list's pane, and of a top block over a row's PR.
pub(crate) fn ref_line(row: &PrSummary, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
    let t = ctx.theme;
    let state = match (row.state, row.is_draft) {
        (PrState::Open, true) => "draft",
        (PrState::Open, false) => "open",
        (PrState::Closed, _) => "closed",
        (PrState::Merged, _) => "merged",
    };
    let author = match (&row.author_login, row.author_kind) {
        (None, _) => "unknown author".to_owned(),
        (Some(a), ngt_proto::AuthorKind::Bot) => format!("{} (bot)", clean(a)),
        (Some(a), _) => clean(a),
    };
    let meta = Line::styled(
        format!(
            "{} · {author} · {state} · opened {}",
            row.pr_ref,
            ago(ctx.now_ms, row.created_at_ms)
        ),
        t.muted,
    );
    padded(&meta, cols)
}

/// A section head in faint capitals, as the PR view's (NEX-285); `more`:
/// what follows it, muted.
fn section_head(name: &'static str, more: &str, cols: usize, t: &Theme) -> Line<'static> {
    let used = 4 + name.len() + super::text::width(more);
    Line::from(vec![
        Span::styled(format!(" {} ", t.icons.rule.repeat(2)), t.rule),
        Span::styled(name, t.faint),
        Span::styled(more.to_owned(), t.muted),
        Span::styled(
            format!(" {}", t.icons.rule.repeat(cols.saturating_sub(used + 1))),
            t.rule,
        ),
    ])
}

/// `line` wrapped at `cols`, each row one cell in from the edge.
pub(crate) fn padded(line: &Line<'_>, cols: usize) -> Vec<Line<'static>> {
    wrap_line(line, cols.saturating_sub(1))
        .into_iter()
        .map(|mut row| {
            row.spans.insert(0, Span::raw(" "));
            row
        })
        .collect()
}

/// `label` in its column, then `value`, wrapped under the value. An
/// empty label continues the fact above.
pub(crate) fn fact(
    label: &str,
    value: Vec<Span<'static>>,
    cols: usize,
    t: &Theme,
) -> Vec<Line<'static>> {
    let lead = LABEL + 1;
    let line = Line::from(value);
    wrap_line(&line, cols.saturating_sub(lead))
        .into_iter()
        .enumerate()
        .map(|(i, mut row)| {
            let head = if i == 0 {
                Span::styled(format!(" {label:<LABEL$}"), t.faint)
            } else {
                Span::raw(" ".repeat(lead))
            };
            row.spans.insert(0, head);
            row
        })
        .collect()
}

/// `+8 −5 · 2 files` in the diff's tones. `later`: `later +8 −5 ·
/// 2 files`, muted: the PR's size at a later head than the row's.
fn size_spans(size: Size, later: bool, t: &Theme) -> Vec<Span<'static>> {
    let files = if size.changed_files == 1 {
        "file"
    } else {
        "files"
    };
    let (added, removed) = if later {
        (t.muted, t.muted)
    } else {
        (t.added, t.removed)
    };
    let mut spans = Vec::with_capacity(4);
    if later {
        spans.push(Span::styled("later ", t.muted));
    }
    spans.extend([
        Span::styled(format!("+{}", size.additions), added),
        Span::styled(format!(" {}{}", t.icons.minus, size.deletions), removed),
        Span::styled(format!(" · {} {files}", size.changed_files), t.muted),
    ]);
    spans
}

/// The detail, when its checks are for the row's head and at least as
/// new as the row's CI (review of #314): else its counts would qualify
/// another state than the one the row shows. An unknown head is not the
/// same head.
fn current<'a>(row: &PrSummary, detail: Option<&'a Detail>) -> Option<&'a Detail> {
    let r = row.details.as_ref()?;
    let d = detail?;
    let same = r.head_sha.is_some() && d.head_sha == r.head_sha;
    (same && d.checks_at_ms >= r.ci_at_ms).then_some(d)
}

/// The failing, running and unknown checks by name, at most
/// `CHECKS_SHOWN`, the rest counted.
fn failing(d: &Detail, cols: usize, t: &crate::theme::Theme) -> Vec<Line<'static>> {
    let (checks, _) = checks::newest_sorted(d);
    let worth: Vec<_> = checks
        .iter()
        .filter(|(o, _)| matches!(o, Outcome::Failed | Outcome::Running | Outcome::Unknown))
        .collect();
    let mut out = Vec::new();
    for (o, c) in worth.iter().take(CHECKS_SHOWN) {
        let (glyph, style) = checks::mark(*o, t);
        out.extend(fact(
            "",
            vec![
                Span::styled(glyph, style),
                Span::styled(format!(" {}", clean(&c.name)), t.muted),
            ],
            cols,
            t,
        ));
    }
    if worth.len() > CHECKS_SHOWN {
        out.extend(fact(
            "",
            vec![Span::styled(
                format!("+{} more · C shows all", worth.len() - CHECKS_SHOWN),
                t.faint,
            )],
            cols,
            t,
        ));
    }
    out
}

/// The review line, in the PR view's words.
fn review(row: &PrSummary, detail: Option<&Detail>, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
    let t = ctx.theme;
    let now_review = row
        .details
        .as_ref()
        .map_or(ReviewNow::Unknown, |d| d.review_now());
    let (g, s) = t.review(now_review);
    let opinions = row.details.as_ref().and_then(|d| d.opinions);
    let words = match now_review {
        ReviewNow::Decision(d) => format!("{}{}", review_word(d), by_kind(opinions)),
        ReviewNow::NoDecision(o) => format!("{}{}", no_decision(row, detail, o), by_kind(Some(o))),
        ReviewNow::Unknown => "not known (not read yet)".to_owned(),
    };
    let mut spans = vec![Span::styled(g, s), Span::raw(format!(" {words}"))];
    if let Some(d) = detail.filter(|d| !d.requested_reviewers.is_empty()) {
        let names: Vec<String> = d.requested_reviewers.iter().map(|n| clean(n)).collect();
        spans.push(Span::styled(
            format!(" · asked: {}", names.join(", ")),
            t.muted,
        ));
    }
    spans
}

/// Whether it can merge, in the PR view's words (NEX-79).
fn merge(
    row: &PrSummary,
    detail: Option<&Detail>,
    answered: bool,
    ctx: &Ctx<'_>,
) -> Vec<Span<'static>> {
    let t = ctx.theme;
    if !answered {
        return vec![
            Span::styled(t.icons.unknown, t.muted),
            Span::styled(" reading the cache", t.muted),
        ];
    }
    let (verdict, blockers) = ngt_core::merge::of(row, detail);
    let (glyph, style) = match verdict {
        Verdict::Ready => (t.icons.ok, t.good),
        Verdict::Blocked => (t.icons.bad, t.alert),
        Verdict::InQueue(_) => (t.icons.pending, t.pending),
        Verdict::Unknown | Verdict::NotRead => (t.icons.unknown, t.muted),
    };
    let mut spans = vec![
        Span::styled(glyph, style),
        Span::raw(format!(
            " {}",
            super::pr_detail::merge_words(&verdict, &blockers)
        )),
    ];
    if let (false, Some(d)) = (matches!(verdict, Verdict::NotRead), detail) {
        spans.push(Span::styled(
            format!(" · {}", ago(ctx.now_ms, d.fetched_at_ms)),
            t.muted,
        ));
    }
    spans
}

/// Lines added and removed, files, and open threads.
fn size(row: &PrSummary, detail: Option<&Detail>, ctx: &Ctx<'_>) -> Vec<Span<'static>> {
    let t = ctx.theme;
    let mut spans = match row.details.as_ref().and_then(|d| d.size) {
        None => vec![Span::styled(
            "not known (not read for this head yet)",
            t.muted,
        )],
        Some(s) => vec![
            Span::styled(format!("+{}", s.additions), t.added),
            Span::raw(" "),
            Span::styled(format!("{}{}", t.icons.minus, s.deletions), t.removed),
            Span::styled(
                format!(" · {}", count(s.changed_files, "file", "files")),
                t.muted,
            ),
        ],
    };
    if let Some(d) = detail {
        let open = d.threads.iter().filter(|th| !th.is_resolved).count();
        // The host sends the first threads only: a cut list is a floor.
        let floor = if d.threads_total > d.threads.len() as u64 {
            "at least "
        } else {
            ""
        };
        spans.push(Span::styled(
            format!(
                " · {floor}{}",
                count(open as u64, "open thread", "open threads")
            ),
            t.muted,
        ));
    }
    spans
}
