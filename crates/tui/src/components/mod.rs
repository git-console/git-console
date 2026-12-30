//! Views and the parts they share.
//!
//! A component never calls another component. It returns an `Action`, and
//! `App::handle_action` acts on it. `render` takes `&self`, so it cannot start
//! work or wait for I/O.

pub mod activity;
mod checked;
mod checks;
pub mod ci;
pub mod ci_board;
mod columns;
pub mod command_bar;
pub mod compare;
pub mod completion;
pub mod diff;
mod doc;
pub mod doctor;
mod drift;
pub(crate) mod facets;
mod feed;
pub mod filter_line;
pub mod follow;
pub mod following;
pub(crate) mod form;
pub(crate) mod goto;
pub mod input;
pub mod issue;
pub mod issues;
pub mod landed;
mod line_card;
pub mod list_view;
pub mod log;
pub mod next;
pub mod overlap;
pub mod popup;
pub mod pr_detail;
pub mod pr_list;
pub(crate) mod prefetch;
pub(crate) mod preview;
mod rows;
pub mod runs;
pub mod scope_picker;
pub mod search;
pub mod shipped;
pub mod status;
mod tabs;
pub(crate) mod text;
pub mod triage;
mod waits;
pub mod xray;
pub mod xray_path;

use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;

use crate::action::Action;
use crate::event::AppEvent;
use crate::keys::{self, Entry};
use crate::theme::Theme;

/// What the palette says beside an action (NEX-257): a fact from stored
/// data, in the words and tone the view shows it in elsewhere ("merge ·
/// blocked: 1 required check failing").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionNote {
    pub text: String,
    pub tone: NoteTone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteTone {
    Good,
    Alert,
    Pending,
    /// A count, with no state to judge: no glyph.
    Plain,
}

/// A view's step in the breadcrumb (NEX-282, founder 2026-11-03): one
/// short noun, what it shows when the noun alone does not say it (`log
/// Tests`, `diff v2..v3`), and the PR it shows. The header puts the PR's
/// number before the noun (`#4812 checks`), unless the step before it
/// shows the same PR (`#4812 › diff`). The PR view's noun is empty: its
/// step is the number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Crumb {
    noun: String,
    what: Option<String>,
    pr: Option<ngt_proto::PrId>,
}

impl Crumb {
    pub fn new(noun: impl Into<String>) -> Self {
        Self {
            noun: noun.into(),
            what: None,
            pr: None,
        }
    }

    /// The step of a view that shows a PR.
    pub fn of_pr(noun: impl Into<String>, pr: &ngt_proto::PrId) -> Self {
        Self {
            pr: Some(pr.clone()),
            ..Self::new(noun)
        }
    }

    /// What the view shows, after the noun. Host text: clean it first.
    pub fn with(mut self, what: impl Into<String>) -> Self {
        self.what = Some(what.into());
        self
    }

