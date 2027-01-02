//! The preview pane (NEX-254): the selected row beside the list on wide
//! terminals, as in gh-dash, and below it from 120 to 149 columns (#642,
//! founder 2026-11-24). The keys stay on the list. Every view with
//! a pane uses this one (founder, 2026-11-05): the PR list, landed,
//! activity, `:next`, search, overlap, the CI board, the issues and the
//! Triage tab; `place` places it the same way in each.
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

use gic_core::cache::{PrDetailView as Detail, PrPreview, PrSummary, Size};
use gic_core::checks::Outcome;
use gic_core::ci::CiNow;
use gic_core::landed::LandingRuns;
use gic_core::merge::Verdict;
use gic_core::review::ReviewNow;
use gic_core::session::{Command, PrNumber, Update};
use gic_proto::{PrId, PrState};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use super::Ctx;
use super::checks;
use super::pr_detail::{by_kind, no_decision, review_word};
use super::status::{ViewAge, Wait, count};
use super::text::{GLUE, clean, line_width, title_rows, wrap_fact, wrap_line_to};
use crate::event::AppEvent;
use crate::format::{ago, duration};
use crate::theme::Theme;

/// The pane shows from this terminal size (founder, NEX-254), in every
/// view that has one.
pub const ROOM: (u16, u16) = (120, 30);
/// From this many columns the pane is beside the rows; under it, below
/// them (founder, 2026-11-24, #642).
const BESIDE: u16 = 150;
/// The list beside the pane keeps this many columns.
const LIST_KEEPS: u16 = 80;
/// The widest pane beside the rows. A pane below them is wider, so its
/// width alone says which of the two it is (`Cols::of`).
const WIDEST: u16 = 100;
/// The least rows of a pane below the rows, its rule included: the
/// title, four rows of facts, the age and one row of text.
const BELOW_LEAST: u16 = 8;
/// The rows over a pane keep this many.
const LIST_ROWS: u16 = 8;
/// A row's PR that the cache does not hold is read from the host once
/// the row stayed selected this long (founder, 2026-11-05): when its
/// wait label shows. The label's timer wakes the app for it.
pub const DWELL_MS: i64 = super::status::QUIET_MS;

/// Cells of the label before each fact (`Review  `).
const LABEL: usize = 8;
/// Failing and running checks named under the CI line; the rest are
/// counted.
const CHECKS_SHOWN: usize = 3;
/// A late title under this many cells says nothing: the ref stays alone.
const LATE_LEAST: usize = 12;
/// Rows of the description the pane holds; omitted rows are counted.
const BODY_ROWS: usize = 200;

type Rows = Rc<Vec<Line<'static>>>;
type CheckRows = Rc<Vec<(Outcome, String)>>;

/// The terminal at `size` has room for a pane.
pub fn room(size: (u16, u16)) -> bool {
    size.0 >= ROOM.0 && size.1 >= ROOM.1
}

/// The list's and the pane's places in `body`, with the rule between
/// them drawn. From `BESIDE` columns the pane is at the right (`split`);
/// under it the pane is below and takes a third of the rows (#642).
/// Every view with a pane places it here.
pub fn place(frame: &mut Frame, body: Rect, t: &Theme) -> (Rect, Rect) {
    if body.width >= BESIDE {
        return split(frame, body, t);
    }
    let h = (body.height / 3)
        .max(BELOW_LEAST)
        .min(body.height.saturating_sub(LIST_ROWS));
    let [list, rule, pane] = Layout::vertical([
        Constraint::Fill(1),
        Constraint::Length(h.min(1)),
        Constraint::Length(h.saturating_sub(1)),
    ])
    .areas(body);
    let line = t.icons.rule.repeat(usize::from(rule.width));
    frame.render_widget(Paragraph::new(Line::styled(line, t.rule)), rule);
    (list, pane)
}

/// The list and the pane at its right, with the rule between them drawn:
/// the list keeps `LIST_KEEPS` columns, the pane takes two fifths, at
/// most `WIDEST`.
fn split(frame: &mut Frame, body: Rect, t: &Theme) -> (Rect, Rect) {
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

/// The widths a pane's lines are built at.
#[derive(Debug, Clone, Copy)]
pub struct Cols {
    /// The pane's width: the title, the ref line and the text.
    pub whole: usize,
    /// A fact's: half the pane when it is below the rows, where the
    /// facts take two columns.
    pub fact: usize,
}

impl Cols {
    pub fn of(width: u16) -> Self {
        let whole = usize::from(width);
        Self {
            whole,
            fact: if width > WIDEST { whole / 2 } else { whole },
        }
    }

    /// The pane is below the rows: the facts take two columns.
    pub fn two(self) -> bool {
        self.fact < self.whole
    }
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

/// What the preview's keys say where the pane cannot show: the same in
/// every view. The choice does not change.
pub const NO_ROOM: &str = "no room for the preview here";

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
    /// The row a preview read is for.
    pub fn of_read(cmd: &Command) -> Option<Self> {
        match cmd {
            Command::Preview(id) => Some(Self::Id(id.clone())),
            Command::PreviewNumber(n) => Some(Self::Number(n.clone())),
            Command::PreviewCommit { repo, oid } => Some(Self::Commit {
                repo: repo.clone(),
                oid: oid.clone(),
            }),
            _ => None,
        }
    }

    /// The row the session's answer to a preview read is for: what it
    /// read, or why it could not. A host read's failure is not the
    /// cache's answer.
    pub fn of_answer(update: &Update) -> Option<Self> {
        match update {
            Update::Preview { id, .. } | Update::PreviewFailed { id, .. } => {
                Some(Self::Id(id.clone()))
            }
            Update::PreviewNumber { pr, .. }
            | Update::PreviewNumberFailed {
                pr,
                from_host: false,
                ..
            } => Some(Self::Number(pr.clone())),
            Update::LandingRuns(runs) => Some(Self::Commit {
                repo: runs.repo.clone(),
                oid: runs.oid.clone(),
            }),
            Update::LandingRunsFailed { repo, oid, .. } => Some(Self::Commit {
                repo: repo.clone(),
                oid: oid.clone(),
            }),
            _ => None,
        }
    }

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
    /// headline; a blank row until then, so nothing moves (below the rows
    /// `title_row`).
    pub title: Option<String>,
    /// The muted ref line (`Cols::whole`), a blank row, then the
    /// labelled facts (`Cols::fact`), with `padded` and `fact`.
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
    Stored(Box<PrPreview>),
    /// Not in this account's cache.
    Missing,
    /// The cache could not read it: why.
    Failed(String),
    /// The host read failed: why (founder, 2026-11-05).
    HostFailed(String),
    /// A commit's stored runs.
    Runs(Arc<LandingRuns>),
}

/// A PR's facts, in the three parts a layout places.
struct PrFacts {
    ci: Vec<Line<'static>>,
    /// The checks that need a look.
    checks: Vec<Line<'static>>,
    review: Vec<Line<'static>>,
    /// Open PRs only, else empty. Not wrapped: a layout can give it the
    /// whole width (`merge_rows`).
    merge: Vec<Span<'static>>,
    /// The size and the labels.
    size: Vec<Line<'static>>,
}

/// The Merge fact in rows of `cols` cells; none for a PR that is not open.
fn merge_rows(merge: Vec<Span<'static>>, cols: usize, t: &Theme) -> Vec<Line<'static>> {
    match merge.is_empty() {
        true => Vec::new(),
        false => fact("Merge", merge, cols, t),
    }
}

/// The pane's lines as a frame builds them: lines, and rows shared with
/// a cache (the description's), never copied (review of #433).
#[derive(Default)]
struct Parts {
    done: Vec<Rows>,
    open: Vec<Line<'static>>,
    /// Where the text under the facts begins; `None`: none yet.
    text_at: Option<usize>,
    /// How old the data is, in the last row of a pane below the rows:
    /// its rows are few, and the age must not scroll away (#642).
    foot: Option<Line<'static>>,
}

/// What a frame of the pane shows.
struct Sheet {
    rows: Vec<Rows>,
    text_at: usize,
    foot: Option<Line<'static>>,
}

impl Parts {
    fn push(&mut self, line: Line<'static>) {
        self.open.push(line);
    }

    fn extend(&mut self, lines: impl IntoIterator<Item = Line<'static>>) {
        self.open.extend(lines);
    }

    /// `rows` after the lines so far, without a copy.
    fn share(&mut self, rows: Rows) {
        self.close();
        self.done.push(rows);
    }

    fn len(&self) -> usize {
        self.done.iter().map(|p| p.len()).sum::<usize>() + self.open.len()
    }

    /// The text under the facts begins here.
    fn text(&mut self) {
        self.text_at = Some(self.len());
    }

    fn close(&mut self) {
        if !self.open.is_empty() {
            self.done.push(Rc::new(std::mem::take(&mut self.open)));
        }
    }

    /// `words` in the pane's last row, `more` after them when both fit.
    fn foot(&mut self, words: &str, more: &str, cols: usize, t: &Theme) {
        let whole = Line::styled(format!(" {words}{more}"), t.faint);
        self.foot = Some(if line_width(&whole) < cols {
            whole
        } else {
            Line::styled(format!(" {words}"), t.faint)
        });
    }

    fn finish(mut self) -> Sheet {
        self.close();
        let len = self.len();
        Sheet {
            rows: self.done,
            text_at: self.text_at.unwrap_or(len),
            foot: self.foot,
        }
    }
}

/// What a scroll's row number counts in: another width wraps the same
/// content in other rows (#642).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shape {
    cols: u16,
    /// Where the text begins, under the facts.
    text_at: u16,
    len: u16,
}

impl Shape {
    /// The row here that shows what `row` shows in `from`: the same
    /// share of the facts, or of the text.
    fn row_of(self, row: u16, from: Self) -> u16 {
        if self.cols == from.cols || from.len == 0 {
            return row;
        }
        let share = |at: u16, of: u16, here: u16| {
            u16::try_from(u32::from(at) * u32::from(here) / u32::from(of.max(1)))
                .unwrap_or(u16::MAX)
        };
        match row.checked_sub(from.text_at) {
            Some(at) => self.text_at + share(at, from.len - from.text_at, self.len - self.text_at),
            None => share(row, from.text_at, self.text_at),
        }
    }
}

#[derive(Default)]
pub struct Preview {
    /// The last answer, and what it is for.
    read: Option<(Key, Read)>,
    /// A failed refresh of that answer. Keep its successful data and age.
    error: Option<(Key, String)>,
    /// A host failure survives rereads of the same cached complete detail.
    refresh_error: Option<(Key, String, Option<i64>)>,
    /// What the pane last asked for, with its row's fetch time: a newer
    /// row reads again.
    sent: Option<(Key, i64)>,
    /// A feed was read again: refresh its selected row once, after a frame.
    refresh: bool,
    /// A cache read is pending; do not fetch from an older missing answer.
    reading: bool,
    /// The host read asked for the selected row (founder, 2026-11-05).
    fetched: Option<PrNumber>,
    /// The row drawn, and the first frame that drew it: the dwell.
    chosen: RefCell<Option<(Key, i64)>>,
    /// The time of the last frame.
    now_ms: Cell<i64>,
    /// The first row on screen, and the shape it counts in.
    scroll: Cell<u16>,
    scroll_in: Cell<Shape>,
    /// The shape the last frame drew, and the last scroll there that
    /// still shows content.
    last: Cell<(Shape, u16)>,
    /// The description's rows for a PR and a width: wrapping a long body
    /// on every frame costs more than the frame budget (NEX-55).
    body: RefCell<Option<(PrId, usize, u32, Rows)>>,
    /// Newest checks, worst first. Names and outcomes do not depend on
    /// the frame's width, theme or clock.
    checks: RefCell<Option<CheckRows>>,
    /// The selected row's read on its way, and its key (NEX-255): each
    /// row the cursor reaches starts its own wait, so `j` held down
    /// shows no label.
    wait: Wait,
    waiting: RefCell<Option<Key>>,
}

impl Preview {
    /// Take the session's answer to a preview read.
    pub fn update(&mut self, event: &AppEvent) {
        if let Update::PreviewRefresh { want, error } = event {
            let key = match want {
                gic_core::cache::PrefetchWant::Id(id) => Key::Id(id.clone()),
                gic_core::cache::PrefetchWant::Number { repo, number } => Key::Number(PrNumber {
                    repo: repo.clone(),
                    number: *number,
                }),
            };
            if self.asked(&key) {
                let at = match self.stored(&key) {
                    Some(Read::Stored(pr)) => pr.detail.as_ref().map(|d| d.fetched_at_ms),
                    _ => None,
                };
                self.refresh_error = error
                    .as_ref()
                    .map(|why| (key, format!("cannot read the PR from GitHub: {why}"), at));
            }
            return;
        }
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
        // A host failure does not complete a pending cache read.
        if !matches!(&read, Read::HostFailed(_)) {
            self.reading = false;
        }
        // A cache miss is not recovery from a host failure. The fetch
        // guard still holds, so replacing it would leave a false wait.
        if matches!(read, Read::Missing) && matches!(self.stored(&key), Some(Read::HostFailed(_))) {
            return;
        }
        if matches!(self.stored(&key), Some(Read::Stored(_) | Read::Runs(_))) {
            let failure = match &read {
                Read::Failed(why) => {
                    let what = if matches!(key, Key::Commit { .. }) {
                        "runs"
                    } else {
                        "cache"
                    };
                    Some(format!("cannot read the {what}: {why}"))
                }
                Read::HostFailed(why) => Some(format!("cannot read the PR from GitHub: {why}")),
                _ => None,
            };
            if let Some(why) = failure {
                self.error = Some((key, why));
                return;
            }
        }
        // A successful read by another process can recover the preview
        // too. A changed summary alone proves nothing about full detail.
        // Without a prior detail time, a first cache answer proves nothing.
        if let (Some((failed, _, at)), Read::Stored(pr)) = (&self.refresh_error, &read)
            && failed == &key
            && pr
                .detail
                .as_ref()
                .is_some_and(|d| at.is_some_and(|at| d.fetched_at_ms > at))
        {
            self.refresh_error = None;
        }
        // Compare content, not fetch times: a refresh can keep the same
        // body, and changed facts can have the same timestamp.
        let previous = match (self.stored(&key), &read) {
            (Some(Read::Stored(old)), Read::Stored(new)) if old.summary.id == new.summary.id => {
                Some((old, new))
            }
            _ => None,
        };
        if previous.is_none_or(|(old, new)| old.doc != new.doc) {
            self.body.replace(None);
        }
        if previous.is_none_or(|(old, new)| match (&old.detail, &new.detail) {
            (Some(old), Some(new)) => {
                old.checks != new.checks || old.events_known != new.events_known
            }
            _ => true,
        }) {
            self.checks.replace(None);
        }
        self.error = None;
        self.read = Some((key, read));
    }

    fn asked(&self, key: &Key) -> bool {
        self.sent.as_ref().is_some_and(|(k, _)| k == key)
    }

    /// The stored detail of PR `id`, when its read is the last answer
    /// (the palette's merge note, NEX-257).
    pub fn detail_of(&self, id: &PrId) -> Option<&gic_core::cache::PrDetailView> {
        match &self.read {
            Some((Key::Id(read_id), Read::Stored(pr))) if read_id == id => pr.detail.as_deref(),
            _ => None,
        }
    }

    /// Forget every answer: another account's rows are on screen.
    pub fn clear(&mut self) {
        self.read = None;
        self.error = None;
        self.refresh_error = None;
        self.sent = None;
        self.fetched = None;
        self.refresh = false;
        self.reading = false;
        self.body.replace(None);
        self.checks.replace(None);
        self.to_top();
    }

    /// Read the selected row from the cache again after a feed update.
    /// Keep its content, scroll and host-fetch guard while that read waits.
    pub fn refresh(&mut self) {
        self.refresh = true;
    }

    /// A manual sync permits one host retry, after the cache read.
    pub fn retry(&mut self) {
        self.refresh = true;
        self.fetched = None;
    }

    /// On top again, or a read was lost (NEX-145): read again, as the
    /// cache may have changed (NEX-254); a lost host read is asked again.
    pub fn came_back(&mut self) {
        self.retry();
    }

    /// Another row is on screen: its pane starts at the top (a view that
    /// reads its own text, `render_text`; NEX-422).
    pub fn to_top(&self) {
        self.scroll.set(0);
        self.scroll_in.set(Shape::default());
    }

    /// `J` and `K`: one row down or up, never past the end.
    pub fn scroll(&self, down: bool) {
        let (shape, max) = self.last.get();
        let at = shape
            .row_of(self.scroll.get(), self.scroll_in.get())
            .min(max);
        let to = if down {
            at.saturating_add(1).min(max)
        } else {
            at.saturating_sub(1)
        };
        self.scroll.set(to);
        self.scroll_in.set(shape);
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
        if self.refresh || self.sent.as_ref() != Some(&want) {
            self.refresh = false;
            if self.sent.as_ref().is_none_or(|(k, _)| *k != want.0) {
                self.to_top();
                self.fetched = None;
            }
            let cmd = want.0.command();
            self.reading = true;
            self.sent = Some(want);
            return Some(cmd);
        }
        let Key::Number(n) = &want.0 else {
            return None;
        };
        let due = self.dwell_ends(&want.0)?;
        (!self.reading
            && self.missing(&want.0)
            && self.fetched.as_ref() != Some(n)
            && self.now_ms.get() >= due)
            .then(|| {
                self.fetched = Some(n.clone());
                Command::FetchPreview(n.clone())
            })
    }

    /// The cache's last answer for `key` was that it holds the PR. Until
    /// that answer, and when the cache lacks the PR, the pane reads a
    /// landed or activity row's PR from the host itself
    /// (`FetchPreview`): a prefetch of it would read it twice (NEX-381).
    pub fn holds(&self, key: &Key) -> bool {
        matches!(self.stored(key), Some(Read::Stored(_)))
    }

    /// The cache's last answer for `key` was that it holds no such PR.
    fn missing(&self, key: &Key) -> bool {
        matches!(self.stored(key), Some(Read::Missing | Read::HostFailed(_)))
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

    /// Keep the read's age visible when a refresh fails. The error is
    /// host text; clean it at the same boundary as the other pane text.
    fn refresh_warning(&self, key: &Key, ctx: &Ctx<'_>, cols: usize) -> Vec<Line<'static>> {
        let host_error = self.refresh_error.as_ref().filter(|(k, _, _)| k == key);
        let why = self
            .error
            .as_ref()
            .filter(|(k, _)| k == key)
            .map(|(_, why)| why)
            .or_else(|| host_error.map(|(_, why, _)| why));
        let Some(why) = why else {
            return Vec::new();
        };
        let at = match self.stored(key) {
            Some(Read::Stored(v)) => Some(if host_error.is_some() {
                v.detail.as_ref().map_or(v.summary.fetched_at_ms, |d| {
                    d.fetched_at_ms.min(v.summary.fetched_at_ms)
                })
            } else {
                v.summary.fetched_at_ms
            }),
            Some(Read::Runs(r)) => r.synced_at_ms,
            _ => None,
        };
        let note = match at {
            Some(at) => format!(
                "Refresh failed · showing preview data from {}.",
                ago(ctx.now_ms, at)
            ),
            None => "Refresh failed · preview data age not known.".to_owned(),
        };
        let t = ctx.theme;
        let mut lines = padded(&Line::styled(note, t.warn), cols);
        lines.extend(padded(
            &Line::styled(format!("{} {}", t.icons.bad, clean(why)), t.alert),
            cols,
        ));
        lines
    }

    /// Keep a refresh warning above the scrolling content. A frame
    /// copies only the content rows on screen, as it does without one.
    /// The foot stays in the last row, under it.
    fn draw(
        &self,
        frame: &mut Frame,
        mut area: Rect,
        sheet: &Sheet,
        key: Option<&Key>,
        ctx: &Ctx<'_>,
    ) {
        let Sheet {
            rows,
            text_at,
            foot,
        } = sheet;
        let mut text_at = *text_at;
        let pane = area;
        if let Some(foot) = foot.as_ref().filter(|_| area.height > 1) {
            let last = Rect {
                y: area.bottom() - 1,
                height: 1,
                ..area
            };
            frame.render_widget(crate::components::text::Row(foot.clone()), last);
            area.height -= 1;
        }
        if let Some(key) = key {
            let mut warning = self.refresh_warning(key, ctx, usize::from(area.width));
            // Keep one content row when there is room for both.
            let room = if area.height > 1 {
                area.height - 1
            } else {
                area.height
            };
            warning.truncate(usize::from(room));
            let height = warning.len() as u16;
            if height > 0 {
                frame.render_widget(Paragraph::new(warning), Rect { height, ..area });
                area.y += height;
                area.height -= height;
            }
        }
        let mut parts: Vec<&Rows> = rows.iter().collect();
        // Below the rows, with room to spare, a blank row sets the text
        // apart from the facts; on a short pane the text has that row.
        let blank = Rc::new(vec![Line::raw("")]);
        if foot.is_some() && area.height >= BELOW_LEAST {
            let mut at = 0;
            let facts = rows.iter().take_while(|p| {
                at += p.len();
                at <= text_at
            });
            let facts = facts.count();
            if facts < parts.len() {
                parts.insert(facts, &blank);
                text_at += 1;
            }
        }
        let height = usize::from(area.height);
        let len: usize = parts.iter().map(|p| p.len()).sum();
        let u = |n: usize| u16::try_from(n).unwrap_or(u16::MAX);
        let max = u(len.saturating_sub(height));
        let shape = Shape {
            cols: area.width,
            text_at: u(text_at.min(len)),
            len: u(len),
        };
        self.last.set((shape, max));
        let from = self.scroll_in.get();
        let top = shape.row_of(self.scroll.get(), from).min(max);
        // Another width leaves the place as it was: back at the first
        // width the pane shows the same rows again (#642).
        if from.cols == shape.cols || from.len == 0 || self.scroll.get() == 0 {
            self.scroll.set(top);
            self.scroll_in.set(shape);
        }
        // More rows follow: one mark at the pane's edge, where no text is:
        // the end of the foot's row, of the rule above the pane, or of the
        // rule beside it.
        if top < max {
            let below = Cols::of(area.width).two();
            let at = match (foot.is_some(), below) {
                (true, _) => Some((area.right() - 1, area.bottom())),
                (false, true) => pane.y.checked_sub(1).map(|y| (pane.right() - 1, y)),
                (false, false) => pane.x.checked_sub(1).map(|x| (x, pane.bottom() - 1)),
            };
            let t = ctx.theme;
            if let Some(cell) = at.and_then(|at| frame.buffer_mut().cell_mut(at)) {
                cell.set_symbol(t.icons.more).set_style(t.faint);
            }
        }
        let shown: Vec<Line> = parts
            .iter()
            .flat_map(|p| p.iter())
            .skip(usize::from(top))
            .take(height)
            .cloned()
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
        let cols = Cols::of(area.width);
        let mut out = Parts::default();
        let read = self.stored(&key);
        if cols.two() {
            let mut top = Top {
                title: Some(row.title.clone()),
                lines: ref_line(row, ctx, cols.whole),
                ..Top::default()
            };
            top.lines.push(Line::raw(""));
            self.pr_below(&mut out, top, row, read, &key, ctx, cols, "CI");
        } else {
            out.extend(head(row, ctx, cols.whole));
            self.pr_part(&mut out, row, read, &key, ctx, cols, "CI");
        }
        self.draw(frame, area, &out.finish(), Some(&key), ctx);
    }

    /// The top block's title: its own, else the read's; a commit's is
    /// always the read's.
    fn title_of(top: &mut Top, read: Option<&Read>) -> Option<Title> {
        let late = |text: &String| Title {
            text: text.clone(),
            late: true,
        };
        match read {
            Some(Read::Runs(r)) if r.headline.is_some() => r.headline.as_ref().map(late),
            _ => top
                .title
                .take()
                .map(|text| Title { text, late: false })
                .or_else(|| match read {
                    Some(Read::Stored(v)) => Some(late(&v.summary.title)),
                    _ => None,
                }),
        }
    }

    /// The row's size under the top block's facts until the PR is read.
    fn top_size(top: &Top, read: Option<&Read>, cols: usize, t: &Theme) -> Vec<Line<'static>> {
        top.size
            .filter(|_| !matches!(read, Some(Read::Stored(_))))
            .map_or_else(Vec::new, |size| {
                fact("Size", size_spans(size, top.size_later, t), cols, t)
            })
    }

    /// The top block's lines: its title (else the read's), its lines,
    /// and the row's size until the PR is read.
    fn top_lines(
        &self,
        mut top: Top,
        read: Option<&Read>,
        cols: usize,
        ctx: &Ctx<'_>,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let mut lines = match Self::title_of(&mut top, read) {
            Some(title) => title_rows(&title.text, cols, t.title),
            None => vec![Line::raw("")],
        };
        let size = Self::top_size(&top, read, cols, t);
        lines.extend(top.lines);
        lines.extend(size);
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
        let cols = Cols::of(area.width);
        let read = self.stored(&key);
        top.title.get_or_insert_with(|| row.title.clone());
        let mut out = Parts::default();
        if cols.two() {
            self.pr_below(&mut out, top, row, read, &key, ctx, cols, "CI");
        } else {
            out.extend(self.top_lines(top, read, cols.whole, ctx));
            out.push(Line::raw(""));
            self.pr_part(&mut out, row, read, &key, ctx, cols, "CI");
        }
        self.draw(frame, area, &out.finish(), Some(&key), ctx);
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
        let cols = Cols::of(area.width);
        let read = key.and_then(|k| self.stored(k));
        if let Some(key) = key {
            self.drawn(key, ctx.now_ms);
        }
        let mut out = Parts::default();
        // The row is an event or a landing: the PR's own CI is its
        // head's, not the row's (NEX-340).
        match (key, read) {
            (Some(key), Some(Read::Stored(v))) if cols.two() => {
                let v = v.as_ref();
                self.pr_below(&mut out, top, &v.summary, read, key, ctx, cols, "PR CI");
            }
            _ if cols.two() => {
                let mut top = top;
                let mut right = key.map_or_else(Vec::new, |k| self.key_lines(k, read, ctx, cols));
                // Where the PR's own size is once it is read.
                if matches!(key, Some(Key::Number(_))) {
                    right.extend(Self::top_size(&top, read, cols.fact, ctx.theme));
                    top.size = None;
                }
                self.facts_below(&mut out, top, right, read, ctx, cols);
                if let Some(age) = runs_age(read, ctx.now_ms) {
                    out.foot(&age, "", cols.whole, ctx.theme);
                }
            }
            _ => {
                out.extend(self.top_lines(top, read, cols.whole, ctx));
                if let Some(key) = key {
                    out.push(Line::raw(""));
                    match read {
                        Some(Read::Stored(v)) => {
                            let v = v.as_ref();
                            self.pr_part(&mut out, &v.summary, read, key, ctx, cols, "PR CI");
                        }
                        _ => out.extend(self.key_lines(key, read, ctx, cols)),
                    }
                }
            }
        }
        self.draw(frame, area, &out.finish(), key, ctx);
    }

    /// Draw `top` alone, `age` in the last row of a pane below the rows.
    fn render_aged(&self, frame: &mut Frame, area: Rect, top: Top, age: &str, ctx: &Ctx<'_>) {
        let cols = Cols::of(area.width);
        if !cols.two() {
            return self.render_top(frame, area, top, None, ctx);
        }
        let mut out = Parts::default();
        self.facts_below(&mut out, top, Vec::new(), None, ctx, cols);
        out.foot(age, "", cols.whole, ctx.theme);
        self.draw(frame, area, &out.finish(), None, ctx);
    }

    /// What a key with no stored PR shows under the top block: its
    /// commit, why it cannot be read, or that it is being read. Below the
    /// rows the age of a commit's runs is the foot.
    fn key_lines(
        &self,
        key: &Key,
        read: Option<&Read>,
        ctx: &Ctx<'_>,
        widths: Cols,
    ) -> Vec<Line<'static>> {
        let t = ctx.theme;
        let (cols, two) = (widths.fact, widths.two());
        let failed = |what: &str, why: &str| super::form::pane_failed(what, why, cols, t);
        match (key, read) {
            (Key::Commit { .. }, _) => {
                let mut lines = self.commit_part(key, read, ctx, cols);
                if let Some(age) = runs_age(read, ctx.now_ms).filter(|_| !two) {
                    lines.extend(padded(&Line::styled(age, t.faint), cols));
                }
                lines
            }
            (_, Some(Read::Failed(why))) => failed("the cache", why),
            (_, Some(Read::HostFailed(why))) => failed("the PR from GitHub", why),
            // Not read yet, or not in the cache: the host read follows
            // after the dwell.
            _ => vec![Line::styled(self.wait_label(key, "the PR", ctx), t.muted)],
        }
    }

    /// Draw `top`, how old it is (`age`), then `text` under its head
    /// (`more`: what follows its name), in `area`: the issues view, which
    /// reads its own text (#642).
    pub fn render_text(
        &self,
        frame: &mut Frame,
        area: Rect,
        top: Top,
        (age, more): (String, String),
        text: Rows,
        ctx: &Ctx<'_>,
    ) {
        let t = ctx.theme;
        let cols = Cols::of(area.width);
        let mut out = Parts::default();
        if cols.two() {
            self.facts_below(&mut out, top, Vec::new(), None, ctx, cols);
            out.foot(&age, &more, cols.whole, t);
            out.text();
        } else {
            out.extend(self.top_lines(top, None, cols.whole, ctx));
            out.extend(padded(&Line::styled(age, t.muted), cols.whole));
            out.push(Line::raw(""));
            out.text();
            out.push(section_head("DESCRIPTION", &more, cols.whole, t));
        }
        out.share(text);
        self.draw(frame, area, &out.finish(), None, ctx);
    }

    /// The top block below the rows (#642), without a PR: the title and
    /// the ref in one row when they fit, then the facts in two columns,
    /// `right` in the second when it holds any.
    fn facts_below(
        &self,
        out: &mut Parts,
        mut top: Top,
        right: Vec<Line<'static>>,
        read: Option<&Read>,
        ctx: &Ctx<'_>,
        cols: Cols,
    ) {
        let title = Self::title_of(&mut top, read);
        let size = Self::top_size(&top, read, cols.fact, ctx.theme);
        let (refs, mut left) = top.ref_and_facts();
        left.extend(size);
        let (left, right) = if right.is_empty() {
            halves(left)
        } else {
            (left, right)
        };
        out.extend(title_row(title, refs, cols.whole, ctx.theme));
        out.extend(columns(left, right, cols.fact));
    }

    /// The top block and PR `row` below the rows (#642): what the row
    /// says at the left, CI, the checks to look at, the merge state and
    /// review at the right, so CI has one place in every view; the size
    /// and the labels where the column is shorter. A long merge state, and
    /// each one for a row that says nothing of its own (the list's), comes
    /// first, at the whole width (NEX-449). Then the description; how old
    /// the data is stays in the last row.
    #[allow(clippy::too_many_arguments)]
    fn pr_below(
        &self,
        out: &mut Parts,
        mut top: Top,
        row: &PrSummary,
        read: Option<&Read>,
        key: &Key,
        ctx: &Ctx<'_>,
        cols: Cols,
        ci_label: &str,
    ) {
        let t = ctx.theme;
        let title = Self::title_of(&mut top, read);
        let (refs, mut left) = top.ref_and_facts();
        let PrFacts {
            ci: mut right,
            checks,
            review,
            merge,
            size,
        } = self.pr_facts(row, read, ctx, cols, ci_label);
        let in_column = merge_rows(merge.clone(), cols.fact, t);
        out.extend(title_row(title, refs, cols.whole, t));
        right.extend(checks);
        // Merge above Review; at the whole width under the title, before
        // every fact, when its column would make the facts higher, and
        // for the list's rows, which say nothing at the left: no long
        // block puts it under the last row (NEX-449).
        let high = left.len().max(right.len() + review.len());
        let own = !left.is_empty();
        if !own || (in_column.len() > 1 && right.len() + in_column.len() + review.len() > high) {
            out.extend(merge_rows(merge, cols.whole, t));
        } else {
            right.extend(in_column);
        }
        if own {
            right.extend(review);
        } else {
            left = std::mem::take(&mut right);
            // Review beside CI; under it when that takes fewer rows.
            let beside = left.len().max(review.len() + size.len());
            if (left.len() + review.len()).max(size.len()) < beside {
                left.extend(review);
            } else {
                right = review;
            }
        }
        add_to_shorter(&mut left, &mut right, size);
        out.extend(columns(left, right, cols.fact));
        let (more, text) = self.description(row, read, key, ctx, cols.whole);
        out.foot(&age_words(row, read, ctx.now_ms), &more, cols.whole, t);
        out.text();
        out.share(text);
    }

    /// The wait label for `key`'s read: its own clock (NEX-255).
    fn wait_label(&self, key: &Key, what: &str, ctx: &Ctx<'_>) -> String {
        if self.waiting.borrow().as_ref() != Some(key) {
            self.wait.end();
            self.waiting.replace(Some(key.clone()));
        }
        // Nothing is read now (#774): the banner has the key.
        super::form::waiting_part(&self.wait, what, ctx)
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
            Some(Read::Runs(r)) => {
                let note = if r.landed_at_ms.is_none() {
                    "Not in stored default-branch history."
                } else {
                    "Only its first line is stored."
                };
                out.extend(padded(&Line::styled(note, t.muted), cols));
                if r.headline.is_none() {
                    out.extend(fact(
                        "Message",
                        vec![Span::styled("not cached", t.muted)],
                        cols,
                        t,
                    ));
                }
                out.push(Line::raw(""));
                r
            }
            Some(Read::Failed(why)) => {
                out.extend(super::form::pane_failed("the runs", why, cols, t));
                return out;
            }
            _ => {
                out.push(Line::styled(self.wait_label(key, "the runs", ctx), t.muted));
                return out;
            }
        };
        if let Some(tip) = &runs.ci_on {
            let short: String = tip.chars().take(7).collect();
            out.extend(fact(
                "CI from",
                vec![Span::styled(format!("push tip {}", clean(&short)), t.muted)],
                cols,
                t,
            ));
        }
        if runs.sync_failed {
            out.extend(padded(
                &Line::styled("Last sync failed · stored runs may be old.", t.warn),
                cols,
            ));
        }
        let words = super::landed::checks_words(&runs.failed_checks)
            .or_else(|| (runs.names_not_read()).then(|| super::landed::NAMES_NOT_READ.to_owned()));
        if let Some(words) = words {
            out.extend(fact(
                "Checks",
                vec![Span::styled(format!("{} {words}", t.icons.bad), t.alert)],
                cols,
                t,
            ));
        }
        if runs.runs.is_empty() {
            let why = if runs.landed_at_ms.is_none() {
                "not known · no runs cached for this commit"
            } else {
                super::runs::RunsView::empty(runs, ctx.now_ms).trim()
            };
            out.extend(fact("Runs", vec![Span::styled(why, t.muted)], cols, t));
        } else if !runs.complete {
            out.extend(padded(
                &Line::styled("Stored runs only · list may be incomplete.", t.muted),
                cols,
            ));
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
                        "+{} not shown",
                        count(runs.replaced as u64, "older run", "older runs")
                    ),
                    t.faint,
                )],
                cols,
                t,
            ));
        }
        out
    }

    /// The PR's own part, as the list's preview shows it: merge (open
    /// PRs), CI (under `ci_label`) with the checks to look at, review,
    /// size, labels, how old, then the description.
    #[allow(clippy::too_many_arguments)]
    fn pr_part(
        &self,
        out: &mut Parts,
        row: &PrSummary,
        read: Option<&Read>,
        key: &Key,
        ctx: &Ctx<'_>,
        widths: Cols,
        ci_label: &str,
    ) {
        let t = ctx.theme;
        let cols = widths.whole;
        let facts = self.pr_facts(row, read, ctx, widths, ci_label);
        out.extend(merge_rows(facts.merge, widths.fact, t));
        out.extend(facts.ci);
        out.extend(facts.checks);
        out.extend(facts.review);
        out.extend(facts.size);
        let age = age_words(row, read, ctx.now_ms);
        out.extend(padded(&Line::styled(age, t.faint), cols));
        out.push(Line::raw(""));
        let (more, text) = self.description(row, read, key, ctx, cols);
        out.text();
        out.push(section_head("DESCRIPTION", &more, cols, t));
        out.share(text);
    }

    /// The PR's facts at `widths`, its CI under `ci_label`.
    fn pr_facts(
        &self,
        row: &PrSummary,
        read: Option<&Read>,
        ctx: &Ctx<'_>,
        widths: Cols,
        ci_label: &str,
    ) -> PrFacts {
        let t = ctx.theme;
        // The rows of a pane below the list are few (#642).
        let (cols, in_rows) = (widths.fact, !widths.two());
        let detail = detail_in(read);
        // The foot says the row's age (`age_words`).
        let age = ViewAge::new(ctx.now_ms, row.fetched_at_ms);
        let checks_now = current(row, detail);
        let sorted = checks_now.map(|d| (d, self.check_rows(d)));
        let sorted = sorted.as_ref().map(|(d, c)| (*d, c.as_slice()));
        let ci = fact(ci_label, self.ci(row, sorted, &age, ctx), cols, t);
        let checks = sorted.map_or_else(Vec::new, |(_, checks)| failing(checks, cols, in_rows, t));
        let review = fact("Review", review(row, detail, &age, ctx), cols, t);
        let merge = if row.state == PrState::Open {
            merge(row, detail, read.is_some(), &age, ctx)
        } else {
            Vec::new()
        };
        let mut size = fact("Size", size(row, detail, ctx), cols, t);
        if !row.labels.is_empty() {
            let names: Vec<String> = row.labels.iter().map(|l| clean(&l.name)).collect();
            size.extend(fact(
                "Labels",
                vec![Span::styled(names.join(" · "), t.muted)],
                cols,
                t,
            ));
        }
        PrFacts {
            ci,
            checks,
            review,
            merge,
            size,
        }
    }

    /// The CI line: the row's state, as the list shows it, with the
    /// counts of `checks`, a detail for that state (`checks::ci_spans`).
    fn ci(
        &self,
        row: &PrSummary,
        detail: Option<(&Detail, &[(Outcome, String)])>,
        age: &ViewAge,
        ctx: &Ctx<'_>,
    ) -> Vec<Span<'static>> {
        let t = ctx.theme;
        let Some(d) = &row.details else {
            let (g, s) = t.ci(None);
            return vec![
                Span::styled(g, s),
                // The PR view's words: why in brackets (NEX-285).
                Span::raw(" not known"),
                Span::styled(" (not read yet)", t.muted),
            ];
        };
        let state = match d.ci(ctx.now_ms) {
            CiNow::Known(state) => state,
            CiNow::Unknown(why) => {
                let (glyph, style) = t.ci(None);
                let mut spans = vec![
                    Span::styled(glyph, style),
                    Span::raw(format!(" not known ({})", why.words())),
                ];
                spans.extend(age.after(d.ci_at_ms, t));
                return spans;
            }
        };
        let outcomes: Vec<Outcome> =
            detail.map_or_else(Vec::new, |(_, c)| c.iter().map(|(o, _)| *o).collect());
        let (mut spans, at_ms) = checks::ci_spans(state, d, detail.map(|(d, _)| d), &outcomes, t);
        spans.extend(age.after(at_ms, t));
        spans
    }

    fn check_rows(&self, detail: &Detail) -> CheckRows {
        if let Some(rows) = self.checks.borrow().as_ref() {
            return rows.clone();
        }
        let rows: CheckRows = Rc::new(
            checks::newest_sorted(detail)
                .0
                .into_iter()
                .map(|(outcome, check)| (outcome, check.name.clone()))
                .collect(),
        );
        self.checks.replace(Some(rows.clone()));
        rows
    }

    /// The description, folded, as the PR view shows it, or why it does
    /// not show; before it, what its head says after its name.
    fn description(
        &self,
        row: &PrSummary,
        read: Option<&Read>,
        key: &Key,
        ctx: &Ctx<'_>,
        cols: usize,
    ) -> (String, Rows) {
        let t = ctx.theme;
        let none = |lines: Vec<Line<'static>>| (String::new(), Rc::new(lines));
        let view = match read {
            None => {
                return none(vec![Line::styled(
                    self.wait_label(key, "the description", ctx),
                    t.muted,
                )]);
            }
            Some(Read::Missing) => {
                let sync = (":sync", "syncs the current section");
                return none(super::form::pane_missing(sync, cols, t));
            }
            Some(Read::Failed(why) | Read::HostFailed(why)) => {
                return none(super::form::pane_failed("the cache", why, cols, t));
            }
            Some(Read::Stored(v)) => v,
            Some(Read::Runs(_)) => return none(Vec::new()),
        };
        let tasks = match view.doc.tasks {
            Some(tasks) => format!(" · {} of {} tasks done", tasks.done, tasks.total),
            None => String::new(),
        };
        if view.doc.lines.is_empty() {
            let line = Line::styled(" No description.", t.muted);
            return (tasks, Rc::new(vec![line]));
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
                let mut more = Vec::new();
                if shown.left > 0 {
                    more.push(format!(
                        "+{} not shown",
                        count(shown.left as u64, "line", "lines")
                    ));
                }
                if view.doc.has_folds() {
                    more.push("folded content not shown".to_owned());
                }
                rows.push(Line::styled(
                    format!(" {} {}", t.icons.ellipsis, more.join(" · ")),
                    t.muted,
                ));
            }
            let rows = Rc::new(rows);
            self.body
                .replace(Some((row.id.clone(), cols, t.stamp(), rows.clone())));
            rows
        });
        (tasks, rows)
    }
}