    /// The steps' words, each after the one before it: a number or a
    /// `what` that the step before shows already is said once. The PR
    /// view's step keeps its number, so no step is empty: `#4812 checks
    /// › #4812` when `p` in the checks opens the PR (review of #385).
    pub fn words(steps: &[Crumb]) -> Vec<String> {
        steps
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let before = i.checked_sub(1).map(|p| &steps[p]);
                let pr =
                    c.pr.as_ref()
                        .filter(|pr| {
                            c.noun.is_empty() || before.is_none_or(|b| b.pr.as_ref() != Some(*pr))
                        })
                        .map(|pr| format!("#{}", pr.number));
                let what = c
                    .what
                    .clone()
                    .filter(|w| before.is_none_or(|b| b.what.as_ref() != Some(w)));
                [pr, Some(c.noun.clone()), what]
                    .into_iter()
                    .flatten()
                    .filter(|w| !w.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect()
    }
}

/// The palette's note for a merge key: the Merge line's verdict, from
/// the same `merge::of`. Nothing when it is not read or not known: the
/// palette never says more than the host did.
pub fn merge_note(
    pr: &ngt_core::cache::PrSummary,
    detail: Option<&ngt_core::cache::PrDetailView>,
) -> Option<ActionNote> {
    use ngt_core::merge::Verdict;
    let (verdict, blockers) = ngt_core::merge::of(pr, detail);
    let tone = match verdict {
        Verdict::Ready => NoteTone::Good,
        Verdict::Blocked => NoteTone::Alert,
        Verdict::InQueue(_) => NoteTone::Pending,
        Verdict::Unknown | Verdict::NotRead => return None,
    };
    Some(ActionNote {
        text: ngt_core::merge::words(&verdict, &blockers),
        tone,
    })
}

/// What the scope hides, by kind: how many, one, many.
pub(crate) type Hidden<'a> = (u64, &'a str, &'a str);

/// `3 repos, 12 events`; `None` when nothing is hidden.
fn hidden_words(hidden: &[Hidden<'_>]) -> Option<String> {
    let words: Vec<String> = hidden
        .iter()
        .filter(|(n, ..)| *n > 0)
        .map(|(n, one, many)| status::count(*n, one, many))
        .collect();
    (!words.is_empty()).then(|| words.join(", "))
}

/// What the scope hides of what a view reads in the session (NEX-321):
/// `3 repos, 12 events outside scope work`. `None` without a scope, or
/// when it hides nothing.
pub(crate) fn outside_scope(
    scope: &ngt_core::scope::Active,
    hidden: &[Hidden<'_>],
) -> Option<String> {
    let s = scope.scope()?;
    Some(format!(
        "{} outside scope {}",
        hidden_words(hidden)?,
        ngt_core::text::clean(s.label())
    ))
}

/// An empty feed's words when the scope hides repos (NEX-321) or rows
/// (NEX-320): what the view would say, then that; its key is
/// `form::SCOPE`. `all`: the scope hides every repo. `None` when it hides
/// nothing.
pub(crate) fn empty_in_scope(
    text: &str,
    scope: &ngt_core::scope::Active,
    hidden: &[Hidden<'_>],
    all: bool,
) -> Option<String> {
    let s = scope.scope()?;
    let label = ngt_core::text::clean(s.label());
    let words = hidden_words(hidden)?;
    Some(if all {
        format!("No repo of yours is in scope {label} ({words} outside it)")
    } else {
        format!(
            "{} · {words} outside scope {label}",
            text.trim_end_matches('.')
        )
    })
}

/// The scope's people and label terms that do not apply in a view
/// (NEX-320): `actor:lena does not apply here`. `None` when each applies.
pub(crate) fn not_here(
    scope: Option<&ngt_core::scope::Scope>,
    people: ngt_core::scope::People,
) -> Option<String> {
    not_in(scope, (people, HERE), false)
}

/// The rows a view's note is about: what they have, and where its terms
/// do not apply, in words and shorter.
type Place = (ngt_core::scope::People, (&'static str, &'static str));
const HERE: (&str, &str) = ("here", "here");

/// `actor:lena does not apply here`; `short`: `actor:lena not here`.
fn not_in(
    scope: Option<&ngt_core::scope::Scope>,
    (people, (place, at)): Place,
    short: bool,
) -> Option<String> {
    let (terms, n) = not_here_terms(scope, people)?;
    let does = if n == 1 { "does" } else { "do" };
    Some(if short {
        format!("{terms} not {at}")
    } else {
        format!("{terms} {does} not apply {place}")
    })
}

/// The terms that do not apply, at most two by name, and how many.
fn not_here_terms(
    scope: Option<&ngt_core::scope::Scope>,
    people: ngt_core::scope::People,
) -> Option<(String, usize)> {
    let terms = scope?.not_here(people);
    let n = terms.len();
    let said = match n {
        0 => return None,
        1 | 2 => terms.join(", "),
        n => format!("{} and {} more", terms[0], n - 1),
    };
    Some((ngt_core::text::clean(&said), n))
}

/// The window of `--since last` while the marks are held (`Feed::held`):
/// since the oldest mark, which is not the last look.
pub(crate) fn held_window(at_ms: i64, now_ms: i64) -> String {
    format!("since the last mark, {}", crate::format::ago(now_ms, at_ms))
}

/// The look's words, first after a feed's title (NEX-340), and whether
/// they say that something is new. `held`: the scope's people stop the
/// marks, so ngt does not know what the user saw nor when. `icon`: the
/// glyph that marks the new rows; `None` where they have the word `new`.
pub(crate) fn look_words(new: u64, held: bool, when: &str, icon: Option<&str>) -> (String, bool) {
    let icon = icon.map_or_else(String::new, |i| format!("{i} "));
    // No "new" mark beside 0 (NEX-278).
    let words = match (new, held) {
        (0, true) => "nothing new in the scope".to_owned(),
        (0, false) => format!("nothing new since you looked {when}"),
        (n, true) => format!("{icon}{n} new, or not seen without the scope"),
        (n, false) => format!("{icon}{n} new since you looked {when}"),
    };
    (words, new > 0)
}

/// The muted line under a view's rows: what the scope hides there, and
/// which of its terms do not apply there. `None` when there is neither.
/// The key stays whole in `cols`: the note gives way first, then the
/// text's end.
pub(crate) fn scope_line(
    pad: &str,
    hidden: Option<String>,
    scope: Option<&ngt_core::scope::Scope>,
    people: ngt_core::scope::People,
    cols: usize,
    t: &crate::theme::Theme,
) -> Option<ratatui::text::Line<'static>> {
    scope_line_of(pad, hidden, scope, &[(people, HERE)], cols, t)
}

/// `scope_line` of a view with rows of more than one kind: a note for
/// each kind that lacks a term's field.
pub(crate) fn scope_line_of(
    pad: &str,
    hidden: Option<String>,
    scope: Option<&ngt_core::scope::Scope>,
    places: &[Place],
    cols: usize,
    t: &crate::theme::Theme,
) -> Option<ratatui::text::Line<'static>> {
    use ratatui::text::Span;
    let (key, does) = form::SCOPE;
    let keys = text::width(" · ") + text::width(key) + 1 + text::width(does);
    let room = cols.saturating_sub(keys);
    let says = |short: bool| -> Option<String> {
        let notes = (places.iter()).filter_map(|place| not_in(scope, *place, short));
        let parts: Vec<String> = hidden.iter().cloned().chain(notes).collect();
        (!parts.is_empty()).then(|| format!("{pad}{}", parts.join(" · ")))
    };
    let mut said = says(false)?;
    if text::width(&said) > room {
        said = text::fit(&says(true)?, room, t.icons.ellipsis)
            .trim_end()
            .to_owned();
    }
    Some(ratatui::text::Line::from(vec![
        Span::styled(format!("{said} · "), t.muted),
        Span::styled(key, t.key),
        Span::styled(format!(" {does}"), t.muted),
    ]))
}

/// A fact for the large header's context block (NEX-253, NEX-291): a
/// label of at most 8 cells and its value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fact {
    pub label: &'static str,
    pub value: String,
    /// The view warns that this data is for an older head: the value
    /// is drawn in warn, as the view's own warning.
    pub warn: bool,
    /// What follows the value's first part is on the same screen too.
    pub rest_on_screen: bool,
}

impl Fact {
    pub fn new(label: &'static str, value: impl Into<String>) -> Self {
        Self {
            label,
            value: value.into(),
            warn: false,
            rest_on_screen: false,
        }
    }

    /// The parts after the first (`, `) are on the same screen too, in a
    /// tab, the view's header or its own line: where they do not fit, they
    /// go with no cut mark (founder, 2026-12-10).
    pub fn rest_on_screen(self) -> Self {
        Self {
            rest_on_screen: true,
            ..self
        }
    }

    /// The value in `max` cells (`text::fit_fact`).
    pub fn fitted(&self, max: usize, ellipsis: &str) -> String {
        let value = text::clean(&self.value);
        // Each shorter form of whole parts, the longest first.
        let mut shorter = std::iter::successors(Some(value.as_str()), |v| {
            v.rsplit_once(", ").map(|(first, _)| first)
        });
        if self.rest_on_screen
            && let Some(fits) = shorter.find(|v| text::width(v) <= max)
        {
            return fits.to_owned();
        }
        text::fit_fact(&value, max, ellipsis)
    }

    /// The value for an older head (NEX-291): `old head` after its first
    /// part, in warn. A cut drops the parts after it first, so the mark
    /// stays: `5, old head, +40 −12`.
    pub fn old_head(self, old: bool) -> Self {
        self.old(old.then_some("old head"))
    }

    /// The value for data of an older state (`old head`, `old base`,
    /// NEX-382): `mark` after its first part, in warn, as `old_head`.
    pub fn old(mut self, mark: Option<&str>) -> Self {
        if let Some(mark) = mark {
            self.value = match self.value.split_once(", ") {
                Some((first, rest)) => format!("{first}, {mark}, {rest}"),
                None => format!("{}, {mark}", self.value),
            };
            self.warn = true;
        }
        self
    }
}

/// What every view needs to draw: the theme and the time the frame shows.
/// Views never read the clock themselves, so frames are reproducible.
#[derive(Debug, Clone, Copy)]
pub struct Ctx<'a> {
    pub theme: &'a Theme,
    pub now_ms: i64,
    /// The viewer's login: "you" (NEX-441). `None`: not known yet.
    pub me: Option<&'a str>,
    /// The account, when a narrow header left it out: a view with a status
    /// line shows it there (NEX-55).
    pub account: Option<&'a str>,
    /// The header is narrow (below `WIDE_HEADER`): a status line uses its
    /// short words (NEX-157).
    pub narrow: bool,
    /// Why the session cannot reach the account, and what helps: the app
    /// says both, over every view (#774). Nothing is read now.
    pub blocked: Option<&'a form::Blocked>,
    /// Where the view drew refs that are links (NEX-84).
    pub links: &'a Links,
    /// Where the view drew its selected row (NEX-85).
    pub selection: &'a std::cell::Cell<Option<Rect>>,
    /// What is followed, once the session sent the whole set (NEX-438):
    /// the star of a row. `None`: not known, so no row says either way.
    pub follows: Option<&'a follow::Follows>,
}