/// What the pane shows under a view's top block.
pub enum Below<'a> {
    /// The row's own PR, as the list's preview shows it (`render_row`).
    Row(&'a PrSummary),
    /// What a key names (`render_top`): a PR by number, a commit, or
    /// nothing more.
    Key(Option<Key>),
    /// Nothing more to read; how old the row's data is, for the last row
    /// of a pane below the rows (#642). Beside them the top block says it.
    Aged(String),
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
            Self::Aged(_) => Want {
                key: None,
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
    pub fn detail_of(&self, id: &PrId) -> Option<&gic_core::cache::PrDetailView> {
        self.preview.detail_of(id)
    }

    /// Every update: the preview takes only the answers it asked for.
    pub fn update(&mut self, event: &AppEvent) {
        self.preview.update(event);
    }

    /// New rows may have new stored detail for the same selection.
    /// Read it once after a frame, as Activity and Landed do.
    pub fn refresh(&mut self) {
        self.preview.refresh();
    }

    /// A manual sync permits one host retry, after the cache read.
    pub fn retry(&mut self) {
        self.preview.retry();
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

    /// Split `body` (`place`) and draw the selected row's pane: `top`
    /// builds its top block at the pane's widths. The rows' area.
    pub fn render(
        &self,
        frame: &mut Frame,
        body: Rect,
        top: impl FnOnce(Cols) -> Top,
        below: Below<'_>,
        ctx: &Ctx<'_>,
    ) -> Rect {
        let (list, area) = place(frame, body, ctx.theme);
        let top = top(Cols::of(area.width));
        match below {
            Below::Row(pr) => self.preview.render_row(frame, area, top, pr, ctx),
            Below::Key(key) => self.preview.render_top(frame, area, top, key.as_ref(), ctx),
            Below::Aged(age) => self.preview.render_aged(frame, area, top, &age, ctx),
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
    out.extend(title_rows(&row.title, cols, t.title));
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
    let author = super::text::author(row.author_login.as_deref(), row.author_kind, ctx.me);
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

/// A section head in muted capitals, as the PR view's (NEX-285); `more`:
/// what follows it, muted.
pub(crate) fn section_head(
    name: &'static str,
    more: &str,
    cols: usize,
    t: &Theme,
) -> Line<'static> {
    let used = 4 + name.len() + super::text::width(more);
    Line::from(vec![
        Span::styled(format!(" {} ", t.icons.rule.repeat(2)), t.rule),
        Span::styled(name, t.head()),
        Span::styled(more.to_owned(), t.muted),
        Span::styled(
            format!(" {}", t.icons.rule.repeat(cols.saturating_sub(used + 1))),
            t.rule,
        ),
    ])
}

impl Top {
    /// The ref line (`lines` up to the first blank row), and the facts.
    fn ref_and_facts(self) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
        let mut refs = self.lines;
        let at = refs.iter().position(|l| line_width(l) == 0);
        let mut facts = at.map_or_else(Vec::new, |at| refs.split_off(at));
        if !facts.is_empty() {
            facts.remove(0);
        }
        (refs, facts)
    }
}

/// `line` begins a fact: it does not go on with the one above, as the
/// wrapped rows and the empty labels of a `fact` do (the Triage tab's
/// labels are longer). `padded`'s lead is one cell.
fn starts(line: &Line<'_>) -> bool {
    line.spans
        .first()
        .is_none_or(|s| s.content.len() <= LABEL || !s.content.trim().is_empty())
}

/// One list of facts in two columns, the taller one as short as whole
/// facts allow, the left of two such. A blank row starts the second
/// column (a check's streaks).
fn halves(mut facts: Vec<Line<'static>>) -> (Vec<Line<'static>>, Vec<Line<'static>>) {
    if let Some(at) = facts.iter().position(|l| line_width(l) == 0) {
        let mut right = facts.split_off(at);
        right.remove(0);
        return (facts, right);
    }
    let len = facts.len();
    let at = (1..len)
        .filter(|&i| starts(&facts[i]))
        .chain([len])
        .rev()
        .min_by_key(|&at| at.max(len - at))
        .unwrap_or(len);
    let right = facts.split_off(at);
    (facts, right)
}

/// `left` and `right` beside each other, the second `cols` cells in.
fn columns(left: Vec<Line<'static>>, right: Vec<Line<'static>>, cols: usize) -> Vec<Line<'static>> {
    // A row holds two lines: each keeps its own style.
    fn spans(line: Line<'static>) -> impl Iterator<Item = Span<'static>> {
        let style = line.style;
        line.spans
            .into_iter()
            .map(move |s| Span::styled(s.content, style.patch(s.style)))
    }
    let rows = left.len().max(right.len());
    let (mut left, mut right) = (left.into_iter(), right.into_iter());
    (0..rows)
        .map(|_| {
            let l = left.next().unwrap_or_default();
            let Some(r) = right.next() else {
                return l;
            };
            let gap = cols.saturating_sub(line_width(&l));
            let mut out: Vec<Span<'static>> = spans(l).collect();
            out.push(Span::raw(" ".repeat(gap)));
            out.extend(spans(r));
            Line::from(out)
        })
        .collect()
}

/// `lines` under the shorter of the two columns, the left of two equal
/// ones.
fn add_to_shorter(
    left: &mut Vec<Line<'static>>,
    right: &mut Vec<Line<'static>>,
    lines: Vec<Line<'static>>,
) {
    if left.len() > right.len() {
        right.extend(lines);
    } else {
        left.extend(lines);
    }
}

/// A pane's title.
struct Title {
    text: String,
    /// It came with the read, after the frames that drew the pane
    /// without it.
    late: bool,
}

/// The title, and the ref line after it when the row has room for both.
/// Until a title is known the ref has that row alone, and one that comes
/// late takes only the room beside the ref, cut: no fact moves.
fn title_row(
    title: Option<Title>,
    refs: Vec<Line<'static>>,
    cols: usize,
    t: &Theme,
) -> Vec<Line<'static>> {
    let Some(title) = title else {
        return refs;
    };
    let text = clean(&title.text);
    let whole = title_rows(&title.text, cols, t.title);
    let Some((r, rest)) = refs.split_first() else {
        return if title.late { refs } else { whole };
    };
    // A ref of more than one row was there first.
    if title.late && !rest.is_empty() {
        return refs;
    }
    let room = cols.saturating_sub(line_width(r) + 2);
    if let [line] = whole.as_slice()
        && line_width(line) <= room
    {
        let at = line_width(line) + 2;
        let rest = rest.to_vec();
        return columns(whole, vec![r.clone()], at)
            .into_iter()
            .chain(rest)
            .collect();
    }
    if !title.late {
        return whole.into_iter().chain(refs).collect();
    }
    if room < LATE_LEAST {
        return refs;
    }
    let text = super::text::fit(&text, room - 1, t.icons.ellipsis);
    let line = Line::from(vec![Span::raw(" "), Span::styled(text, t.title)]);
    columns(vec![line], refs, room + 2)
}

/// `updated 12m ago · 3 comments · data from 2m ago`; the detail
/// (checks, threads) can be older than the row.
fn age_words(row: &PrSummary, read: Option<&Read>, now: i64) -> String {
    let data = ago(now, row.fetched_at_ms);
    let older = detail_in(read)
        .map(|d| ago(now, d.fetched_at_ms))
        .filter(|d| *d != data)
        .map_or(String::new(), |d| format!(" · detail from {d}"));
    format!(
        "updated {} · {} · data from {data}{older}",
        ago(now, row.updated_at_ms),
        count(row.comments_count, "comment", "comments"),
    )
}

/// How old a commit's stored runs are.
fn runs_age(read: Option<&Read>, now: i64) -> Option<String> {
    match read {
        Some(Read::Runs(r)) => Some(match r.synced_at_ms {
            Some(at) => format!("runs from {}", ago(now, at)),
            None => "runs age not known".to_owned(),
        }),
        _ => None,
    }
}

fn detail_in(read: Option<&Read>) -> Option<&Detail> {
    match read {
        Some(Read::Stored(v)) => v.detail.as_deref(),
        _ => None,
    }
}

/// `line` wrapped at `cols` (`wrap_fact`), each row one cell in from the
/// edge.
pub(crate) fn padded(line: &Line<'_>, cols: usize) -> Vec<Line<'static>> {
    let mut rows = wrap_fact(line, cols.saturating_sub(1));
    for row in &mut rows {
        row.spans.insert(0, Span::raw(" "));
    }
    rows
}

/// The first `most` rows of host text, as `padded`, and whether more
/// follow (`wrap_line_to`).
pub(crate) fn padded_to(line: &Line<'_>, cols: usize, most: usize) -> (Vec<Line<'static>>, bool) {
    let (mut rows, more) = wrap_line_to(line, cols.saturating_sub(1), most);
    for row in &mut rows {
        row.spans.insert(0, Span::raw(" "));
    }
    (rows, more)
}

/// `parts` joined with ` · ` as one `fact`'s value (#983): each part after
/// the first stays on one row up to its brackets, and the separator moves
/// with it, as the PR view's rows break.
pub(crate) fn joined(parts: Vec<Vec<Span<'static>>>) -> Vec<Span<'static>> {
    let mut out = Vec::new();
    for (i, part) in parts.into_iter().enumerate() {
        if i == 0 {
            out.extend(part);
            continue;
        }
        let text: String = part.iter().map(|s| s.content.as_ref()).collect();
        let style = part.first().map(|s| s.style).unwrap_or_default();
        let (phrase, rest) = text.split_at(text.find(" (").unwrap_or(text.len()));
        let phrase = phrase.replace(' ', GLUE);
        out.push(Span::styled(format!(" ·{GLUE}{phrase}{rest}"), style));
    }
    out
}

/// The cells a `fact`'s value has on one row of `cols`.
pub(crate) fn fact_room(cols: usize) -> usize {
    cols.saturating_sub(LABEL + 1)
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
    wrap_fact(&line, cols.saturating_sub(lead))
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

/// The detail, when its checks are for the row's head and the state the
/// row shows (review of #314): else its counts would qualify another
/// state. The state is the one stored with the checks; a detail stored
/// before gic kept it must be at least as new as the row's CI. Each sync
/// moves that time, so the time alone hid the checks 30 s after a
/// prefetch. An unknown head is not the same head.
pub(crate) fn current<'a>(row: &PrSummary, detail: Option<&'a Detail>) -> Option<&'a Detail> {
    let r = row.details.as_ref()?;
    let d = detail?;
    let same = r.head_sha.is_some() && d.head_sha == r.head_sha;
    let state = match d.ci_state {
        Some(s) => s == r.ci_state,
        None => d.checks_at_ms >= r.ci_at_ms,
    };
    (same && state).then_some(d)
}

/// The checks that need a look (`Outcome::needs_look`) by name, at
/// most `CHECKS_SHOWN`, the rest counted. A cancelled one can be why CI
/// fails (NEX-303). `in_rows`: each in its own row, else one after
/// another.
fn failing(
    checks: &[(Outcome, String)],
    cols: usize,
    in_rows: bool,
    t: &Theme,
) -> Vec<Line<'static>> {
    let worth: Vec<_> = checks.iter().filter(|(o, _)| o.needs_look()).collect();
    let mut named: Vec<Vec<Span<'static>>> = worth
        .iter()
        .take(CHECKS_SHOWN)
        .map(|(o, name)| {
            let (glyph, style) = checks::mark(*o, t);
            vec![
                Span::styled(glyph, style),
                Span::styled(format!(" {}", clean(name)), t.muted),
            ]
        })
        .collect();
    if worth.len() > CHECKS_SHOWN {
        let more = (worth.len() - CHECKS_SHOWN) as u64;
        let more = count(more, "more check", "more checks");
        named.push(vec![Span::styled(format!("+{more} not shown"), t.faint)]);
    }
    if !in_rows && !named.is_empty() {
        let between = Span::styled(" · ", t.faint);
        named = vec![named.join(&between)];
    }
    named
        .into_iter()
        .flat_map(|spans| fact("", spans, cols, t))
        .collect()
}

/// The review line, in the PR view's words.
fn review(
    row: &PrSummary,
    detail: Option<&Detail>,
    age: &ViewAge,
    ctx: &Ctx<'_>,
) -> Vec<Span<'static>> {
    let t = ctx.theme;
    let now_review = row
        .details
        .as_ref()
        .map_or(ReviewNow::Unknown, |d| d.review_now());
    let (g, s) = t.review(now_review);
    let opinions = row.details.as_ref().and_then(|d| d.opinions);
    let words = match now_review {
        ReviewNow::Decision(d) => format!("{}{}", review_word(d), by_kind(opinions)),
        ReviewNow::NoDecision(o) => format!(
            "{}{}",
            no_decision(row, detail, o, ctx.me),
            by_kind(Some(o))
        ),
        ReviewNow::Unknown => "not known (not read yet)".to_owned(),
    };
    let mut spans = vec![Span::styled(g, s), Span::raw(format!(" {words}"))];
    let asked = now_review == ReviewNow::Decision(gic_proto::ReviewDecision::ChangesRequested);
    let after = gic_core::checked::after_request(row, detail);
    if let Some(after) = after.filter(|_| row.state == gic_proto::PrState::Open && asked) {
        spans.push(Span::styled(format!(" · {}", after.words()), t.muted));
    }
    // The decision's own read, as the PR view's Review line.
    if let (true, Some(d)) = (now_review != ReviewNow::Unknown, &row.details) {
        spans.extend(age.after(d.fetched_at_ms, t));
    }
    if let Some(d) = detail.filter(|d| !d.requested_reviewers.is_empty()) {
        let names: Vec<String> = (d.requested_reviewers.iter())
            .map(|n| super::text::author(Some(n), gic_proto::AuthorKind::Unknown, ctx.me))
            .collect();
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
    age: &ViewAge,
    ctx: &Ctx<'_>,
) -> Vec<Span<'static>> {
    let t = ctx.theme;
    if !answered {
        return vec![
            Span::styled(t.icons.unknown, t.muted),
            Span::styled(" reading the cache", t.muted),
        ];
    }
    let (verdict, blockers) = gic_core::merge::of(row, detail);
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
        spans.extend(age.after(d.fetched_at_ms, t));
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

#[cfg(test)]
mod tests {
    //! The pane builds its lines in parts, shares the description's
    //! cached rows and copies only the rows on screen (review of #433).
    //! Each test changes one thing the pane shows and checks that it then
    //! draws what a new pane draws: nothing stale.
    use super::*;
    use crate::components::Links;
    use gic_core::cache::PrDetailsView;
    use gic_core::config::IconSet;
    use gic_proto::{CiState, ReviewDecision};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    const NOW: i64 = 1_790_000_000_000;
    const MIN: i64 = 60_000;

    fn summary(number: u64) -> PrSummary {
        let host = gic_proto::Host::github_com();
        PrSummary {
            id: PrId {
                host: host.clone(),
                repo_db_id: 1,
                number,
            },
            pr_ref: gic_proto::PrRef {
                host,
                full_name: "o/r".into(),
                number,
            },
            title: format!("Title of {number}"),
            author_login: Some("ann".into()),
            author_kind: gic_proto::AuthorKind::User,
            author_association: None,
            state: PrState::Open,
            is_draft: false,
            labels: vec![],
            labels_whole: true,
            comments_count: 2,
            // Every age 30 min and 10 s old: a second more changes none.
            created_at_ms: NOW - 30 * MIN - 10_000,
            updated_at_ms: NOW - 30 * MIN - 10_000,
            fetched_at_ms: NOW - 30 * MIN - 10_000,
            details: Some(details()),
            seen_ms: None,
        }
    }

    fn details() -> PrDetailsView {
        PrDetailsView {
            runs: None,
            stack: None,
            read_by_viewer: None,
            base_ref: None,
            head_ref: None,
            my_review: None,
            review_decision: Some(ReviewDecision::ReviewRequired),
            ci_state: Some(CiState::Success),
            head_sha: Some("a".repeat(40)),
            fetched_at_ms: NOW - 30 * MIN - 10_000,
            ci_known: true,
            ci_at_ms: NOW - 30 * MIN - 10_000,
            waiting: None,
            waiting_not_known: None,
            asked_at_ms: None,
            since: None,
            links: None,
            head_at_ms: Some(NOW - 30 * MIN - 10_000),
            retention: Default::default(),
            review_known: true,
            opinions: None,
            size: Some(Size {
                additions: 8,
                deletions: 5,
                changed_files: 2,
            }),
            mergeable: None,
            areas: None,
            auto_merge: None,
        }
    }

    fn view(row: &PrSummary, body: &str) -> Box<PrPreview> {
        Box::new(
            gic_core::cache::PrView {
                drift: None,
                standing: None,
                summary: row.clone(),
                body: body.into(),
                doc: Arc::new(gic_core::markdown::Doc::parse(body)),
                code: Default::default(),
                node_id: "PR_1".into(),
                detail: None,
                since_review: None,
                landing: None,
                files: None,
                overlap: None,
                checked: None,
                main_ci_time: None,
                review_wait: None,
            }
            .into(),
        )
    }

    /// A long description: more rows than the pane.
    fn long_body() -> String {
        (0..40)
            .map(|i| format!("line {i} of the description"))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// A pane that asked for `row` and got `body` as its answer.
    fn answered(row: &PrSummary, body: &str) -> Preview {
        let mut p = Preview::default();
        p.wants(Some(Key::Id(row.id.clone())), row.fetched_at_ms);
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(view(row, body)),
        });
        p
    }

    fn theme() -> Theme {
        Theme::new(IconSet::Unicode, false)
    }

    /// What the pane draws in `size`.
    fn screen(size: (u16, u16), t: &Theme, now_ms: i64, draw: impl Fn(&mut Frame, &Ctx)) -> String {
        let mut term = Terminal::new(TestBackend::new(size.0, size.1)).unwrap();
        let links = Links::default();
        let selection = Cell::new(None);
        let ctx = Ctx {
            me: None,
            theme: t,
            now_ms,
            account: None,
            narrow: false,
            links: &links,
            blocked: None,
            selection: &selection,
            follows: None,
        };
        term.draw(|f| draw(f, &ctx)).unwrap();
        term.backend().to_string()
    }

    /// The list's pane of `row`, at 60x30.
    fn list(p: &Preview, row: &PrSummary, t: &Theme, now_ms: i64) -> String {
        screen((60, 30), t, now_ms, |f, ctx| {
            p.render(f, f.area(), row, ctx)
        })
    }

    /// Equal content keeps the wrapped rows, even with a new read time.
    /// A changed body at the same time must replace them.
    #[test]
    fn unchanged_refresh_reuses_body_rows_and_changed_text_replaces_them() {
        let row = summary(1);
        let t = theme();
        let mut p = answered(&row, &long_body());
        list(&p, &row, &t, NOW);
        let before = p.body.borrow().as_ref().unwrap().3.clone();
        p.scroll(true);
        let mut refreshed = view(&row, &long_body());
        refreshed.summary.fetched_at_ms += 1;
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(refreshed),
        });
        list(&p, &row, &t, NOW);
        assert!(Rc::ptr_eq(&before, &p.body.borrow().as_ref().unwrap().3));
        assert_eq!(p.scroll.get(), 1);
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(view(&row, "Changed body.")),
        });
        let changed = list(&p, &row, &t, NOW);
        assert!(!Rc::ptr_eq(&before, &p.body.borrow().as_ref().unwrap().3));
        assert!(changed.contains("Changed body."), "{changed}");
        p.clear();
        assert!(p.body.borrow().is_none());
        assert!(p.checks.borrow().is_none());
    }

    fn checked_view(row: &PrSummary) -> Box<PrPreview> {
        use gic_core::cache::{CheckKind, CheckRecord};
        let mut v = view(row, "Text.");
        v.detail = Some(Arc::new(Detail {
            pending_review: None,
            asks: None,
            base_oid: None,
            ci_state: Some(Some(CiState::Success)),
            life: None,
            stack_layers: None,
            pr_updated_at_ms: None,
            fetched_at_ms: NOW,
            head_sha: row.details.as_ref().unwrap().head_sha.clone(),
            checks: (1..=2)
                .map(|i| CheckRecord {
                    app_id: None,
                    is_required: None,
                    key: format!("run:{i}"),
                    kind: CheckKind::Run,
                    name: "build".into(),
                    workflow: Some("CI".into()),
                    event: Some("push".into()),
                    status: Some("COMPLETED".into()),
                    conclusion: Some(if i == 1 { "FAILURE" } else { "SUCCESS" }.into()),
                    started_at_ms: None,
                    completed_at_ms: None,
                    url: None,
                    attempt: None,
                    description: None,
                })
                .collect(),
            checks_total: 2,
            check_medians: vec![],
            run_again: Vec::new(),
            events_known: true,
            merge: None,
            reviews: vec![],
            requested_reviewers: vec![],
            requested_total: 0,
            threads: vec![],
            threads_total: 0,
            thread_commits: Default::default(),
            merge_oid: None,
            checks_at_ms: NOW,
            opinions: None,
            conversation: None,
        }));
        v
    }

    /// Sorting depends on the check content and whether events are known.
    /// The head gate and the clock must still be evaluated on each frame.
    #[test]
    fn check_rows_reuse_content_and_invalidate_for_results_and_events() {
        let row = summary(1);
        let t = theme();
        let mut p = Preview::default();
        p.wants(Some(Key::Id(row.id.clone())), row.fetched_at_ms);
        let mut v = checked_view(&row);
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(v.clone()),
        });
        let first = list(&p, &row, &t, NOW);
        assert!(first.contains("1 passing"), "{first}");
        assert!(!first.contains("1 failing"), "{first}");
        let before = p.checks.borrow().as_ref().unwrap().clone();
        let older = list(&p, &row, &t, NOW + MIN);
        assert_ne!(first, older, "ages still advance");
        assert!(Rc::ptr_eq(&before, p.checks.borrow().as_ref().unwrap()));
        v.doc = Arc::new(gic_core::markdown::Doc::parse("New text."));
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(v.clone()),
        });
        list(&p, &row, &t, NOW);
        assert!(Rc::ptr_eq(&before, p.checks.borrow().as_ref().unwrap()));
        Arc::make_mut(v.detail.as_mut().unwrap()).checks[1].conclusion = Some("FAILURE".into());
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(v.clone()),
        });
        let failed = list(&p, &row, &t, NOW);
        assert!(failed.contains("1 failing"), "{failed}");
        assert!(!Rc::ptr_eq(&before, p.checks.borrow().as_ref().unwrap()));
        Arc::make_mut(v.detail.as_mut().unwrap()).events_known = false;
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(v),
        });
        let both = list(&p, &row, &t, NOW);
        assert!(both.contains("2 failing"), "{both}");
        let mut moved = row.clone();
        moved.details.as_mut().unwrap().head_sha = Some("b".repeat(40));
        let moved = list(&p, &moved, &t, NOW);
        assert!(!moved.contains("2 failing"), "{moved}");
        p.clear();
        assert!(p.checks.borrow().is_none());
    }

    /// A scroll moves the window over the same lines, across the shared
    /// description rows.
    #[test]
    fn a_scroll_moves_the_window() {
        let t = theme();
        let row = summary(1);
        let p = answered(&row, &long_body());
        let first = list(&p, &row, &t, NOW);
        assert_eq!(list(&p, &row, &t, NOW), first, "a frame draws the same");
        p.scroll(true);
        let scrolled = list(&p, &row, &t, NOW);
        let rows: Vec<&str> = first.lines().collect();
        assert_eq!(scrolled.lines().next(), rows.get(1).copied(), "{scrolled}");
        p.scroll(false);
        assert_eq!(list(&p, &row, &t, NOW), first);
    }

    /// After an answer, another row, a resize and a theme change, the
    /// pane draws what a new pane draws: the description's rows are
    /// shared, never kept for another answer, width or theme.
    #[test]
    fn an_answer_a_row_a_size_and_a_theme_show_at_once() {
        let t = theme();
        let row = summary(1);
        let mut p = answered(&row, "First answer.");
        assert!(list(&p, &row, &t, NOW).contains("First answer."));
        p.update(&Update::Preview {
            id: row.id.clone(),
            pr: Some(view(&row, "Second answer.")),
        });
        let after = list(&p, &row, &t, NOW);
        assert!(after.contains("Second answer."), "{after}");
        assert_eq!(
            after,
            list(&answered(&row, "Second answer."), &row, &t, NOW)
        );

        // Another row, not read yet.
        let other = summary(2);
        let drawn = list(&p, &other, &t, NOW);
        assert!(drawn.contains("Title of 2"), "{drawn}");
        assert_eq!(drawn, list(&Preview::default(), &other, &t, NOW));

        // A resize.
        let narrow = |p: &Preview| screen((44, 30), &t, NOW, |f, c| p.render(f, f.area(), &row, c));
        let fresh = answered(&row, &long_body());
        let p = answered(&row, &long_body());
        list(&p, &row, &t, NOW);
        assert_eq!(narrow(&p), narrow(&fresh));

        // A theme: the ascii set draws other glyphs.
        let ascii = Theme::new(IconSet::Ascii, false);
        let drawn = list(&p, &row, &ascii, NOW);
        assert_eq!(drawn, list(&fresh, &row, &ascii, NOW));
        assert_ne!(drawn, list(&fresh, &row, &t, NOW), "the sets differ");
    }

    /// A section refresh that changes the row's CI, review or size, at
    /// the same fetch time: the facts come from the row, the shared
    /// description stays.
    #[test]
    fn a_section_refresh_shows_at_once() {
        let t = theme();
        let row = summary(1);
        let p = answered(&row, "Text.");
        list(&p, &row, &t, NOW);
        let changes: [fn(&mut PrDetailsView); 3] = [
            |d| d.ci_state = Some(CiState::Failure),
            |d| d.review_decision = Some(ReviewDecision::Approved),
            |d| {
                d.size = Some(Size {
                    additions: 80,
                    deletions: 1,
                    changed_files: 9,
                });
            },
        ];
        for change in changes {
            let mut new = row.clone();
            change(new.details.as_mut().unwrap());
            let drawn = list(&p, &new, &t, NOW);
            assert_eq!(drawn, list(&answered(&row, "Text."), &new, &t, NOW));
            assert_ne!(drawn, list(&answered(&row, "Text."), &row, &t, NOW));
        }
    }

    /// All three entry points must keep the error above the scroll.
    #[test]
    fn refresh_warnings_stay_visible_while_each_preview_scrolls() {
        let row = summary(1);
        for icons in [IconSet::Unicode, IconSet::Ascii] {
            let t = Theme::new(icons, false);
            for kind in 0..3 {
                let mut p = answered(&row, &long_body());
                let draw = |p: &Preview, size| {
                    screen(size, &t, NOW, |f, ctx| match kind {
                        0 => p.render(f, f.area(), &row, ctx),
                        1 => p.render_row(f, f.area(), Top::default(), &row, ctx),
                        _ => p.render_top(
                            f,
                            f.area(),
                            Top::default(),
                            Some(&Key::Id(row.id.clone())),
                            ctx,
                        ),
                    })
                };
                draw(&p, (80, 12));
                p.scroll.set(20);
                let before = draw(&p, (80, 12));
                p.update(&Update::PreviewFailed {
                    id: row.id.clone(),
                    message: "refresh error\u{1b}[2J".into(),
                });
                for size in [(80, 12), (28, 12)] {
                    let failed = draw(&p, size);
                    assert!(failed.contains("Refresh failed"), "{kind}: {failed}");
                    assert!(failed.contains("refresh error [2J"), "{kind}: {failed}");
                    assert!(!failed.contains('\u{1b}'));
                    assert_eq!(p.scroll.get(), 20);
                }
                // Navigation changes only the content, never the warning.
                p.scroll(true);
                assert!(draw(&p, (80, 12)).contains("Refresh failed"));
                p.scroll(false);
                p.update(&Update::Preview {
                    id: row.id.clone(),
                    pr: Some(view(&row, &long_body())),
                });
                assert_eq!(draw(&p, (80, 12)), before);
                // Select a text row, rather than a blank paragraph gap.
                let content = draw(&p, (28, 6));
                let offset = content.lines().position(|l| l.contains("line ")).unwrap();
                let kept = content.lines().nth(offset).unwrap().to_owned();
                let scroll = p.scroll.get() + u16::try_from(offset).unwrap();
                p.scroll.set(scroll);
                p.update(&Update::PreviewFailed {
                    id: row.id.clone(),
                    message: "upstream error ".repeat(100),
                });
                let short = draw(&p, (28, 6));
                assert!(short.contains("Refresh failed"), "{short}");
                assert_eq!(short.lines().last(), Some(kept.as_str()), "{short}");
                assert_eq!(p.scroll.get(), scroll);
            }
        }
    }

    /// Another account's rows: an answer for the same PR ID in the old
    /// cache does not stay (`clear`).
    #[test]
    fn a_clear_shows_no_old_answer() {
        let t = theme();
        let row = summary(1);
        let mut p = answered(&row, "Old account.");
        assert!(list(&p, &row, &t, NOW).contains("Old account."));
        p.clear();
        let drawn = list(&p, &row, &t, NOW);
        assert!(!drawn.contains("Old account."), "{drawn}");
        assert_eq!(drawn, list(&Preview::default(), &row, &t, NOW));
    }
    #[test]
    fn a_missing_cache_refresh_keeps_a_host_error_without_retrying() {
        let n = PrNumber {
            repo: "cli/cli".into(),
            number: 1,
        };
        let key = Key::Number(n.clone());
        let mut p = Preview::default();
        p.wants(Some(key.clone()), 0).unwrap();
        p.update(&Update::PreviewNumber {
            pr: n.clone(),
            view: None,
        });
        let t = theme();
        let draw = |p: &Preview, now| {
            screen((80, 30), &t, now, |f, ctx| {
                p.render_top(f, f.area(), Top::default(), Some(&key), ctx);
            })
        };
        draw(&p, NOW);
        draw(&p, NOW + 1000);
        assert!(matches!(
            p.wants(Some(key.clone()), 0),
            Some(Command::FetchPreview(_))
        ));
        p.update(&Update::PreviewNumberFailed {
            pr: n.clone(),
            message: "GitHub answered 502".into(),
            from_host: true,
        });
        for now in [NOW + 15_000, NOW + 30_000, NOW + 60_000] {
            p.refresh();
            assert!(matches!(
                p.wants(Some(key.clone()), 0),
                Some(Command::PreviewNumber(_))
            ));
            p.update(&Update::PreviewNumber {
                pr: n.clone(),
                view: None,
            });
            let shown = draw(&p, now);
            assert!(shown.contains("GitHub answered 502"), "{shown}");
            assert!(!shown.contains("Reading the PR"), "{shown}");
            assert!(p.wants(Some(key.clone()), 0).is_none());
            assert_eq!(p.next_frame_ms(&key, now), None);
        }
        // Only an explicit retry lifts the host guard. Read the cache
        // first; repeated frames and a second host failure do not loop.
        for _ in 0..2 {
            p.retry();
            assert!(matches!(
                p.wants(Some(key.clone()), 0),
                Some(Command::PreviewNumber(_))
            ));
            // A host answer can arrive while that cache read waits.
            p.update(&Update::PreviewNumberFailed {
                pr: n.clone(),
                message: "GitHub answered 502".into(),
                from_host: true,
            });
            assert!(p.wants(Some(key.clone()), 0).is_none());
            p.update(&Update::PreviewNumber {
                pr: n.clone(),
                view: None,
            });
            draw(&p, NOW + 60_000);
            assert!(matches!(
                p.wants(Some(key.clone()), 0),
                Some(Command::FetchPreview(_))
            ));
            assert!(p.wants(Some(key.clone()), 0).is_none());
            p.update(&Update::PreviewNumberFailed {
                pr: n.clone(),
                message: "GitHub answered 502".into(),
                from_host: true,
            });
        }
        // Another reader may have cached the PR. That recovery needs
        // no host fetch, even though the retry guard was lifted.
        p.retry();
        p.wants(Some(key.clone()), 0).unwrap();
        p.update(&Update::PreviewNumber {
            pr: n,
            view: Some(view(&summary(1), "Recovered description")),
        });
        let recovered = draw(&p, NOW + 60_000);
        assert!(recovered.contains("Recovered description"), "{recovered}");
        assert!(!recovered.contains("502"), "{recovered}");
        assert!(p.wants(Some(key), 0).is_none());
    }

    #[test]
    fn back_keeps_the_same_preview_scroll_and_other_rows_start_at_the_top() {
        let row = summary(1);
        let mut p = answered(&row, &long_body());
        list(&p, &row, &theme(), NOW);
        p.scroll.set(20);
        p.came_back();
        assert!(
            p.wants(Some(Key::Id(row.id.clone())), row.fetched_at_ms)
                .is_some()
        );
        assert_eq!(p.scroll.get(), 20);
        p.wants(Some(Key::Id(summary(2).id)), row.fetched_at_ms);
        assert_eq!(p.scroll.get(), 0);
        p.clear();
        assert_eq!(p.scroll.get(), 0);
    }
}