impl Ctx<'_> {
    /// `label`, drawn somewhere in `area`, names `page`: the terminal
    /// shows it as a link (OSC 8). Only refs ngt builds, never host text.
    pub fn link(&self, area: Rect, label: String, page: ngt_core::web::Page) {
        self.links.0.borrow_mut().push(Link { area, label, page });
    }

    /// The selected row is row `index` of `area`, one line per row: with
    /// `[ui] cursor = "selection"` the terminal's cursor goes to its start
    /// (NEX-85). A row outside `area` is not drawn.
    pub fn select_row(&self, area: Rect, index: usize) {
        if let Ok(i) = u16::try_from(index)
            && i < area.height
        {
            self.selection.set(Some(Rect {
                y: area.y + i,
                height: 1,
                ..area
            }));
        }
    }
}

/// A ref a view drew, and the page it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub area: Rect,
    pub label: String,
    pub page: ngt_core::web::Page,
}

/// The links of one frame.
#[derive(Debug, Default)]
pub struct Links(std::cell::RefCell<Vec<Link>>);

impl Links {
    pub fn take(&self) -> Vec<Link> {
        self.0.take()
    }
}

/// Draw-time state (NEX-58): a view's viewport, scroll and largest
/// scroll are measured in `render(&self)`, kept in `Cell`s, and read by the
/// next key. Before the first frame they hold their defaults (for example
/// a largest scroll of `u16::MAX`), so a test that presses keys must draw
/// first, as the app does.
pub trait Component {
    /// The view's name in the `?` help, for example "PR list".
    fn name(&self) -> &'static str;

    /// This view's keys, in help order: the only source for dispatch, the
    /// `?` help and the header hints (NEX-44).
    fn keymap(&self) -> &'static [Entry] {
        &[]
    }

    /// Whether the view shows an author column (NEX-441): its `?`
    /// then says what the muted `b` after a bot's name is, under its keys.
    fn has_authors(&self) -> bool {
        false
    }

    /// A fact the palette shows beside entry `index` (NEX-257), from
    /// stored data only.
    fn note(&self, _index: usize) -> Option<ActionNote> {
        None
    }

    /// Show the rows `query` passes, as if typed after `/` (the
    /// palette's `@repo`, NEX-257). Views without a filter ignore it.
    fn filter_to(&mut self, _query: &str) -> Action {
        Action::None
    }

    /// The view shows what the user asked for outside `scope` (NEX-321):
    /// a `/` filter that names a repo outside it, or a PR opened by
    /// number. The top line then says `outside scope`.
    fn outside_scope(&self, _scope: &ngt_core::scope::Scope) -> bool {
        false
    }

    /// The rows the view shows under its `/` filter, per repo, before
    /// the scope: the scope picker counts any scope from it as the user
    /// types. `None` where the view does not count rows.
    fn scope_tally(&self) -> Option<ngt_core::scope::Tally> {
        None
    }

    /// Whether entry `index` does anything now (for example the section keys
    /// with one section). Unavailable entries fall through to global keys.
    fn available(&self, _index: usize) -> bool {
        true
    }

    /// Entry `index` is not `available`, but its key still runs: it says
    /// why it cannot act now (NEX-280). The header, the palette and `?`
    /// leave it out; a user who presses it anyway gets the message.
    fn answers(&self, _index: usize) -> bool {
        false
    }

    /// Entry `index` is not `available` on the row under the cursor, but
    /// is on other rows: the header keeps its cell, blank, so no key
    /// moves as the cursor moves (founder, 2026-11-03, NEX-280). A key
    /// that cannot act for the whole view drops out instead.
    fn reserved(&self, _index: usize) -> bool {
        false
    }

    /// Run entry `index`; `key` is the key that chose it.
    fn run(&mut self, _index: usize, _key: KeyEvent) -> Action {
        Action::None
    }

    /// A key press. By default through the keymap; a view with an input
    /// captures keys first while the user types, then calls `keys::dispatch`.
    fn handle_key(&mut self, key: KeyEvent) -> Action {
        keys::dispatch(self, key)
    }

    /// While the user types: the keys the input takes, for the hint line
    /// (NEX-259). `None`: the view's own non-letter keys, as before.
    fn typing_hints(&self) -> Option<&'static [crate::keys::Entry]> {
        None
    }

    /// The view takes typed text now (a filter or a picker input):
    /// printable keys go to it, so global letter keys such as `q` do
    /// nothing and the header must not offer them (NEX-73).
    fn typing(&self) -> bool {
        false
    }

    /// What it types into shows the terminal's cursor itself (an input
    /// line). A menu that takes every key has none: the cursor follows
    /// the selection there, for screen readers (NEX-85, NEX-257).
    fn has_input(&self) -> bool {
        self.typing()
    }

    /// A message about the last key or update, once (NEX-157): the app
    /// shows it in the header. Views never draw messages themselves.
    fn take_message(&mut self) -> Option<status::Message> {
        None
    }

    /// What a read the view waited for asks the app to do, once
    /// (NEX-290: a run's jobs came, so its log opens). The app asks the
    /// view on top after each update: a view under another must drop
    /// what it holds in `came_back`.
    fn take_action(&mut self) -> Option<crate::action::Action> {
        None
    }

    /// It waits for a read it asked for and said so in the header
    /// ("reading the jobs of Tests"). When the wait ends, with an answer
    /// or a failure, the app takes that note away (review of NEX-391).
    fn waiting(&self) -> bool {
        false
    }

    /// How fresh the view's data is (NEX-157), in a few words
    /// (`status::Fresh`). The app draws it at the right end of the header,
    /// in a room of fixed width, and cuts it at the end to fit: put the
    /// age first. Empty: the view shows no age (search reads the cache).
    fn status(&self, _ctx: &Ctx<'_>) -> ratatui::text::Line<'static> {
        ratatui::text::Line::default()
    }

    /// Syntax colour to ask the session for now (the diff, NEX-72). The
    /// app asks after each key and update, only when the theme shows
    /// syntax colour.
    fn wants_colour(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// The PRs to prefetch now (NEX-94), when they changed since the last
    /// time. The app asks after each frame.
    fn wants_prefetch(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// When the view next needs a frame for motion (NEX-255): a tint's
    /// next step. `None`: nothing moves, and no timer runs.
    fn next_frame_ms(&self, _now_ms: i64, _theme: &crate::theme::Theme) -> Option<i64> {
        None
    }

    /// The cache read the view's preview needs now (NEX-254), when it
    /// changed since the last time. The app asks after each frame, so a
    /// burst of keys sends one read.
    fn wants_preview(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What to read next: the file the user moved to in the whole
    /// compare's diff (NEX-370), the failing jobs of a run and the next
    /// job's log (NEX-304). The app asks after each frame, so a burst of
    /// keys sends one.
    fn wants_read_next(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What the view stopped waiting for (the diff's line card closed,
    /// NEX-234): the session need not read on. The app asks after each key
    /// and update, also of a view the key left on the stack.
    fn stopped(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// The search the view needs now (the diff's `/`, NEX-296), when its
    /// query or its rows changed since the last time. The app asks after
    /// each frame, so a burst of keys sends one search.
    fn wants_search(&mut self) -> Option<ngt_core::session::Command> {
        None
    }

    /// Facts about what the view shows, for the context block of the
    /// large header (NEX-253): a short label and its value, at most three,
    /// from the data the view holds. A fact the view does not know says
    /// `not known` (NEX-291). Drawn before the view, each frame: keep it
    /// cheap. None by default.
    fn facts(&self, _ctx: &Ctx<'_>) -> Vec<Fact> {
        Vec::new()
    }

    /// This view's step in the breadcrumb (NEX-282): the section, the
    /// PR, or the view's noun.
    fn crumb(&self) -> Option<Crumb> {
        None
    }

    /// The view opens through `Action::Top` (NEX-158): it starts the
    /// breadcrumb, without the list's section. Views with a `view_key`,
    /// and doctor, which has none (each `:doctor` is a new run).
    fn top_level(&self) -> bool {
        self.view_key().is_some()
    }

    /// It shows this machine, not the host, and says itself that there is
    /// no token: no banner over it (#774).
    fn local(&self) -> bool {
        false
    }

    /// What the session must hear when this view comes back with `]`:
    /// the PR view asks for its PR again, to keep it fresh.
    fn reopen(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What to ask the session when Back puts this view on top again and
    /// neither `on_section_changed` nor `on_events_changed` asks: the
    /// cache may have changed while it was hidden (a PR the view above
    /// read). By default `reopen`. Override it with `None` when updates
    /// keep the view fresh while hidden, or when `reopen` asks the host or
    /// reads the view from its start: Back is a cache read only.
    fn on_back(&self) -> Option<ngt_core::session::Command> {
        self.reopen()
    }

    /// The view is on top again after Back: drop what it waits for that
    /// may never come (the diff's colours, NEX-149).
    fn came_back(&mut self) {}

    /// The view is back on the stack after it left it (`]`, `-`, or a
    /// top-level view opened again), just before `reopen`. Leaving saved
    /// what the user saw: marks of what is new since then must come from
    /// the saved state again, not from the first open (NEX-354). `left`:
    /// the `LeftPr` commands the app sent so far (`App::left_sent`).
    fn revived(&mut self, _left: u64) {}

    /// The app's memory of the diff's files pane, per PR (NEX-246): the
    /// app gives it to each view it opens. Only the diff keeps it.
    fn share_file_picks(&mut self, _picks: &diff::FilePicks) {}

    /// The app's Viewed marks that wait to be sent (NEX-297), and whether
    /// ngt is read-only. Only the diff marks files.
    fn share_viewed(&mut self, _waiting: &diff::WaitingMarks, _read_only: bool) {}

    /// The PR whose Viewed marks wait for this view's leave (NEX-297).
    fn marks_to_send(&self) -> Option<ngt_proto::PrId> {
        None
    }

    /// The account's `p` choice for the preview pane and the terminal's
    /// size: one for every view that has a pane (founder, 2026-11-05).
    fn share_preview(&mut self, _pane: &preview::Shared) {}

    /// The app's memory of this kind of view's `f` picker (NEX-270): a
    /// view opened again reopens the picker on the value chosen before.
    fn share_facet_memory(&mut self, _memory: &facets::Shared) {}

    /// What a top-level view shows, for example `landed` and its filter
    /// (NEX-158). Opening a view with the same key goes back to this one
    /// and reads it again, so no view is open twice.
    fn view_key(&self) -> Option<String> {
        None
    }

    /// Local state the view must save when it leaves (NEX-258): the
    /// diff's seen hunks. Sent with `on_leave`, also on quit.
    fn saves(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What the session must hear when this view leaves the stack (Back,
    /// another top-level view, quit): the activity feed saves where the
    /// user looked (NEX-158).
    fn on_leave(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// The PR the cursor is on, or the view's PR: the copy menu offers its
    /// title when `o` opens that PR (NEX-158), and a `:` command that
    /// names no PR acts on it (NEX-153).
    fn chosen_pr(&self) -> Option<&ngt_core::cache::PrSummary> {
        None
    }

    /// What a key of the preview says when the pane has no room here: the
    /// app asks for a key the view did not take. `None`: no such key.
    fn no_room(&mut self, key: &crossterm::event::KeyEvent) -> Option<status::Message> {
        let i = keys::find(self.keymap(), key)?;
        (self.keymap()[i].keys == keys::PREVIEW.keys && !self.typing())
            .then(|| status::Message::info(preview::NO_ROOM))
    }

    /// The app's dialog, bar or menu covers the view: a dialog of the view
    /// under it arms nothing. Asked after the frame.
    fn disarm(&self) {}

    /// What the palette says beside the view's place (NEX-441): a count the
    /// view holds under `scope`, with the age of what it counts. `None`:
    /// not known, not whole, or read under another scope.
    fn place_note(&self, _now_ms: i64, _scope: &ngt_core::scope::Active) -> Option<String> {
        None
    }

    /// The change the view's row names for `*` (NEX-438), when the row
    /// knows it better than `subject`: a Following row of a PR or an issue
    /// that is not stored. `None`: take the subject's.
    fn follow_key(&self) -> Option<ngt_core::follows::Key> {
        None
    }

    /// It shows what is followed (NEX-438): `F` leads here.
    fn shows_followed(&self) -> bool {
        false
    }

    /// `F` came to this view: show what is followed, on the first of these
    /// PRs and issues that is.
    fn show_followed(&mut self, _at: &[(String, u64)]) {}

    /// `:shipped --since 7d` came to this view (NEX-440): show the Shipped
    /// tab with that window. What to ask the session; `None`: it does not
    /// show Shipped.
    fn show_shipped(&mut self, _days: u32) -> Option<ngt_core::session::Command> {
        None
    }

    /// Text the view builds to share, for the copy menu's last row: its
    /// name and the text (NEX-440: `shipped as text`). `host`: the
    /// account's host's domain.
    fn shared_text(&self, _host: &str) -> Option<(&'static str, String)> {
        None
    }

    /// What the cursor is on (NEX-441), from what the view holds. Asked
    /// for in each frame: it allocates nothing.
    fn subject(&self) -> crate::subject::Subject<'_> {
        crate::subject::Subject::default()
    }

    /// The entries of the key table that open the subject's PR (its diff,
    /// its checks, its x-ray), by index: `keys::dispatch` runs them.
    fn row_verbs(&self) -> &'static [(usize, crate::action::Goal)] {
        &[]
    }

    /// The list's section holds PR `id`: the breadcrumb starts with the
    /// section only for its own PRs (NEX-349).
    fn lists_pr(&self, _id: &ngt_proto::PrId) -> bool {
        false
    }

    /// Where review thread `thread` of PR `pr` sits, as "path:line",
    /// cleaned, if this view shows it: a thread write's dialog names it
    /// (NEX-200).
    fn thread_place(&self, _pr: &ngt_proto::PrId, _thread: &str) -> Option<String> {
        None
    }

    /// The feed this view is, if it is one (NEX-337): Activity or
    /// Landed, and the repo it asks for. The session reads that repo
    /// first.
    fn feed_on_screen(&self) -> Option<ngt_core::events::OnScreen> {
        None
    }

    /// What to ask the session when new events arrive, if this view shows
    /// them (the activity feed).
    fn on_events_changed(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What to ask the session when the section on screen may have
    /// changed in the cache (a sync, a stored detail, or Back to this
    /// view), if this view reads it (the CI board).
    fn on_section_changed(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What to ask the session when the scope changed, if this view reads
    /// my world under it in the session (the feeds, the CI board and the
    /// overlap map, NEX-321). Views that hide rows themselves need none.
    fn on_scope_changed(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// What to ask the session when `:next`'s built-in searches were read
    /// again, if this view reads them but is not `:next` (the CI board).
    fn on_next_changed(&self) -> Option<ngt_core::session::Command> {
        None
    }

    /// Show section `index`: the `:pr list --section` command. Only the
    /// list has sections.
    fn show_section(&mut self, _index: usize) -> Action {
        Action::None
    }

    /// The editor that `Action::Edit` opened closed: what was written,
    /// or why it failed.
    fn edited(&mut self, _text: std::result::Result<String, String>) -> Action {
        Action::None
    }

    /// Pasted text (bracketed paste). Views without an input ignore it.
    fn handle_paste(&mut self, _text: &str) -> Action {
        Action::None
    }

    /// Take a result that a worker posted.
    fn update(&mut self, event: &AppEvent);

    /// Draw the view into `area`.
    fn render(&self, frame: &mut Frame, area: Rect, ctx: &Ctx<'_>);

    /// Draw over the view, after `render`: the `/` filter's value popup,
    /// above its input on the last row (NEX-179). The app calls it for
    /// the view on top.
    fn render_over(&self, _frame: &mut Frame, _area: Rect, _ctx: &Ctx<'_>) {}
}

#[cfg(test)]
mod tests {
    use super::Fact;

    /// Founder, 2026-12-10: a part that is on the same screen goes with no
    /// cut mark where it does not fit. Another cut says that more was
    /// there.
    #[test]
    fn a_part_that_is_on_screen_goes_without_a_mark() {
        let value = "10 waiting, 2 snoozed, 3 outside";
        let cut = Fact::new("showing", value);
        assert_eq!(cut.fitted(19, "⋯"), "10 waiting⋯");
        let said = cut.rest_on_screen();
        assert_eq!(said.fitted(40, "⋯"), value);
        assert_eq!(said.fitted(21, "⋯"), "10 waiting, 2 snoozed");
        assert_eq!(said.fitted(19, "⋯"), "10 waiting");
        assert_eq!(said.fitted(6, "⋯"), "10⋯", "the first part is cut");
    }
}
